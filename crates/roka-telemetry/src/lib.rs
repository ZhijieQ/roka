//! Makes the program's spans and metrics: always, so that a request, its log lines, its audit
//! and its errors share one trace id; sent out over OTLP only where `APP_OTLP_ENDPOINT` is set. Names are the code's own (a
//! route, an operation, a job), never a person, a record or a trace id: those go into attributes only.

mod log;
mod out;
mod place;
mod spans;
mod wire;

use log::Lines;
use out::Out;
pub use out::To;
pub use place::Place;
pub use spans::Call;
use spans::Spans;

use std::time::Duration;

use anyhow::Context as _;
use opentelemetry::{
    KeyValue, global,
    propagation::{Extractor, Injector, TextMapPropagator},
    trace::TraceContextExt,
};
use opentelemetry_sdk::{
    Resource,
    metrics::{Aggregation, Instrument, InstrumentKind, SdkMeterProvider, Stream},
    propagation::TraceContextPropagator,
};
use tracing::{Metadata, Span};
use tracing_subscriber::{
    filter::{FilterFn, LevelFilter, Targets, filter_fn},
    layer::SubscriberExt,
    util::SubscriberInitExt,
};
use uuid::Uuid;

/// What sends spans and metrics; [`Telemetry::stop`] sends what is still waiting.
pub struct Telemetry {
    /// None where they go nowhere.
    sent: Option<(out::Spans, out::Thread)>,
    metrics: SdkMeterProvider,
    log: Lines,
}

impl Drop for Telemetry {
    /// The last lines are written before the program ends.
    fn drop(&mut self) {
        self.log.written();
    }
}

fn resource(of: &To<'_>) -> Resource {
    let begun = Uuid::new_v4().simple().to_string();
    let instance = format!("{}-{}", of.machine, &begun[..8]);
    Resource::builder()
        .with_service_name(of.service)
        .with_attributes([
            KeyValue::new("service.version", of.version),
            KeyValue::new("service.instance.id", instance),
            KeyValue::new("deployment.environment.name", of.environment),
        ])
        .build()
}

/// Sets all of it for the whole program: a log of one JSON object a line on stderr, each within a request or a job with its
/// trace. No sampling here: the collector samples. `RUST_LOG` says how much is logged, by target: `info,hyper=warn`.
pub fn start(to: Option<&To<'_>>) -> anyhow::Result<Telemetry> {
    let mut sent = None;
    let mut metrics = SdkMeterProvider::builder().with_view(seconds);
    if let Some(to) = to {
        let resource = resource(to);
        let out = Out::to(to, &resource)?;
        sent = Some((out.spans, out.thread));
        metrics = metrics
            .with_resource(resource)
            .with_periodic_exporter(out.metrics);
    }
    let metrics = metrics.build();
    if sent.is_some() {
        global::set_meter_provider(metrics.clone());
    }
    let level = std::env::var("RUST_LOG").unwrap_or_default();
    let filter = lets_through(&level)?;
    let to = sent.as_ref().map(|(spans, _)| spans.queue.clone());
    let log = Lines::to(std::io::stderr())?;
    tracing_subscriber::registry()
        .with(filter)
        .with(Spans { to })
        .with(log.clone())
        .try_init()?;
    Ok(Telemetry { sent, metrics, log })
}

const HEEDED: [&str; 2] = ["OTEL_RESOURCE_ATTRIBUTES", "OTEL_METRIC_EXPORT_INTERVAL"];

pub fn tells_what_is_not_heeded() {
    let set = std::env::vars_os().filter(|(_, said)| !said.is_empty());
    let names = set.filter_map(|(name, _)| name.into_string().ok());
    let mut names: Vec<_> = names
        .filter(|name| name.starts_with("OTEL_") && !HEEDED.contains(&name.as_str()))
        .collect();
    if names.is_empty() {
        return;
    }
    names.sort_unstable();
    tracing::warn!(
        names = names.join(", "),
        heeded = HEEDED.join(", "),
        "these settings do nothing here"
    );
}

fn lets_through(level: &str) -> anyhow::Result<FilterFn<impl Fn(&Metadata<'_>) -> bool + use<>>> {
    let level = match level.trim() {
        "" => "info,hyper=warn,opentelemetry=warn",
        said => said,
    };
    let said: Targets = level
        .parse()
        .with_context(|| format!("RUST_LOG is {level:?}"))?;
    let most = said.iter().map(|(_, most)| most);
    let most = most.chain(said.default_level()).max();
    let most = most.unwrap_or(LevelFilter::OFF).max(LevelFilter::INFO);
    let lets = move |about: &Metadata<'_>| {
        said.would_enable(about.target(), about.level())
            || (!about.is_event() && *about.level() <= LevelFilter::INFO)
    };
    Ok(filter_fn(lets).with_max_level_hint(most))
}

const LAST: Duration = Duration::from_secs(5);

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
    /// Sends what is still waiting, both at once and for five seconds at most, and ends.
    pub fn stop(self) {
        let Some((spans, _)) = &self.sent else {
            return;
        };
        let failed = std::thread::scope(|both| {
            let metrics = both.spawn(|| self.metrics.shutdown());
            let traces = spans.stop(LAST);
            (!traces, metrics.join().ok().and_then(Result::err))
        });
        if failed.0 {
            tracing::warn!("the last traces are not sent");
        }
        if let Some(error) = failed.1 {
            tracing::warn!(%error, "the last metrics are not sent");
        }
    }
}

/// The trace of a span, as the audit and the log keep it; none where nothing is traced.
pub fn trace_id(span: &Span) -> Option<Uuid> {
    spans::of(span).map(|(trace, _)| Uuid::from_bytes(trace.to_bytes()))
}

/// Links a span to the trace a request from outside says it belongs to: it is not taken into it.
pub fn link(span: &Span, headers: &dyn Extractor) {
    if headers.get("traceparent").is_none() {
        return;
    }
    let said = TraceContextPropagator::new().extract(headers);
    let said = said.span().span_context().clone();
    if said.is_valid() {
        spans::link(span, &said);
    }
}

/// Puts the trace of what is going on into the headers of a call (`traceparent`), so that the other side's spans join it.
pub fn inject(headers: &mut dyn Injector) {
    if let Some((trace, span)) = spans::here() {
        headers.set("traceparent", format!("00-{trace}-{span}-01"));
    }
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
    fn a_log_that_says_little_takes_no_number_from_what_is_traced() {
        let lets = lets_through("warn").unwrap();
        let all = tracing_subscriber::registry()
            .with(lets)
            .with(Spans { to: None });
        tracing::subscriber::with_default(all, || {
            assert!(trace_id(&tracing::info_span!("request")).is_some());
            assert!(tracing::debug_span!("detail").is_disabled());
            assert!(!tracing::event_enabled!(tracing::Level::INFO));
            assert!(tracing::event_enabled!(tracing::Level::WARN));
        });
    }

    #[test]
    fn all_that_is_done_for_one_request_has_one_id() {
        let all = tracing_subscriber::registry().with(Spans { to: None });
        tracing::subscriber::with_default(all, || {
            let ids = |span: &Span| {
                let mut sent = std::collections::HashMap::new();
                span.in_scope(|| inject(&mut sent));
                let (trace, span) = spans::of(span).unwrap();
                let said = format!("00-{trace}-{span}-01");
                assert_eq!(sent.get("traceparent"), Some(&said));
                (trace, span)
            };
            let request = tracing::info_span!(parent: None, "request");
            let call = request.in_scope(|| tracing::info_span!("call"));
            let other = request.in_scope(|| tracing::info_span!(parent: None, "request"));
            assert_eq!(trace_id(&call), trace_id(&request));
            assert_eq!(ids(&call).0, ids(&request).0);
            assert_ne!(ids(&call).1, ids(&request).1);
            assert_ne!(ids(&other).0, ids(&request).0);
            assert_eq!(trace_id(&Span::none()), None);
        });
    }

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
