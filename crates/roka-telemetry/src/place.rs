use opentelemetry::trace::{SpanContext, SpanId, TraceFlags, TraceId, TraceState};
use tracing::Span;

use crate::spans;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    trace: TraceId,
    span: SpanId,
    apart: bool,
}

impl Place {
    pub fn here() -> Option<Self> {
        let (trace, span) = spans::here()?;
        Some(Self {
            trace,
            span,
            apart: false,
        })
    }

    #[must_use]
    pub fn apart(mut self) -> Self {
        self.apart = true;
        self
    }

    pub fn to_bytes(self) -> Vec<u8> {
        let mut all = self.trace.to_bytes().to_vec();
        all.extend(self.span.to_bytes());
        all.push(u8::from(self.apart));
        all
    }

    pub fn read(said: &[u8]) -> Option<Self> {
        let (trace, rest) = said.split_first_chunk()?;
        let (span, rest) = rest.split_first_chunk()?;
        Some(Self {
            trace: TraceId::from_bytes(*trace),
            span: SpanId::from_bytes(*span),
            apart: rest == [1],
        })
    }

    pub fn goes_on_in(self, span: &Span) {
        if self.apart {
            let state = TraceState::default();
            let to = SpanContext::new(self.trace, self.span, TraceFlags::SAMPLED, true, state);
            spans::link(span, &to);
        } else {
            spans::goes_on_in(span, self.trace, self.span);
        }
    }
}

#[cfg(test)]
mod tests {
    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    #[test]
    fn what_is_put_in_is_found_again() {
        let all = tracing_subscriber::registry().with(spans::Spans { to: None });
        tracing::subscriber::with_default(all, || {
            assert_eq!(Place::here(), None);
            let request = tracing::info_span!("request");
            let here = request.in_scope(Place::here).unwrap();
            assert_eq!(Place::read(&here.to_bytes()), Some(here));
            assert_eq!(Place::read(&here.apart().to_bytes()), Some(here.apart()));
            assert_eq!(Place::read(b"short"), None);
            let task = tracing::info_span!(parent: None, "task");
            here.apart().goes_on_in(&task);
            assert_ne!(crate::trace_id(&task), crate::trace_id(&request));
            here.goes_on_in(&task);
            assert_eq!(crate::trace_id(&task), crate::trace_id(&request));
        });
    }
}
