//! The ids of traces where the spans go nowhere: a request and all that is done for it have the same one, which the log, the audit
//! and the answers to errors say. Nothing else is kept of a span.

use opentelemetry::{
    Context as Telemetry,
    trace::{SpanContext, TraceContextExt, TraceFlags, TraceState},
};
use opentelemetry_sdk::trace::{IdGenerator, RandomIdGenerator};
use tracing::{Span, Subscriber, span};
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{Layer, Registry, layer::Context, registry::LookupSpan};

pub(crate) struct Ids;

struct Has(SpanContext);

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Ids {
    fn on_new_span(&self, _: &span::Attributes<'_>, id: &span::Id, all: Context<'_, S>) {
        let Some(span) = all.span(id) else { return };
        let within = span.parent().and_then(|parent| {
            let of = parent.extensions();
            of.get::<Has>().map(|has| has.0.trace_id())
        });
        let makes = RandomIdGenerator::default();
        span.extensions_mut().insert(Has(SpanContext::new(
            within.unwrap_or_else(|| makes.new_trace_id()),
            makes.new_span_id(),
            // Whether another program that we call sends its own spans somewhere is for it to say.
            TraceFlags::SAMPLED,
            false,
            TraceState::default(),
        )));
    }
}

/// What a span is known by, whoever gave it its ids.
pub(crate) fn of(span: &Span) -> Telemetry {
    let ours = span.with_subscriber(|(id, all)| {
        let span = all.downcast_ref::<Registry>()?.span(id)?;
        let of = span.extensions();
        of.get::<Has>().map(|has| has.0.clone())
    });
    match ours.flatten() {
        Some(ours) => Telemetry::new().with_remote_span_context(ours),
        None => span.context(),
    }
}

#[cfg(test)]
mod tests {
    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    #[test]
    fn all_that_is_done_for_one_request_has_one_id() {
        let all = tracing_subscriber::registry().with(Ids);
        tracing::subscriber::with_default(all, || {
            let ids = |span: &Span| {
                let (context, mut sent) = (of(span), std::collections::HashMap::new());
                crate::inject_of(span, &mut sent);
                let id = context.span().span_context().clone();
                let said = format!("00-{}-{}-01", id.trace_id(), id.span_id());
                assert_eq!(sent.get("traceparent"), Some(&said));
                (id.trace_id(), id.span_id())
            };
            let request = tracing::info_span!(parent: None, "request");
            let call = request.in_scope(|| tracing::info_span!("call"));
            let other = request.in_scope(|| tracing::info_span!(parent: None, "request"));
            assert_eq!(crate::trace_id(&call), crate::trace_id(&request));
            assert_eq!(ids(&call).0, ids(&request).0);
            assert_ne!(ids(&call).1, ids(&request).1);
            assert_ne!(ids(&other).0, ids(&request).0);
            assert_eq!(crate::trace_id(&Span::none()), None);
        });
    }
}
