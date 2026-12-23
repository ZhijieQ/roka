use std::{
    fmt,
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    time::Duration,
};

use opentelemetry::trace::TraceContextExt;
use serde_json::{Map, Value as Json, json};
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context, registry::LookupSpan};

/// So many lines wait at most for whoever takes them in. More are let go of, and counted: a program whose log nobody reads for a
/// while goes on with its work.
const WAIT: usize = 10_000;
/// Written at once where they wait anyway.
const TOGETHER: usize = 64 << 10;
/// How long the last lines are waited for when the program ends.
const LAST: Duration = Duration::from_secs(2);

/// Writes each event as one JSON object a line, with the trace and the span it happened in, by a thread of its own.
#[derive(Clone)]
pub(crate) struct Lines {
    to: SyncSender<Said>,
    lost: Arc<AtomicU64>,
}

enum Said {
    Line(String),
    /// All that was said before is to be written; then this is told.
    Written(SyncSender<()>),
}

impl Lines {
    pub fn to(mut out: impl Write + Send + 'static) -> std::io::Result<Self> {
        let (to, from) = sync_channel(WAIT);
        let lost = Arc::new(AtomicU64::new(0));
        let missing = lost.clone();
        let write = move || {
            while let Ok(first) = from.recv() {
                let (mut all, mut told) = (String::new(), Vec::new());
                let mut next = Some(first);
                while let Some(said) = next.take() {
                    match said {
                        Said::Line(line) => all.push_str(&line),
                        Said::Written(done) => told.push(done),
                    }
                    if all.len() < TOGETHER {
                        next = from.try_recv().ok();
                    }
                }
                let lost = missing.swap(0, Ordering::Relaxed);
                if lost > 0 {
                    let line = json!({"time": now(), "level": "WARN", "msg": "lines of the log were lost: nobody took them in", "lines": lost});
                    all.push_str(&format!("{line}\n"));
                }
                // Where the log cannot be written there is nowhere to say so.
                let _ = out.write_all(all.as_bytes()).and_then(|()| out.flush());
                for done in told {
                    let _ = done.send(());
                }
            }
        };
        std::thread::Builder::new()
            .name("log".to_owned())
            .spawn(write)?;
        Ok(Self { to, lost })
    }

    fn say(&self, line: String) {
        if self.to.try_send(Said::Line(line)).is_err() {
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Waits a little until what was said so far is written.
    pub fn written(&self) {
        let (done, heard) = sync_channel(1);
        if self.to.try_send(Said::Written(done)).is_ok() {
            let _ = heard.recv_timeout(LAST);
        }
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "a line says when it was written, whatever the program's clock says"
)]
fn now() -> String {
    jiff::Timestamp::now().to_string()
}

struct Fields(Map<String, Json>);

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.0
            .insert(field.name().to_owned(), Json::String(format!("{value:?}")));
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_owned(), Json::from(value));
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.0.insert(field.name().to_owned(), Json::from(value));
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.0.insert(field.name().to_owned(), Json::from(value));
    }
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.0.insert(field.name().to_owned(), Json::from(value));
    }
    fn record_bool(&mut self, field: &Field, value: bool) {
        self.0.insert(field.name().to_owned(), Json::from(value));
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Lines {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut fields = Fields(Map::new());
        event.record(&mut fields);
        let message = fields.0.remove("message").unwrap_or_default();
        let meta = event.metadata();
        let mut line = Map::new();
        line.insert("time".to_owned(), json!(now()));
        line.insert("level".to_owned(), json!(meta.level().as_str()));
        line.insert("msg".to_owned(), message);
        line.append(&mut fields.0);
        let context = crate::ids::of(&tracing::Span::current());
        let span = context.span();
        let id = span.span_context();
        if id.is_valid() {
            line.insert("trace_id".to_owned(), json!(id.trace_id().to_string()));
            line.insert("span_id".to_owned(), json!(id.span_id().to_string()));
        }
        let mut text = Json::Object(line).to_string();
        text.push('\n');
        self.say(text);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, mpsc};

    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    /// Takes nothing in until it is let.
    struct Stuck(mpsc::Receiver<()>, Arc<Mutex<Vec<u8>>>);
    impl Write for Stuck {
        fn write(&mut self, some: &[u8]) -> std::io::Result<usize> {
            let _ = self.0.recv();
            self.1.lock().unwrap().extend_from_slice(some);
            Ok(some.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_log_nobody_takes_in_holds_nothing_up_and_says_what_was_lost() {
        let (let_go, stuck) = mpsc::channel();
        let kept = Arc::new(Mutex::new(Vec::new()));
        let lines = Lines::to(Stuck(stuck, kept.clone())).unwrap();
        let log = tracing_subscriber::registry().with(lines.clone());
        let many = u64::try_from(WAIT).unwrap() * 2;
        tracing::subscriber::with_default(log, || {
            for n in 0..many {
                tracing::info!(n, "said");
            }
        });
        drop(let_go);
        std::thread::sleep(Duration::from_millis(200));
        lines.written();
        let kept = String::from_utf8(kept.lock().unwrap().clone()).unwrap();
        let all: Vec<Json> = kept
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let said = all.iter().filter(|l| l["msg"] == "said").count() as u64;
        let lost: u64 = all.iter().filter_map(|l| l["lines"].as_u64()).sum();
        assert_eq!(said + lost, many);
        assert!(said >= many / 2 && lost > 0, "{said} {lost}");
    }
}
