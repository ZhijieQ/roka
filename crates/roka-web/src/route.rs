use std::sync::Arc;

use axum::http::Method;
use futures_util::future::BoxFuture;
use roka_core::{Access, ListQuery, Listing, Needs, Once, Reader, Resource, Result, Schema};
use serde_json::Value;

use crate::{Act, Described, Handler, Incoming, Look, Output, Reply, Visit, handler::Answered};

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
}

#[derive(Clone, Debug)]
pub(crate) struct Options {
    pub repeatable: bool,
    pub audited: bool,
    pub live: bool,
    pub confirmed: bool,
    pub before_second_factor: bool,
    pub shown_once: bool,
    pub body_limit: usize,
    /// It is a tool an AI assistant may be given, and when to use it.
    pub assistants: Option<&'static str>,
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
    Look(Arc<Looks>),
    Act { once: bool, act: Arc<Acts> },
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
            options: Options {
                repeatable: false,
                audited: true,
                live: false,
                confirmed: false,
                before_second_factor: false,
                shown_once: false,
                body_limit: BODY,
                assistants: None,
            },
            prepare: Box::new(prepare),
            needs: Vec::new(),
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
    /// There is something secret in the answer that is shown this once: the same request sent again is told so.
    #[must_use]
    pub fn shown_once(mut self) -> Self {
        self.options.shown_once = true;
        self
    }
    /// A tool an AI assistant may be given (MCP), with what it is for and when to use it, and when not: an AI reads it to choose.
    /// What only reads it does when it is asked; what changes something waits until the person confirms it in our own pages.
    #[must_use]
    pub fn for_assistants(mut self, when: &'static str) -> Self {
        self.options.assistants = Some(when);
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
    Route::new(
        Method::GET,
        path,
        access.into(),
        &name_of(&Method::GET, path),
        |mut described| {
            let ready = handler.ready(&mut described)?;
            Ok(Prepared {
                described,
                status: H::Answer::STATUS,
                answer: H::Answer::schema(),
                maybe: H::Answer::MAYBE,
                call: Call::Look(Arc::new(move |visit, incoming| {
                    S::look(visit, ready.clone(), incoming)
                })),
            })
        },
    )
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

/// Answers with the records of a [`Resource`] that the caller may see, by pages or on and on, as the [`Listing`] allows.
pub fn list<T: Resource + Schema>(
    path: &str,
    access: impl Into<Access>,
    listing: Listing<T>,
) -> Route {
    let listing = Arc::new(listing);
    let parameters = listing.parameters();
    let needs = listing.needs();
    let handler = move |db: Reader, query: ListQuery| {
        let listing = listing.clone();
        async move { db.list(&listing, &query).await }
    };
    let mut route = get(path, access, handler);
    let prepare = route.prepare;
    route.name = format!("list_{}", T::NAME);
    route.needs = needs;
    route.prepare = Box::new(move |mut described| {
        described.parameters.extend(parameters);
        prepare(described)
    });
    route
}
