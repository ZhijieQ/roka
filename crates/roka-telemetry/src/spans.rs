use std::{error::Error, fmt::Debug, sync::Arc, time::Duration};

use opentelemetry::trace::{SpanContext, SpanId, TraceFlags, TraceId, TraceState};
use opentelemetry_sdk::trace::{IdGenerator, RandomIdGenerator};
use tracing::{
    Dispatch, Span, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};
use tracing_subscriber::{Layer, Registry, layer::Context, registry::LookupSpan};

use crate::{
    out::Queue,
    wire::{self, Finished, Said},
};

const MOST: u32 = 128;
const INTERNAL: u8 = 1;

pub(crate) struct Spans {
    pub to: Option<Arc<Queue>>,
}

struct Has {
    trace: TraceId,
    span: SpanId,
    parent: Option<SpanId>,
    from_elsewhere: bool,
    kept: Option<Kept>,
}

struct Kept {
    begun: u64,
    over: u64,
    name: Option<String>,
    kind: u8,
    status: Status,
    status_said: String,
    attributes: Vec<u8>,
    many: u32,
    links: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Unset,
    Error,
    Fine,
}

fn clock() -> u64 {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    u64::try_from(now.as_nanos()).unwrap_or(u64::MAX)
}

impl Kept {
    fn add(&mut self, name: &str, said: Said<'_>) {
        if self.many < MOST {
            wire::attribute(&mut self.attributes, name, said);
        }
        self.many += 1;
    }

    fn says(&mut self, status: Status, said: &str) {
        let adds_nothing = said.is_empty() && status == Status::Error;
        if !(adds_nothing && self.status == status) {
            self.status = status;
            said.clone_into(&mut self.status_said);
        }
    }

    fn text(&mut self, name: &str, said: &str) {
        let is = |one: &str| said.eq_ignore_ascii_case(one);
        match name {
            "otel.name" => self.name = Some(said.to_owned()),
            "otel.kind" => {
                let all = ["internal", "server", "client", "producer", "consumer"];
                if let Some(kind) = (1..)
                    .zip(all)
                    .find_map(|(nth, kind)| is(kind).then_some(nth))
                {
                    self.kind = kind;
                }
            }
            "otel.status_code" if is("ok") => self.says(Status::Fine, ""),
            "otel.status_code" if is("error") => self.says(Status::Error, ""),
            "otel.status_code" => self.says(Status::Unset, ""),
            "otel.status_description" => self.says(Status::Error, said),
            _ => self.add(name, Said::Text(said)),
        }
    }
}

impl Visit for Kept {
    fn record_str(&mut self, field: &Field, said: &str) {
        self.text(field.name(), said);
    }

    fn record_bool(&mut self, field: &Field, is: bool) {
        self.add(field.name(), Said::Bool(is));
    }

    fn record_i64(&mut self, field: &Field, n: i64) {
        self.add(field.name(), Said::Whole(n));
    }

    fn record_u64(&mut self, field: &Field, n: u64) {
        match i64::try_from(n) {
            Ok(n) => self.add(field.name(), Said::Whole(n)),
            Err(_) => self.add(field.name(), Said::Text(&n.to_string())),
        }
    }

    fn record_f64(&mut self, field: &Field, n: f64) {
        self.add(field.name(), Said::Float(n));
    }

    fn record_debug(&mut self, field: &Field, said: &dyn Debug) {
        self.text(field.name(), &format!("{said:?}"));
    }

    fn record_error(&mut self, field: &Field, error: &(dyn Error + 'static)) {
        let (mut from, mut above) = (Vec::new(), error.source());
        while let Some(error) = above {
            from.push(error.to_string());
            above = error.source();
        }
        self.add(field.name(), Said::Text(&error.to_string()));
        self.add(&format!("{}.chain", field.name()), Said::Texts(&from));
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Spans {
    fn on_new_span(&self, said: &Attributes<'_>, id: &Id, all: Context<'_, S>) {
        let Some(span) = all.span(id) else { return };
        let above = span.parent().and_then(|parent| {
            let of = parent.extensions();
            of.get::<Has>().map(|has| (has.trace, has.span))
        });
        let kept = self.to.is_some().then(|| {
            let mut kept = Kept {
                begun: clock(),
                over: 0,
                name: None,
                kind: INTERNAL,
                status: Status::Unset,
                status_said: String::new(),
                attributes: Vec::with_capacity(512),
                many: 0,
                links: Vec::new(),
            };
            said.record(&mut kept);
            kept
        });
        let makes = RandomIdGenerator::default();
        span.extensions_mut().insert(Has {
            trace: above.map_or_else(|| makes.new_trace_id(), |(trace, _)| trace),
            span: makes.new_span_id(),
            parent: above.map(|(_, span)| span),
            from_elsewhere: false,
            kept,
        });
    }

    fn on_record(&self, id: &Id, said: &Record<'_>, all: Context<'_, S>) {
        if let Some(span) = all.span(id)
            && let Some(Has {
                kept: Some(kept), ..
            }) = span.extensions_mut().get_mut()
        {
            said.record(kept);
        }
    }

    fn on_follows_from(&self, id: &Id, from: &Id, all: Context<'_, S>) {
        let from = all.span(from);
        let from = from.and_then(|from| from.extensions().get::<Has>().map(Has::context));
        if let (Some(span), Some(from)) = (all.span(id), from)
            && let Some(Has {
                kept: Some(kept), ..
            }) = span.extensions_mut().get_mut()
        {
            wire::link(&mut kept.links, &from);
        }
    }

    fn on_exit(&self, id: &Id, all: Context<'_, S>) {
        if self.to.is_some()
            && let Some(span) = all.span(id)
            && let Some(Has {
                kept: Some(kept), ..
            }) = span.extensions_mut().get_mut()
        {
            kept.over = clock();
        }
    }

    fn on_close(&self, id: Id, all: Context<'_, S>) {
        let Some(to) = &self.to else { return };
        let Some(span) = all.span(&id) else { return };
        let has = span.extensions_mut().remove::<Has>();
        let Some(has) = has else { return };
        let Some(kept) = &has.kept else { return };
        let name = kept.name.as_deref();
        to.add(&Finished {
            trace: has.trace,
            span: has.span,
            parent: has.parent,
            from_elsewhere: has.from_elsewhere,
            name: [name.unwrap_or(span.name()), "", ""],
            kind: kept.kind,
            begun: kept.begun,
            over: if kept.over == 0 { clock() } else { kept.over },
            attributes: &kept.attributes,
            said: &[],
            dropped: kept.many.saturating_sub(MOST),
            links: &kept.links,
            status: match kept.status {
                Status::Unset => 0,
                Status::Fine => 1,
                Status::Error => wire::ERROR,
            },
            status_said: &kept.status_said,
        });
    }
}

impl Has {
    fn ids(&mut self) -> (TraceId, SpanId) {
        (self.trace, self.span)
    }

    fn context(&self) -> SpanContext {
        SpanContext::new(
            self.trace,
            self.span,
            // Whether another program that we call sends its own spans somewhere is for it to say.
            TraceFlags::SAMPLED,
            false,
            TraceState::default(),
        )
    }
}

fn with<T>(all: &Dispatch, id: &Id, does: impl FnOnce(&mut Has) -> T) -> Option<T> {
    let span = all.downcast_ref::<Registry>()?.span(id)?;
    let mut of = span.extensions_mut();
    of.get_mut::<Has>().map(does)
}

pub(crate) fn of(span: &Span) -> Option<(TraceId, SpanId)> {
    let ours = span.with_subscriber(|(id, all)| with(all, id, Has::ids));
    ours.flatten()
}

pub(crate) fn here() -> Option<(TraceId, SpanId)> {
    tracing::dispatcher::get_default(|all| {
        let now = all.current_span();
        with(all, now.id()?, Has::ids)
    })
}

pub(crate) fn link(span: &Span, to: &SpanContext) {
    span.with_subscriber(|(id, all)| {
        with(all, id, |has| {
            if let Some(kept) = &mut has.kept {
                wire::link(&mut kept.links, to);
            }
        })
    });
}

pub(crate) fn goes_on_in(span: &Span, trace: TraceId, above: SpanId) {
    span.with_subscriber(|(id, all)| {
        with(all, id, |has| {
            has.trace = trace;
            has.parent = Some(above);
            has.from_elsewhere = true;
        })
    });
}

pub struct Call {
    to: Arc<Queue>,
    trace: TraceId,
    above: SpanId,
    begun: u64,
}

impl Call {
    pub fn begins() -> Option<Self> {
        tracing::dispatcher::get_default(|all| {
            let to = all.downcast_ref::<Spans>()?.to.clone()?;
            let now = all.current_span();
            let (trace, above) = with(all, now.id()?, Has::ids)?;
            Some(Self {
                to,
                trace,
                above,
                begun: clock(),
            })
        })
    }

    pub fn over(
        self,
        took: Duration,
        name: [&str; 3],
        said: &[(&'static str, &str)],
        went_wrong: bool,
    ) {
        let took = u64::try_from(took.as_nanos()).unwrap_or(u64::MAX);
        self.to.add(&Finished {
            trace: self.trace,
            span: RandomIdGenerator::default().new_span_id(),
            parent: Some(self.above),
            from_elsewhere: false,
            name,
            kind: wire::CLIENT,
            begun: self.begun,
            over: self.begun.saturating_add(took),
            attributes: &[],
            said,
            dropped: 0,
            links: &[],
            status: if went_wrong { wire::ERROR } else { 0 },
            status_said: "",
        });
    }
}
