//! Makes the program's spans and metrics: always, so that a request, its log lines, its audit
//! and its errors share one trace id; sent out over OTLP only where `APP_OTLP_ENDPOINT` is set. Names are the code's own (a
//! route, an operation, a job), never a person, a record or a trace id: those go into attributes only.

mod log;

pub use log::Lines;

use opentelemetry::{
    KeyValue, global,
    propagation::{Extractor, TextMapPropagator},
    trace::{TraceContextExt, TracerProvider},
};
use opentelemetry_otlp::{MetricExporter, Protocol, SpanExporter, WithExportConfig};
use opentelemetry_sdk::{
    Resource, metrics::SdkMeterProvider, propagation::TraceContextPropagator,
    trace::SdkTracerProvider,
};
use tracing::Span;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{
    EnvFilter, Layer, filter::filter_fn, layer::SubscriberExt, util::SubscriberInitExt,
};
use uuid::Uuid;

/// What sends spans and metrics; [`Telemetry::stop`] sends what is still waiting.
pub struct Telemetry {
    spans: SdkTracerProvider,
    metrics: SdkMeterProvider,
}

/// Sets all of it for the whole program: a log of one JSON object a line on stderr, each within a request or a job with its
/// trace. No sampling here: the collector samples.
pub fn start(
    endpoint: Option<&str>,
    service: &'static str,
    version: &str,
) -> anyhow::Result<Telemetry> {
    let sends = endpoint.is_some();
    let resource = Resource::builder()
        .with_service_name(service)
        .with_attribute(KeyValue::new("service.version", version.to_owned()))
        .build();
    let mut spans = SdkTracerProvider::builder().with_resource(resource.clone());
    let mut metrics = SdkMeterProvider::builder().with_resource(resource);
    if let Some(at) = endpoint {
        let at = at.trim_end_matches('/');
        let to = SpanExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .with_endpoint(format!("{at}/v1/traces"))
            .build()?;
        spans = spans.with_batch_exporter(to);
        let to = MetricExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .with_endpoint(format!("{at}/v1/metrics"))
            .build()?;
        metrics = metrics.with_periodic_exporter(to);
    }
    let (spans, metrics) = (spans.build(), metrics.build());
    global::set_tracer_provider(spans.clone());
    global::set_meter_provider(metrics.clone());
    global::set_text_map_propagator(TraceContextPropagator::new());
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,hyper=warn,opentelemetry=warn"));
    tracing_subscriber::registry()
        .with(filter)
        // Each statement is a span only where the spans go somewhere: the others are for the trace ids of the log and the audit.
        .with(
            tracing_opentelemetry::layer()
                .with_tracer(spans.tracer("app"))
                .with_filter(filter_fn(move |m| sends || m.target() != "statement")),
        )
        .with(Lines::default())
        .try_init()?;
    Ok(Telemetry { spans, metrics })
}

impl Telemetry {
    /// Sends what is still waiting, and ends.
    pub fn stop(self) {
        for ended in [self.spans.shutdown(), self.metrics.shutdown()] {
            if let Err(error) = ended {
                tracing::error!(%error, "telemetry");
            }
        }
    }
}

/// The trace of a span, as the audit and the log keep it; none where nothing is traced.
pub fn trace_id(span: &Span) -> Option<Uuid> {
    let context = span.context();
    let span = context.span();
    let id = span.span_context();
    id.is_valid()
        .then(|| Uuid::from_bytes(id.trace_id().to_bytes()))
}

/// Links a span to the trace a request from outside says it belongs to: it is not taken into it.
pub fn link(span: &Span, headers: &dyn Extractor) {
    let said = TraceContextPropagator::new().extract(headers);
    let said = said.span().span_context().clone();
    if said.is_valid() {
        span.add_link(said);
    }
}
