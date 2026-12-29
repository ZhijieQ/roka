use std::sync::Arc;

use axum::http::Method;
use futures_util::future::BoxFuture;
use roka_core::{
    Access, Asks, Code, Groups, InList, ListQuery, Listing, Needs, Once, Page, Reader, Resource,
    Result, Schema,
};
use serde_json::{Value, json};

use crate::{
    Act, Described, Handler, Incoming, Look, Output, Reply, Visit, argument::AsFile, form,
    handler::Answered, often::Often, old::Old, reply::Listed,
};

/// An address with what answers it and who it is for. `get`, `post`, `put`, `patch`, `delete` and `list` make one.
pub struct Route {
    pub(crate) method: Method,
    pub(crate) path: String,
    pub(crate) access: Access,
    /// Within its module; `module.name` is the action in the audit and the operation in the OpenAPI description.
    pub(crate) name: String,
    pub(crate) options: Options,
    pub(crate) prepare: Box<dyn FnOnce(Described) -> Result<Prepared, String> + Send + Sync>,
    /// What it needs an index for, by table.
    pub(crate) needs: Vec<(&'static str, Needs)>,
    /// What has to be filled in for it is asked at its address with `/form` behind it.
    pub(crate) form: Option<form::Its>,
    /// The kind of record it lists.
    pub(crate) lists: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub(crate) struct Options {
    pub repeatable: bool,
    pub audited: bool,
    pub live: bool,
    pub confirmed: bool,
    pub before_second_factor: bool,
    pub while_looking: bool,
    pub as_himself: bool,
    pub for_guests: bool,
    pub shown_once: bool,
    pub scoped: bool,
    pub always: bool,
    pub tried: bool,
    pub often: Option<Often>,
    pub body_limit: usize,
    /// What it is refused with, besides what any route is ([`crate::codes`]).
    pub refuses: Vec<Code>,
    /// What it does to records, by kind and operation: what its address says, and [`Route::does`].
    pub does: Vec<(&'static str, String)>,
    pub deprecated: Option<Old>,
    /// It is a tool an AI assistant may be given, and when to use it.
    pub assistants: Option<&'static str>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            repeatable: false,
            audited: true,
            live: false,
            confirmed: false,
            before_second_factor: false,
            while_looking: false,
            as_himself: false,
            for_guests: false,
            shown_once: false,
            scoped: false,
            always: false,
            tried: false,
            often: None,
            body_limit: BODY,
            refuses: Vec::new(),
            does: Vec::new(),
            deprecated: None,
            assistants: None,
        }
    }
}

/// Two megabytes.
const BODY: usize = 2 << 20;

/// What is worked out of a handler when the program starts.
pub(crate) struct Prepared {
    pub described: Described,
    pub status: u16,
    pub answer: Option<Value>,
    pub maybe: bool,
    pub call: Call,
}

type Looks = dyn Fn(Visit, Arc<Incoming>) -> BoxFuture<'static, Result<Answered>> + Send + Sync;
type Acts =
    dyn Fn(Visit, Arc<Incoming>, Option<Once>) -> BoxFuture<'static, Result<Reply>> + Send + Sync;

#[derive(Clone)]
pub(crate) enum Call {
    /// `by_itself`: with a [`Visit`], in no one transaction.
    Look {
        by_itself: bool,
        look: Arc<Looks>,
    },
    Act {
        once: bool,
        act: Arc<Acts>,
    },
}

impl Route {
    fn new(
        method: Method,
        path: &str,
        access: Access,
        name: &str,
        prepare: impl FnOnce(Described) -> Result<Prepared, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            method,
            path: path.to_owned(),
            access,
            name: name.to_owned(),
            options: Options::default(),
            prepare: Box::new(prepare),
            needs: Vec::new(),
            form: None,
            lists: None,
        }
    }

    /// Where it is: `GET /api/orders`.
    pub fn at(&self) -> String {
        format!("{} {}", self.method, self.path)
    }

    /// What it needs an index for, by table.
    pub fn needs(&self) -> &[(&'static str, Needs)] {
        &self.needs
    }

    /// Whether it is a tool an assistant may be given.
    pub fn is_for_assistants(&self) -> bool {
        self.options.assistants.is_some()
    }

    /// The permission it needs, if it is one.
    pub fn permission(&self) -> Option<roka_core::Permission> {
        match self.access {
            Access::Needs(permission) => Some(permission),
            Access::Public | Access::SignedIn => None,
        }
    }

    /// The name it has in the audit and in the OpenAPI description, behind that of its module: `cancel` makes `orders.cancel`. Without
    /// it, the method and the address make one.
    #[must_use]
    pub fn named(mut self, name: &str) -> Self {
        self.name = name.to_owned();
        self
    }
    /// The same request can be done twice and nothing is lost by it, for the reason given: it needs no `Idempotency-Key`.
    #[must_use]
    pub fn repeatable(mut self, _why: &'static str) -> Self {
        self.options.repeatable = true;
        self
    }
    /// What goes well is not in the audit, for the reason given. What is refused still is.
    #[must_use]
    pub fn unaudited(mut self, _why: &'static str) -> Self {
        self.options.audited = false;
        self
    }
    /// Asked for with `Accept: text/event-stream` the answer comes as an event, and again whenever it has become another. Who asks
    /// and what he may see is looked at anew each time.
    #[must_use]
    pub fn live(mut self) -> Self {
        self.options.live = true;
        self
    }
    /// Only for who has shown in the last minutes that it is he (`POST /api/auth/confirm`).
    #[must_use]
    pub fn confirmed(mut self) -> Self {
        self.options.confirmed = true;
        self
    }
    /// Also for who has yet to set up the second factor that is wanted of him: signing in, and setting it up.
    #[must_use]
    pub fn before_second_factor(mut self) -> Self {
        self.options.before_second_factor = true;
        self
    }
    /// Also for who looks as another, though it is no read: to end that.
    #[doc(hidden)]
    #[must_use]
    pub fn while_looking(mut self) -> Self {
        self.options.while_looking = true;
        self
    }
    /// Done by who he is himself and by what he may, also while he sits in the seat of another in a system for trying (`caller.seat` says
    /// whose): what he says of the system is his, whoever he plays.
    #[must_use]
    pub fn as_himself(mut self) -> Self {
        self.options.as_himself = true;
        self
    }
    /// Done also while the system as a whole may only be looked at ([`roka_core::Bounds`]), for the reason given: what lets people in, what
    /// gives them what is there to take away, what ends something begun. Every other that is no GET is refused then.
    #[must_use]
    pub fn always(mut self, _why: &'static str) -> Self {
        self.options.always = true;
        self
    }
    /// Also for guests: accounts that reach the addresses which say this, and no other. Without it a guest is refused where one has to be
    /// signed in, and is nobody where anybody may ask.
    #[must_use]
    pub fn for_guests(mut self) -> Self {
        self.options.for_guests = true;
        self
    }
    /// There is something secret in the answer that is shown this once: the same request sent again is told so.
    #[must_use]
    pub fn shown_once(mut self) -> Self {
        self.options.shown_once = true;
        self
    }
    /// What takes a [`Visit`] says by itself over which data the permission is needed (`require`, a rule with `may`, with its readers
    /// and transactions), before it does anything. Without this only who holds it over everything comes in; and an answer for
    /// which it was never asked is not given.
    #[must_use]
    pub fn scoped(mut self) -> Self {
        self.options.scoped = true;
        self
    }
    /// With `Try: true` it says what would come of it and leaves nothing behind ([`roka_core::Action::tried`]): 204, or why not. For
    /// a form that wants to know before it is sent, and for many rows of a table. No refusal of a try is written down, so what
    /// somebody could guess a secret by is not to be tried.
    #[must_use]
    pub fn can_be_tried(mut self) -> Self {
        self.options.tried = true;
        self
    }
    /// Each caller asks for it so many times at most in any stretch of time so long, over all instances: for what costs much, or
    /// sends something to somebody. More of it is refused (429 `too_many_attempts`, with how long he waits). Who is signed in is
    /// counted by his account, a program by its key, anybody else by the network he comes from; a try and what is refused for how it
    /// was asked count nothing.
    #[must_use]
    pub fn at_most(mut self, times: u16, within: jiff::SignedDuration) -> Self {
        let most = i32::from(times);
        self.options.often = Some(Often { most, within });
        self
    }
    /// A tool an AI assistant may be given (MCP), with what it is for and when to use it, and when not: an AI reads it to choose.
    /// What only reads it does when it is asked; what changes something waits until the person confirms it in our own pages.
    #[must_use]
    pub fn for_assistants(mut self, when: &'static str) -> Self {
        self.options.assistants = Some(when);
        self
    }
    /// The codes it is refused with, for whoever calls it: the description of the interface names them, and what is generated from it
    /// knows them. Those any route may answer (`not_allowed`, `input_invalid`) need not be said, nor those of the operation of a
    /// record that this address does ([`roka_core::Operation::when`]), or that is said by [`Route::does`]. Outside of production one that is answered and was not said
    /// is a mistake of the program: 500, which says so. One that tells something is a [`Code`] that says what,
    /// `.refuses(&[Code::new("over_the_limit").tells::<Money>("left")])`: told without it, or with something else, is the same mistake.
    #[must_use]
    pub fn refuses(mut self, codes: &[impl Into<Code> + Clone]) -> Self {
        self.options
            .refuses
            .extend(codes.iter().cloned().map(Into::into));
        self
    }
    /// It does this, though its address does not say so: `POST /api/orders/{id}/pay` that is done to a payment
    /// (`.does(paying())`), or `POST /api/orders`, which makes one ([`roka_core::Tx::insert_by`]). Its codes are then those of this
    /// route, and need not be said again. Of `/api/orders/{id}/refund` it is known by itself.
    #[must_use]
    pub fn does<T: Resource>(mut self, operation: roka_core::Operation<T>) -> Self {
        let (name, codes) = operation.codes();
        self.options.does.push((T::NAME, name.to_owned()));
        self.options.refuses.extend(codes);
        self
    }
    /// What has to be filled in for it is asked at its address with `/form` behind it: what there is to choose from, how much at most, what
    /// stands there usually, and what is in the way ([`Asks`]). `T` is what it takes as [`crate::Json`], and the transaction that does it
    /// checks what came by the same: [`roka_core::Tx::lock_for`], or [`roka_core::Tx::fits`] where it makes something. One that does
    /// neither is a mistake of the program: 500, and nothing is done.
    #[must_use]
    pub fn asks<T: Asks>(mut self) -> Self {
        self.form = Some(form::Its::of::<T>());
        self
    }
    /// It is to go, on this day (`"2027-06-01"`), for what is there now instead (`"/api/orders/{id}"`): each answer says so by its
    /// headers (`Sunset`, `Link`), the description too, and `app.http.deprecated` counts which program still asks for it.
    #[must_use]
    pub fn deprecated(mut self, goes: &'static str, instead: &'static str) -> Self {
        self.options.deprecated = Some(Old { goes, instead });
        self
    }
    #[must_use]
    pub fn asked_with(mut self, parameters: Vec<Value>) -> Self {
        let prepare = self.prepare;
        self.prepare = Box::new(move |mut described| {
            described.parameters.extend(parameters);
            prepare(described)
        });
        self
    }
    /// How many bytes the body may have; two megabytes where nothing is said.
    #[must_use]
    pub fn body_limit(mut self, bytes: usize) -> Self {
        self.options.body_limit = bytes;
        self
    }
}

/// What it is called where nothing else is said: by what the interface itself is, which does not change when the function is
/// renamed. `POST /api/orders/{id}/cancel` is `post_orders_id_cancel`.
fn name_of(method: &Method, path: &str) -> String {
    let parts = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != "api")
        .map(|part| part.trim_start_matches('{').trim_end_matches('}'));
    let parts = std::iter::once(method.as_str().to_lowercase()).chain(parts.map(|p| {
        p.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect()
    }));
    parts.collect::<Vec<String>>().join("_")
}

/// Answers a GET: it changes nothing.
pub fn get<S: Look, A, H: Handler<S, A>>(
    path: &str,
    access: impl Into<Access>,
    handler: H,
) -> Route {
    look(Method::GET, path, access.into(), handler)
}

/// Answers a question that has no room in an address: a POST that changes nothing, and is held to be a read as a GET is.
pub fn ask<S: Look, A, H: Handler<S, A>>(
    path: &str,
    access: impl Into<Access>,
    handler: H,
) -> Route {
    look(Method::POST, path, access.into(), handler)
}

fn look<S: Look, A, H: Handler<S, A>>(
    method: Method,
    path: &str,
    access: Access,
    handler: H,
) -> Route {
    let name = name_of(&method, path);
    Route::new(method, path, access, &name, |mut described| {
        let ready = handler.ready(&mut described)?;
        Ok(Prepared {
            described,
            status: H::Answer::STATUS,
            answer: H::Answer::schema(),
            maybe: H::Answer::MAYBE,
            call: Call::Look {
                by_itself: S::BY_ITSELF,
                look: Arc::new(move |visit, incoming| S::look(visit, ready.clone(), incoming)),
            },
        })
    })
}

fn act<S: Act, A, H: Handler<S, A>>(
    method: Method,
    path: &str,
    access: Access,
    handler: H,
) -> Route {
    let name = name_of(&method, path);
    Route::new(method, path, access, &name, |mut described| {
        let ready = handler.ready(&mut described)?;
        Ok(Prepared {
            described,
            status: H::Answer::STATUS,
            answer: H::Answer::schema(),
            maybe: H::Answer::MAYBE,
            call: Call::Act {
                once: S::ONCE,
                act: Arc::new(move |visit, incoming, once| {
                    S::act(visit, ready.clone(), incoming, once)
                }),
            },
        })
    })
}

/// Does something. It is asked for with an `Idempotency-Key`: the same request sent again gets the same answer and does nothing.
pub fn post<S: Act, A, H: Handler<S, A>>(
    path: &str,
    access: impl Into<Access>,
    handler: H,
) -> Route {
    act(Method::POST, path, access.into(), handler)
}
/// Puts what is there into another state, the same however often it is asked for.
pub fn put<S: Act, A, H: Handler<S, A>>(
    path: &str,
    access: impl Into<Access>,
    handler: H,
) -> Route {
    act(Method::PUT, path, access.into(), handler)
}
/// Changes a part of what is there. It needs an `Idempotency-Key`, as `post` does.
pub fn patch<S: Act, A, H: Handler<S, A>>(
    path: &str,
    access: impl Into<Access>,
    handler: H,
) -> Route {
    act(Method::PATCH, path, access.into(), handler)
}
pub fn delete<S: Act, A, H: Handler<S, A>>(
    path: &str,
    access: impl Into<Access>,
    handler: H,
) -> Route {
    act(Method::DELETE, path, access.into(), handler)
}

/// Answers with the records of a [`Resource`] that the caller may see, by pages or on and on, as the [`Listing`] allows; to who asks
/// for `text/csv`, where it allows that, with all of them as a file ([`Listing::exported`]).
pub fn list<T: Resource + Schema>(
    path: &str,
    access: impl Into<Access>,
    listing: Listing<T>,
) -> Route {
    let listing = Arc::new(listing);
    let parameters = listing.parameters();
    let needs = listing.needs();
    let (exported, tells_can) = (listing.is_exported(), listing.tells_can());
    let has_groups = listing.has_groups();
    let handler = move |db: Reader, query: ListQuery, AsFile(as_file): AsFile| {
        let listing = listing.clone();
        async move {
            Ok(if as_file {
                Listed::File(db.export(&listing, &query).await?)
            } else if let Some(groups) = db.list_grouped(&listing, &query).await? {
                Listed::InGroups(groups)
            } else if let Some(page) = db.list_with_can(&listing, &query).await? {
                Listed::WithCan(page)
            } else {
                Listed::Page(db.list(&listing, &query).await?)
            })
        }
    };
    let mut route = get(path, access, handler);
    let prepare = route.prepare;
    route.name = format!("list_{}", T::NAME);
    route.needs = needs;
    route.lists = Some(T::NAME);
    route.prepare = Box::new(move |mut described| {
        described.parameters.extend(parameters);
        described.exported = exported;
        let mut prepared = prepare(described)?;
        if tells_can {
            prepared.answer = <Page<InList<T>> as Output>::schema();
        }
        let named = Listing::<T>::tells_names().map(|one| {
            let of = json!({"type": "object", "additionalProperties": {"type": "string"}});
            (one.field.to_owned(), of)
        });
        let named: serde_json::Map<_, _> = named.collect();
        if !named.is_empty()
            && let Some(answer) = &mut prepared.answer
        {
            answer["properties"]["names"] = json!({
                "type": "object", "additionalProperties": false, "properties": named,
                "description": "Asked with tells=names: what those are called that a field of these names, by the field and the id. One that is not there is not his to see, or is called nothing.",
            });
        }
        if has_groups {
            let page = prepared.answer.take();
            prepared.answer = Some(json!({"anyOf": [page, <Groups<InList<T>>>::schema()]}));
        }
        Ok(prepared)
    });
    route
}
