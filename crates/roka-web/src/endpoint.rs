use std::{sync::Arc, time::Duration};

use axum::{
    body::to_bytes,
    extract::{FromRequestParts, RawPathParams, Request},
    http::{HeaderMap, HeaderValue, Method, header, request::Parts},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use roka_core::{Access, Action, Caller, Code, Once, Origin, Refusal, Result};
use serde_json::Value;

use crate::{
    Incoming, Problem, Reply, Route, Server, Visit,
    argument::Described,
    around::{origin, print},
    coming::{Coming, Waits},
    door::Door,
    form,
    handler::Answered,
    live,
    old::Old,
    route::{Call, Options},
};

const KEY: &str = "idempotency-key";
/// It is only tried.
const TRY: &str = "try";

/// A route, ready to answer.
pub struct Endpoint {
    pub(crate) method: Method,
    pub(crate) path: String,
    pub(crate) action: Action,
    pub(crate) options: Options,
    pub(crate) described: Described,
    pub(crate) status: u16,
    pub(crate) answer: Option<Value>,
    pub(crate) maybe: bool,
    /// It changes a record that says which version of it is there.
    pub(crate) versioned: bool,
    /// What the conditions refuse with that whatever it changes may make hold ([`roka_core::Whenever`]), and those who hear of what it
    /// does ([`crate::Module::refuses`]).
    pub(crate) goes_on: Vec<Code>,
    /// What it is for, where that is said: in the description of the interface.
    pub(crate) about: Option<String>,
    /// What has to be filled in for it, where that can be asked.
    pub(crate) form: Option<form::Its>,
    /// Only who holds its permission over everything comes in.
    pub(crate) everywhere: bool,
    /// The kind of record it lists.
    pub(crate) lists: Option<&'static str>,
    pub(crate) call: Call,
}

impl Endpoint {
    pub(crate) fn new(module: &str, route: Route) -> Result<Self, String> {
        let Route {
            method,
            path,
            access,
            name,
            options,
            prepare,
            needs: _, // looked at when the system starts
            form,
            lists,
        } = route;
        if !path.starts_with('/') {
            return Err("an address begins with /".to_owned());
        }
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        // `add`, or with the kind of record it is done to: `unit.add`.
        if !name
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(plain))
        {
            return Err(format!(
                "{name:?} is no name for what it does: give it one with .named(…)"
            ));
        }
        let names = path
            .split('/')
            .filter_map(|part| part.strip_prefix('{')?.strip_suffix('}'));
        let described = Described {
            names: names.map(str::to_owned).collect(),
            ..Described::default()
        };
        let prepared = prepare(described)?;
        if prepared.described.streamed && !options.repeatable && method != Method::GET {
            return Err(
                "a body taken as it comes cannot be known again: say repeatable(\"why\")"
                    .to_owned(),
            );
        }
        let changes = method == Method::POST || method == Method::PATCH;
        if changes && !options.repeatable && matches!(prepared.call, Call::Act { once: false, .. })
        {
            return Err("what takes a Visit works in more than one transaction, so the same request sent again is done again, whatever Idempotency-Key it brings: say repeatable(\"why\") where nothing is lost by it, or take a Tx".to_owned());
        }
        let by_itself = matches!(
            prepared.call,
            Call::Look {
                by_itself: true,
                ..
            } | Call::Act { once: false, .. }
        );
        if options.scoped && !(by_itself && matches!(access, Access::Needs(_))) {
            return Err("scoped() is for what takes a Visit and needs a permission: a Reader and a Tx are looked after anyway".to_owned());
        }
        if options.tried && !matches!(prepared.call, Call::Act { once: true, .. }) {
            return Err("can_be_tried() is for what takes a Tx: any other may do something that nothing undoes".to_owned());
        }
        if let Some(wrong) = options.deprecated.and_then(Old::wrong) {
            return Err(wrong);
        }
        if let Some(form) = &form {
            form.fits(&prepared.described, &prepared.call)?;
        }
        if options.live && method != Method::GET {
            return Err("only what a GET answers is sent live".to_owned());
        }
        if options.live && by_itself {
            return Err("what is sent live takes a Reader: of a Visit nobody knows what its answer hangs on, and it would never be sent again".to_owned());
        }
        if let Some(often) = options.often {
            if !(1..=crate::often::MOST).contains(&often.most) || !often.within.is_positive() {
                return Err("at_most(…) is 1 to 1000 times in some time".to_owned());
            }
            if options.live {
                return Err(
                    "what is sent live is asked again by itself: it is not at_most(…)".to_owned(),
                );
            }
        }
        if options.assistants.is_some() && (options.confirmed || prepared.described.streamed) {
            return Err("an assistant's tool neither asks the person to show anew that it is he nor takes a body as it comes: the person confirms what it changes in our pages".to_owned());
        }
        Ok(Self {
            action: Action {
                access,
                audited: options.audited,
                asks: form.as_ref().map(|form| form.name),
                ..Action::new(format!("{module}.{name}"))
            },
            everywhere: by_itself && !options.scoped,
            lists,
            method,
            path,
            options,
            described: prepared.described,
            status: prepared.status,
            answer: prepared.answer,
            maybe: prepared.maybe,
            versioned: false,
            goes_on: Vec::new(),
            about: None,
            form,
            call: prepared.call,
        })
    }

    /// Where it is: `GET /api/orders`.
    pub(crate) fn at(&self) -> String {
        format!("{} {}", self.method, self.path)
    }

    /// Whether the same request has to bring a key to be known by.
    pub(crate) fn needs_key(&self) -> bool {
        matches!(self.call, Call::Act { once: true, .. })
            && !self.options.repeatable
            && (self.method == Method::POST || self.method == Method::PATCH)
    }

    pub(crate) async fn answer(
        self: &Arc<Self>,
        server: &Arc<Server>,
        request: Request,
    ) -> Response {
        let (mut parts, body) = request.into_parts();
        let origin = origin(server, &parts);
        let if_none_match = parts.headers.get(header::IF_NONE_MATCH).cloned();
        let mut for_all = false;
        let mut asked_at = Vec::new();
        let packs =
            self.reads() && !self.options.shown_once && crate::around::asked_by_us(&parts.headers);
        let answered = async {
            let wanted = Action {
                tried: self.options.tried && parts.headers.get(TRY).is_some_and(|v| v == "true"),
                ..self.action.clone()
            };
            let door = Door {
                action: &wanted,
                ..self.door(false)
            };
            let mut caller = door
                .opens(server, &parts.headers, origin.clone(), true)
                .await?;
            // What anybody who is nobody gets is the same for all of them: it is known again by its print, and may be packed.
            for_all = self.method == Method::GET
                && self.action.access == roka_core::PUBLIC
                && caller.account.is_none();
            let path = path(&mut parts).await;
            if self.options.deprecated.is_some() {
                Old::asked(&self.action.name, &caller);
                asked_at.clone_from(&path);
            }
            if parts.headers.contains_key(TRY) && !wanted.tried {
                return Err(Refusal::new(400, "cannot_be_tried").into());
            }
            let query = query(parts.uri.query());
            let coming = parts.extensions.remove::<Arc<Coming>>();
            let (body, stream) = if self.described.streamed {
                if let Some(coming) = &coming {
                    coming.passed_on();
                }
                (Bytes::new(), Some(body))
            } else {
                let body = to_bytes(body, self.options.body_limit).await;
                (body.map_err(|_| Refusal::new(413, "body_too_large"))?, None)
            };
            // Whoever took his time to send it may have been put out, or lost what he may, since he was let in.
            if coming
                .as_ref()
                .is_some_and(|coming| coming.waited() > TAKES_HIS_TIME)
            {
                caller = door
                    .opens(server, &parts.headers, origin.clone(), false)
                    .await?;
            }
            let action = with_if_match(wanted.clone(), &self.method, &parts.headers, &path)?;
            let waits = parts.extensions.get::<Waits>().and(coming.as_ref());
            let action = Action {
                until: waits.map(|coming| std::time::Instant::now() + coming.left()),
                ..action
            };
            let once = if action.tried {
                None
            } else {
                self.once(&caller, &parts, &body)?
            };
            let incoming = Arc::new(Incoming {
                path,
                query,
                headers: parts.headers,
                body,
                stream: Arc::new(std::sync::Mutex::new(stream)),
                shown_once: self.options.shown_once,
            });
            let line = parts.extensions.remove::<live::OnLine>();
            if self.options.live && (line.is_some() || live::wants(&incoming.headers)) {
                for_all = false;
                return live::stream(
                    self.clone(),
                    server.clone(),
                    incoming,
                    origin,
                    &caller,
                    line,
                );
            }
            let visit = Visit::new(coming.as_ref(), server.cx.clone(), caller, action);
            let reply = self.call(visit, incoming, once).await?;
            let print = (self.options.live && !reply.body.is_empty()).then(|| print(&reply.body));
            let mut response = reply.into_response();
            if let Some(print) =
                print.and_then(|print| HeaderValue::from_str(&format!("\"{print}\"")).ok())
            {
                response.headers_mut().insert(header::ETAG, print);
            }
            Ok(response)
        };
        let mut response = answered
            .await
            .unwrap_or_else(|error| Problem(self.told(error, server.strict)).into_response());
        if let Some(old) = self.options.deprecated {
            old.tell(&mut response, &asked_at);
        }
        let json = |v: &HeaderValue| v.as_bytes().starts_with(b"application/json");
        if packs
            && response
                .headers()
                .get(header::CONTENT_TYPE)
                .is_some_and(json)
        {
            response.extensions_mut().insert(crate::around::MayPack);
        }
        if for_all && response.status() == axum::http::StatusCode::OK {
            return crate::around::for_all(response, if_none_match.as_ref()).await;
        }
        response
    }

    /// Who is calling, if he is let in.
    pub(crate) async fn let_in(
        &self,
        server: &Server,
        headers: &HeaderMap,
        origin: Origin,
        seen: bool,
    ) -> Result<Caller> {
        self.door(false).opens(server, headers, origin, seen).await
    }

    /// What is asked of whoever comes; `tool`: an assistant it was given to, on behalf of the person.
    pub(crate) fn door(&self, tool: bool) -> Door<'_> {
        Door {
            action: &self.action,
            reads: self.reads(),
            before_second_factor: self.options.before_second_factor,
            while_looking: self.options.while_looking,
            as_himself: self.options.as_himself,
            for_guests: self.options.for_guests,
            confirmed: self.options.confirmed,
            assistants: tool,
            always: self.options.always,
            everywhere: self.everywhere,
        }
    }

    fn once(&self, caller: &Caller, parts: &Parts, body: &[u8]) -> Result<Option<Once>> {
        // A body taken as it comes is not there to be known by: such a route is repeatable.
        if !matches!(self.call, Call::Act { once: true, .. }) || self.described.streamed {
            return Ok(None);
        }
        let key = parts
            .headers
            .get(KEY)
            .map(|key| key.to_str().unwrap_or_default());
        let Some(key) = key else {
            if self.needs_key() {
                return Err(Refusal::new(400, "idempotency_key_missing").into());
            }
            return Ok(None);
        };
        let uri = parts.uri.path_and_query().map_or("", |p| p.as_str());
        let content = [uri.as_bytes(), body];
        let once = Once::new(caller, &self.action.name, key, &content);
        Ok(Some(once.ok_or_else(|| {
            Refusal::new(400, "idempotency_key_invalid")
        })?))
    }

    pub(crate) async fn call(
        &self,
        visit: Visit,
        incoming: Arc<Incoming>,
        once: Option<Once>,
    ) -> Result<Reply> {
        match &self.call {
            Call::Look { .. } => Ok(self.seen(visit, incoming).await?.reply),
            Call::Act { act, .. } => {
                let (cx, caller) = (visit.context().clone(), visit.caller().clone());
                let tried = visit.0.action.tried;
                if !tried {
                    self.counted(&visit).await?;
                }
                let done = act(visit, incoming, once).await;
                // What a transaction refused is in the audit already; what a handler of its own refused is written here.
                if let (Err(error), false) = (&done, tried) {
                    cx.record_error(&caller, &self.action.name, true, error)
                        .await;
                }
                if tried {
                    done.map(|_| Reply::empty())
                } else {
                    done
                }
            }
        }
    }

    /// Counts it as one of those he may ask for ([`Route::at_most`]).
    async fn counted(&self, visit: &Visit) -> Result<()> {
        match self.options.often {
            Some(often) => {
                often
                    .count(visit.context(), visit.caller(), &self.action.name)
                    .await
            }
            None => Ok(()),
        }
    }

    /// What a read answers, with what that hangs on. What is refused is in the audit.
    pub(crate) async fn seen(&self, visit: Visit, incoming: Arc<Incoming>) -> Result<Answered> {
        self.counted(&visit).await?;
        let (cx, caller) = (visit.context().clone(), visit.caller().clone());
        let answered = self.look(visit, incoming).await;
        if let Err(error) = &answered {
            cx.record_error(&caller, &self.action.name, false, error)
                .await;
        }
        answered
    }

    /// It is no one transaction.
    pub(crate) fn works_by_itself(&self) -> bool {
        let once = matches!(self.call, Call::Act { once: false, .. });
        once || matches!(
            self.call,
            Call::Look {
                by_itself: true,
                ..
            }
        )
    }

    pub(crate) fn stands_as(&self, caller: &Caller) -> Caller {
        self.door(false).stands_as(caller.clone())
    }

    /// What a form says that it would be refused with is what it may be refused with.
    fn looked(&self, visit: Visit, answered: Result<Answered>) -> Result<Answered> {
        let answered = answered?;
        let whys = answered.reply.whys.iter();
        let Some(why) = whys
            .filter_map(|one| self.is_wrong(&one.code, &one.values))
            .next()
        else {
            return Ok(answered);
        };
        let why = format!("{} says {why}", self.action.name);
        if visit.is_strict() {
            return Err(anyhow::anyhow!(why).into());
        }
        tracing::warn!("{why}");
        Ok(answered)
    }

    pub(crate) async fn look(&self, visit: Visit, incoming: Arc<Incoming>) -> Result<Answered> {
        match &self.call {
            Call::Look { look, .. } => self.looked(visit.clone(), look(visit, incoming).await),
            Call::Act { .. } => Err(anyhow::anyhow!("only what reads is looked at").into()),
        }
    }
}

/// Longer than this no body takes that its sender does not hold back.
const TAKES_HIS_TIME: Duration = Duration::from_secs(1);

/// What is done, with the version the caller saw of the record at the address, where he says it (`If-Match: "3"`). Only what
/// changes something is held to it: a read answers what there is. `*` asks only that the record is there, which whatever opens it
/// asks too (RFC 9110, 13.1.1).
pub(crate) fn with_if_match(
    action: Action,
    method: &Method,
    headers: &HeaderMap,
    path: &[(String, String)],
) -> Result<Action> {
    let Some(said) = headers
        .get(header::IF_MATCH)
        .filter(|_| !matches!(*method, Method::GET | Method::HEAD))
        .filter(|v| v.as_bytes().trim_ascii() != b"*")
    else {
        return Ok(action);
    };
    let version = said
        .to_str()
        .ok()
        .map(|v| v.trim().trim_start_matches("W/").trim_matches('"'))
        .and_then(|v| v.parse::<i64>().ok())
        .ok_or_else(|| Refusal::new(400, "if_match_invalid"))?;
    let ids = path.iter().filter_map(|(_, v)| v.parse().ok()).collect();
    Ok(Action {
        if_match: Some(roka_core::IfMatch { ids, version }),
        ..action
    })
}

async fn path(parts: &mut Parts) -> Vec<(String, String)> {
    match RawPathParams::from_request_parts(parts, &()).await {
        Ok(all) => all
            .iter()
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .collect(),
        Err(_) => Vec::new(),
    }
}

pub(crate) fn query(raw: Option<&str>) -> Vec<(String, String)> {
    let plain = |s: &str| {
        let s = s.replace('+', " ");
        percent_encoding::percent_decode_str(&s)
            .decode_utf8_lossy()
            .into_owned()
    };
    let each = raw
        .unwrap_or_default()
        .split('&')
        .filter(|one| !one.is_empty());
    each.map(|one| {
        let (name, value) = one.split_once('=').unwrap_or((one, ""));
        (plain(name), plain(value))
    })
    .collect()
}
