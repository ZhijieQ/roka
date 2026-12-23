//! Makes the program's spans and metrics: always, so that a request, its log lines, its audit
//! and its errors share one trace id; sent out over OTLP only where `APP_OTLP_ENDPOINT` is set. Names are the code's own (a
//! route, an operation, a job), never a person, a record or a trace id: those go into attributes only.

mod ids;
mod log;

use log::Lines;

use anyhow::Context as _;
use opentelemetry::{
    KeyValue, global,
    propagation::{Extractor, Injector, TextMapPropagator},
    trace::{TraceContextExt, TracerProvider},
};
use opentelemetry_otlp::{MetricExporter, Protocol, SpanExporter, WithExportConfig};
use opentelemetry_sdk::{
    Resource,
    metrics::{Aggregation, Instrument, InstrumentKind, SdkMeterProvider, Stream},
    propagation::TraceContextPropagator,
    trace::SdkTracerProvider,
};
use tracing::Span;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{
    filter::{LevelFilter, Targets},
    layer::SubscriberExt,
    util::SubscriberInitExt,
};
use uuid::Uuid;

/// What sends spans and metrics; [`Telemetry::stop`] sends what is still waiting.
pub struct Telemetry {
    /// None where they go nowhere.
    spans: Option<SdkTracerProvider>,
    metrics: SdkMeterProvider,
    log: Lines,
}

impl Drop for Telemetry {
    /// The last lines are written before the program ends.
    fn drop(&mut self) {
        self.log.written();
    }
}

/// Sets all of it for the whole program: a log of one JSON object a line on stderr, each within a request or a job with its
/// trace. No sampling here: the collector samples. `RUST_LOG` says how much is logged, by target: `info,hyper=warn`.
pub fn start(
    endpoint: Option<&str>,
    service: &'static str,
    version: &str,
) -> anyhow::Result<Telemetry> {
    let resource = Resource::builder()
        .with_service_name(service)
        .with_attribute(KeyValue::new("service.version", version.to_owned()))
        .build();
    let mut spans = None;
    let mut metrics = SdkMeterProvider::builder()
        .with_resource(resource.clone())
        .with_view(seconds);
    if let Some(at) = endpoint {
        let at = at.trim_end_matches('/');
        let to = SpanExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .with_endpoint(format!("{at}/v1/traces"))
            .build()?;
        let all = SdkTracerProvider::builder().with_resource(resource);
        spans = Some(all.with_batch_exporter(to).build());
        let to = MetricExporter::builder()
            .with_http()
            .with_protocol(Protocol::HttpBinary)
            .with_endpoint(format!("{at}/v1/metrics"))
            .build()?;
        metrics = metrics.with_periodic_exporter(to);
    }
    let metrics = metrics.build();
    if let Some(spans) = &spans {
        global::set_tracer_provider(spans.clone());
    }
    global::set_meter_provider(metrics.clone());
    let level = std::env::var("RUST_LOG").unwrap_or_default();
    let level = match level.trim() {
        "" => "info,hyper=warn,opentelemetry=warn",
        said => said,
    };
    let mut filter: Targets = level
        .parse()
        .with_context(|| format!("RUST_LOG is {level:?}"))?;
    if spans.is_none() {
        // Each statement is a span only where the spans go somewhere.
        filter = filter.with_target("statement", LevelFilter::OFF);
    }
    let sent = spans
        .as_ref()
        .map(|spans| tracing_opentelemetry::layer().with_tracer(spans.tracer("app")));
    let log = Lines::to(std::io::stderr())?;
    tracing_subscriber::registry()
        .with(filter)
        .with(spans.is_none().then_some(ids::Ids))
        .with(sent)
        .with(log.clone())
        .try_init()?;
    Ok(Telemetry {
        spans,
        metrics,
        log,
    })
}

/// Where the times that are measured in seconds are told apart: from a statement of a millisecond to a task of an hour. By itself
/// OpenTelemetry takes the numbers for milliseconds, and nearly all there is would fall into its first part.
const SECONDS: [f64; 19] = [
    0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0,
    60.0, 300.0, 1200.0, 3600.0,
];

fn seconds(of: &Instrument) -> Option<Stream> {
    if of.kind() != InstrumentKind::Histogram || of.unit() != "s" {
        return None;
    }
    let boundaries = Aggregation::ExplicitBucketHistogram {
        boundaries: SECONDS.to_vec(),
        record_min_max: true,
    };
    Stream::builder().with_aggregation(boundaries).build().ok()
}

impl Telemetry {
    /// Sends what is still waiting, and ends.
    pub fn stop(self) {
        let spans = self.spans.as_ref().map(SdkTracerProvider::shutdown);
        for ended in spans.into_iter().chain([self.metrics.shutdown()]) {
            if let Err(error) = ended {
                tracing::error!(%error, "telemetry");
            }
        }
    }
}

/// The trace of a span, as the audit and the log keep it; none where nothing is traced.
pub fn trace_id(span: &Span) -> Option<Uuid> {
    let context = ids::of(span);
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

/// Puts the trace of what is going on into the headers of a call (`traceparent`), so that the other side's spans join it.
pub fn inject(headers: &mut dyn Injector) {
    inject_of(&Span::current(), headers);
}
fn inject_of(span: &Span, headers: &mut dyn Injector) {
    TraceContextPropagator::new().inject_context(&ids::of(span), headers);
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]
mod tests {
    use opentelemetry::metrics::MeterProvider;
    use opentelemetry_sdk::metrics::{
        InMemoryMetricExporter,
        data::{AggregatedMetrics, MetricData},
    };

    use super::*;

    #[test]
    fn a_statement_and_a_slow_request_are_told_apart() {
        let kept = InMemoryMetricExporter::default();
        let metrics = SdkMeterProvider::builder()
            .with_view(seconds)
            .with_periodic_exporter(kept.clone())
            .build();
        let meter = metrics.meter("app");
        let took = meter.f64_histogram("took").with_unit("s").build();
        took.record(0.002, &[]);
        took.record(0.8, &[]);
        metrics.force_flush().unwrap();
        let all = kept.get_finished_metrics().unwrap();
        let one = all[0].scope_metrics().next().unwrap();
        let one = one.metrics().next().unwrap();
        let AggregatedMetrics::F64(MetricData::Histogram(one)) = one.data() else {
            panic!("no histogram: {one:?}");
        };
        let one = one.data_points().next().unwrap();
        let filled = one.bucket_counts().enumerate().filter(|(_, n)| *n > 0);
        let filled: Vec<_> = filled.map(|(nth, _)| SECONDS[nth]).collect();
        assert_eq!(filled, [0.0025, 1.0]);
    }
}
