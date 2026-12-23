//! Writes down where the processor was as the viewers of pprof read it: `perftools.profiles.Profile`, in the encoding of protobuf.
//! What is written is no more than they need: how often each way of calls was seen, in which thread, and where each call is.

use std::{
    collections::HashMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use pprof::{Frames, Report, Symbol};

/// A message of protobuf: fields, each a number and what it holds. Nothing is written for a zero, which is what is read then.
#[derive(Default)]
struct Message(Vec<u8>);

impl Message {
    fn varint(&mut self, mut n: u64) {
        while n >= 0x80 {
            self.0.push((n & 0x7f) as u8 | 0x80);
            n >>= 7;
        }
        self.0.push(n as u8);
    }
    fn number(&mut self, field: u64, n: u64) {
        if n > 0 {
            self.varint(field << 3);
            self.varint(n);
        }
    }
    fn bytes(&mut self, field: u64, all: &[u8]) {
        self.varint(field << 3 | 2);
        self.varint(all.len() as u64);
        self.0.extend_from_slice(all);
    }
    fn numbers(&mut self, field: u64, all: &[u64]) {
        let mut packed = Self::default();
        for n in all {
            packed.varint(*n);
        }
        self.bytes(field, &packed.0);
    }
    fn within(&mut self, field: u64, holds: impl FnOnce(&mut Self)) {
        let mut inner = Self::default();
        holds(&mut inner);
        self.bytes(field, &inner.0);
    }
}

/// Each text once, by its number: the first is the empty one.
struct Texts {
    at: HashMap<String, u64>,
    all: Vec<String>,
}

impl Texts {
    fn of(&mut self, text: &str) -> u64 {
        if let Some(nth) = self.at.get(text) {
            return *nth;
        }
        let nth = self.all.len() as u64;
        self.at.insert(text.to_owned(), nth);
        self.all.push(text.to_owned());
        nth
    }
}

#[derive(Default)]
struct Places {
    functions: HashMap<(u64, u64), u64>,
    lines: HashMap<(u64, u32), u64>,
}

impl Places {
    /// The number of the place where a call is, written down when it is met first.
    fn of(&mut self, symbol: &Symbol, texts: &mut Texts, into: &mut Message) -> u64 {
        let (name, file) = (texts.of(&symbol.name()), texts.of(&symbol.filename()));
        let next = self.functions.len() as u64 + 1;
        let function = *self.functions.entry((name, file)).or_insert_with(|| {
            let system = texts.of(&symbol.sys_name());
            into.within(5, |f| {
                f.number(1, next);
                f.number(2, name);
                f.number(3, system);
                f.number(4, file);
            });
            next
        });
        let next = self.lines.len() as u64 + 1;
        *self
            .lines
            .entry((function, symbol.lineno()))
            .or_insert_with(|| {
                into.within(4, |l| {
                    l.number(1, next);
                    l.within(4, |at| {
                        at.number(1, function);
                        at.number(2, symbol.lineno().into());
                    });
                });
                next
            })
    }
}

/// How it was looked: so often a second, from when on, for how long.
struct Looked {
    often: i32,
    begun: SystemTime,
    lasted: Duration,
}

/// The whole file.
pub(crate) fn of(report: &Report) -> Vec<u8> {
    let timing = &report.timing;
    let looked = Looked {
        often: timing.frequency,
        begun: timing.start_time,
        lasted: timing.duration,
    };
    written(&report.data, &looked)
}

fn written(data: &HashMap<Frames, isize>, looked: &Looked) -> Vec<u8> {
    let mut texts = Texts {
        at: HashMap::from([(String::new(), 0)]),
        all: vec![String::new()],
    };
    let (mut file, mut places) = (Message::default(), Places::default());
    let each = 1_000_000_000 / u64::from(looked.often.unsigned_abs().max(1));
    let kind = |texts: &mut Texts, what: &str, unit: &str| {
        let (what, unit) = (texts.of(what), texts.of(unit));
        move |m: &mut Message| {
            m.number(1, what);
            m.number(2, unit);
        }
    };
    file.within(1, kind(&mut texts, "samples", "count"));
    file.within(1, kind(&mut texts, "cpu", "nanoseconds"));
    let thread = texts.of("thread");
    for (seen, times) in data {
        let times = times.unsigned_abs() as u64;
        // From where it was to where it was called from.
        let symbols = seen.frames.iter().flatten();
        let way: Vec<u64> = symbols
            .map(|symbol| places.of(symbol, &mut texts, &mut file))
            .collect();
        let name = texts.of(&seen.thread_name_or_id());
        file.within(2, |sample| {
            sample.numbers(1, &way);
            sample.numbers(2, &[times, times * each]);
            sample.within(3, |label| {
                label.number(1, thread);
                label.number(2, name);
            });
        });
    }
    let begun = looked.begun.duration_since(UNIX_EPOCH);
    file.number(9, begun.unwrap_or_default().as_nanos() as u64);
    file.number(10, looked.lasted.as_nanos() as u64);
    file.within(11, kind(&mut texts, "cpu", "nanoseconds"));
    file.number(12, each);
    for text in &texts.all {
        file.bytes(6, text.as_bytes());
    }
    file.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What it writes was read once by the viewer itself (`go tool pprof -raw`): one place called from another, three times.
    #[test]
    fn it_is_what_the_viewers_read() {
        let symbol = |name: &str, line: u32| Symbol {
            name: Some(name.as_bytes().to_vec()),
            addr: None,
            lineno: Some(line),
            filename: Some("a.rs".into()),
        };
        let seen = Frames {
            frames: vec![vec![symbol("inner", 7)], vec![symbol("outer", 300)]],
            thread_name: "worker".to_owned(),
            thread_id: 1,
            sample_timestamp: UNIX_EPOCH,
        };
        let looked = Looked {
            often: 100,
            begun: UNIX_EPOCH + Duration::from_secs(1),
            lasted: Duration::from_secs(2),
        };
        let file = written(&HashMap::from([(seen, 3)]), &looked);
        assert_eq!(
            hex::encode(file),
            "0a04080110020a04080310042a080801100618062007220808012204080110072a080802100818082007220908022205080210ac0212110a0201021205038087a70e1a0408051009488094ebdc035080a8d6b9075a04080310046080ade2043200320773616d706c65733205636f756e743203637075320b6e616e6f7365636f6e647332067468726561643205696e6e65723204612e727332056f757465723206776f726b6572"
        );
    }
}
