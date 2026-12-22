use std::{fmt, io::Write};

use opentelemetry::trace::TraceContextExt;
use serde_json::{Map, Value as Json, json};
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{Layer, layer::Context, registry::LookupSpan};

/// Writes each event as one JSON object a line, with the trace and the span it happened in.
pub struct Lines(pub fn(&str));

impl Default for Lines {
    /// To where the program writes its errors.
    fn default() -> Self {
        // Where the log cannot be written there is nowhere to say so.
        Self(|line| drop(std::io::stderr().lock().write_all(line.as_bytes())))
    }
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
        #[allow(
            clippy::disallowed_methods,
            reason = "a line says when it was written, whatever the program's clock says"
        )]
        line.insert("time".to_owned(), json!(jiff::Timestamp::now().to_string()));
        line.insert("level".to_owned(), json!(meta.level().as_str()));
        line.insert("msg".to_owned(), message);
        line.append(&mut fields.0);
        let context = tracing::Span::current().context();
        let span = context.span();
        let id = span.span_context();
        if id.is_valid() {
            line.insert("trace_id".to_owned(), json!(id.trace_id().to_string()));
            line.insert("span_id".to_owned(), json!(id.span_id().to_string()));
        }
        let mut text = Json::Object(line).to_string();
        text.push('\n');
        self.0(&text);
    }
}
