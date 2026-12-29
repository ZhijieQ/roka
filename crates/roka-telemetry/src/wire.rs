use opentelemetry::trace::{SpanContext, SpanId, TraceId};

pub(crate) const CLIENT: u8 = 3;
pub(crate) const ERROR: u8 = 2;
const SAMPLED: u32 = 0x001;
const SAYS_WHERE_FROM: u32 = 0x100;
const FROM_ELSEWHERE: u32 = 0x200;

pub(crate) fn varint(into: &mut Vec<u8>, mut n: u64) {
    while n > 0x7f {
        into.push(n.to_le_bytes()[0] | 0x80);
        n >>= 7;
    }
    into.push(n.to_le_bytes()[0]);
}

const fn long(n: usize) -> usize {
    match n | 1 {
        n if n < 1 << 7 => 1,
        n if n < 1 << 14 => 2,
        n if n < 1 << 21 => 3,
        n if n < 1 << 28 => 4,
        n if n < 1 << 35 => 5,
        _ => 10,
    }
}

const fn within(n: usize) -> usize {
    1 + long(n) + n
}

const fn begins(nth: u8) -> u8 {
    nth << 3 | 2
}

fn head(into: &mut Vec<u8>, nth: u8, n: usize) {
    into.push(begins(nth));
    varint(into, n as u64);
}

pub(crate) fn bytes(into: &mut Vec<u8>, nth: u8, said: &[u8]) {
    head(into, nth, said.len());
    into.extend_from_slice(said);
}

fn flags(from_elsewhere: bool) -> u32 {
    let elsewhere = if from_elsewhere { FROM_ELSEWHERE } else { 0 };
    SAMPLED | SAYS_WHERE_FROM | elsewhere
}

#[derive(Clone, Copy)]
pub(crate) enum Said<'a> {
    Text(&'a str),
    Bool(bool),
    Whole(i64),
    Float(f64),
    Texts(&'a [String]),
}

impl Said<'_> {
    fn size(self) -> usize {
        match self {
            Self::Text(said) => within(said.len()),
            Self::Bool(_) => 2,
            Self::Whole(n) => 1 + varint_size(n.cast_unsigned()),
            Self::Float(_) => 9,
            Self::Texts(all) => within(all.iter().map(|one| within(within(one.len()))).sum()),
        }
    }

    fn write(self, into: &mut Vec<u8>) {
        match self {
            Self::Text(said) => bytes(into, 1, said.as_bytes()),
            Self::Bool(is) => into.extend([2 << 3, u8::from(is)]),
            Self::Whole(n) => {
                into.push(3 << 3);
                varint(into, n.cast_unsigned());
            }
            Self::Float(n) => {
                into.push(4 << 3 | 1);
                into.extend(n.to_le_bytes());
            }
            Self::Texts(all) => {
                head(
                    into,
                    5,
                    all.iter().map(|one| within(within(one.len()))).sum(),
                );
                for one in all {
                    head(into, 1, within(one.len()));
                    bytes(into, 1, one.as_bytes());
                }
            }
        }
    }
}

fn varint_size(n: u64) -> usize {
    (64 - (n | 1).leading_zeros() as usize).div_ceil(7)
}

fn attribute_size(name: &str, said: Said<'_>) -> usize {
    within(name.len()) + within(said.size())
}

pub(crate) fn attribute(into: &mut Vec<u8>, name: &str, said: Said<'_>) {
    head(into, 9, attribute_size(name, said));
    bytes(into, 1, name.as_bytes());
    head(into, 2, said.size());
    said.write(into);
}

pub(crate) fn link(into: &mut Vec<u8>, to: &SpanContext) {
    let state = to.trace_state().header();
    let state_size = if state.is_empty() {
        0
    } else {
        within(state.len())
    };
    head(into, 13, 18 + 10 + state_size + 5);
    bytes(into, 1, &to.trace_id().to_bytes());
    bytes(into, 2, &to.span_id().to_bytes());
    if state_size > 0 {
        bytes(into, 3, state.as_bytes());
    }
    into.push(6 << 3 | 5);
    let sampled = u32::from(to.trace_flags().to_u8());
    into.extend((flags(to.is_remote()) & !SAMPLED | sampled).to_le_bytes());
}

pub(crate) struct Finished<'a> {
    pub trace: TraceId,
    pub span: SpanId,
    pub parent: Option<SpanId>,
    pub from_elsewhere: bool,
    pub name: [&'a str; 3],
    pub kind: u8,
    pub begun: u64,
    pub over: u64,
    pub attributes: &'a [u8],
    pub said: &'a [(&'static str, &'a str)],
    pub dropped: u32,
    pub links: &'a [u8],
    pub status: u8,
    pub status_said: &'a str,
}

impl Finished<'_> {
    fn name(&self) -> impl Iterator<Item = &str> {
        self.name.into_iter().filter(|part| !part.is_empty())
    }

    fn name_size(&self) -> usize {
        let all: usize = self.name().map(|part| part.len() + 1).sum();
        all.saturating_sub(1)
    }

    fn status_size(&self) -> usize {
        let said = match self.status_said.len() {
            0 => 0,
            n => within(n),
        };
        said + if self.status == 0 { 0 } else { 2 }
    }

    pub fn size(&self) -> usize {
        let said = self.said.iter();
        let said = said.map(|(name, said)| within(attribute_size(name, Said::Text(said))));
        let parent = if self.parent.is_some() { 10 } else { 0 };
        let dropped = match self.dropped {
            0 => 0,
            n => 1 + varint_size(n.into()),
        };
        18 + 10
            + parent
            + within(self.name_size())
            + 2
            + 9
            + 9
            + self.attributes.len()
            + said.sum::<usize>()
            + dropped
            + self.links.len()
            + within(self.status_size())
            + 6
    }

    pub fn write(&self, size: usize, into: &mut Vec<u8>) {
        head(into, 2, size);
        bytes(into, 1, &self.trace.to_bytes());
        bytes(into, 2, &self.span.to_bytes());
        if let Some(parent) = self.parent {
            bytes(into, 4, &parent.to_bytes());
        }
        head(into, 5, self.name_size());
        for (nth, part) in self.name().enumerate() {
            if nth > 0 {
                into.push(b' ');
            }
            into.extend_from_slice(part.as_bytes());
        }
        into.extend([6 << 3, self.kind]);
        into.push(7 << 3 | 1);
        into.extend(self.begun.to_le_bytes());
        into.push(8 << 3 | 1);
        into.extend(self.over.to_le_bytes());
        into.extend_from_slice(self.attributes);
        for (name, said) in self.said {
            attribute(into, name, Said::Text(said));
        }
        if self.dropped > 0 {
            into.push(10 << 3);
            varint(into, self.dropped.into());
        }
        into.extend_from_slice(self.links);
        head(into, 15, self.status_size());
        if !self.status_said.is_empty() {
            bytes(into, 2, self.status_said.as_bytes());
        }
        if self.status != 0 {
            into.extend([3 << 3, self.status]);
        }
        varint(into, 16 << 3 | 5);
        into.extend(flags(self.from_elsewhere).to_le_bytes());
    }
}

pub(crate) struct Around {
    begins: Vec<u8>,
    holds: usize,
}

const ROOM: usize = 6;

fn long_head(into: &mut Vec<u8>, nth: u8, n: usize) {
    into.push(begins(nth));
    for part in 0..5 {
        let more = if part < 4 { 0x80 } else { 0 };
        into.push((n as u64 >> (part * 7)).to_le_bytes()[0] & 0x7f | more);
    }
}

impl Around {
    pub fn new(resource: &[u8], scope: &str) -> Self {
        let mut begins = vec![0; ROOM];
        bytes(&mut begins, 1, resource);
        let holds = begins.len();
        begins.extend([0; ROOM]);
        head(&mut begins, 1, within(scope.len()));
        bytes(&mut begins, 1, scope.as_bytes());
        Self { begins, holds }
    }

    pub fn begins(&self) -> &[u8] {
        &self.begins
    }

    pub fn closes(&self, body: &mut [u8]) {
        let all = body.len();
        for (at, nth) in [(0, 1), (self.holds, 2)] {
            let mut said = Vec::with_capacity(ROOM);
            long_head(&mut said, nth, all - at - ROOM);
            if let Some(room) = body.get_mut(at..at + ROOM) {
                room.copy_from_slice(&said);
            }
        }
    }
}
