//! The form of a route: what has to be filled in for it, asked at its address with `/form` behind it ([`crate::Route::asks`]).

use std::sync::Arc;

use axum::http::Method;
use futures_util::future::BoxFuture;
use roka_core::{Access, Action, Asks, Kinds, Plan, Refusal, Result, Schema as _, Standing};
use serde_json::Value;

use crate::{
    Described, Incoming, Reply, Visit,
    endpoint::Endpoint,
    handler::Answered,
    route::{Call, Options},
};

/// What a route says of its form.
#[derive(Clone)]
pub(crate) struct Its {
    /// The type of what is sent, as the code calls it.
    pub name: &'static str,
    schema: fn() -> Value,
    /// The record it is done to, and the operation of it; none where something is made.
    of: Option<(&'static str, &'static str)>,
    plan: fn() -> Result<Plan, String>,
    ask: Arc<Ask>,
}
/// Asks it: of the record with this id, or of none.
type Ask = dyn Fn(Visit, Arc<Plan>, Option<uuid::Uuid>, Arc<Incoming>) -> BoxFuture<'static, Result<Answered>>
    + Send
    + Sync;

impl Its {
    pub(crate) fn of<T: Asks>() -> Self {
        Self {
            name: std::any::type_name::<T>(),
            schema: T::schema,
            of: T::Of::RECORD.map(|record| (record(), T::operation().name())),
            plan: Plan::of::<T>,
            ask: Arc::new(|visit, plan, id, incoming| {
                Box::pin(async move {
                    let reader = visit.reader().await?;
                    // Of something new it is not known yet over what the permission is needed: that is asked where it is made.
                    if T::Of::RECORD.is_none()
                        && let Access::Needs(permission) = visit.0.action.access
                    {
                        reader.require_anywhere(permission)?;
                    }
                    let form = reader.form::<T>(&plan, id, &incoming.query).await?;
                    reader.check_weighed()?;
                    let mut reply = Reply::json(200, &form)?;
                    reply.whys = form.why.into_iter().chain(form.others).collect();
                    Ok(Answered {
                        reply,
                        watched: reader.hangs_on(),
                    })
                })
            }),
        }
    }

    /// Whether the route takes what the form is of, in one transaction.
    pub(crate) fn fits(&self, described: &Described, call: &Call) -> Result<(), String> {
        if described.body.as_ref() != Some(&(self.schema)()) {
            return Err(format!(
                "its form is of {}, and that is not what it takes as Json",
                self.name
            ));
        }
        if !matches!(call, Call::Act { once: true, .. }) {
            return Err("asks::<…>() is for what takes a Tx: what was sent is checked by the form in the transaction that does it".to_owned());
        }
        Ok(())
    }

    /// Whether what it is done to is what its address says: the record at it, and the operation its last part is called by.
    pub(crate) fn fits_address(
        &self,
        does: Option<&(roka_core::Kind, String)>,
        kinds: &Kinds,
    ) -> Result<(), String> {
        let Some((record, operation)) = self.of else {
            return Ok(());
        };
        let fits = does.is_some_and(|(kind, last)| kind.type_name == record && last == operation);
        if !fits {
            return Err(format!(
                "its form says that it does {operation:?} to {record}, and its address does not: the last part of it is the name of the operation, behind the id of the record"
            ));
        }
        let there = kinds.of_type(record).is_some_and(|kind| {
            let mut all = (kind.operations)().into_iter();
            all.any(|(name, _)| name == operation)
        });
        if !there {
            return Err(format!(
                "its form does {operation:?} to {record}, which is not among its operations: Resource::operations"
            ));
        }
        Ok(())
    }
}

impl Endpoint {
    /// What answers its form, where it has one.
    pub(crate) fn its_form(&self) -> Result<Option<Self>, String> {
        let Some(its) = &self.form else {
            return Ok(None);
        };
        let at_address = |p: &&Value| p.get("in").and_then(Value::as_str) == Some("path");
        let path = self.described.parameters.iter().filter(at_address);
        let mut parameters: Vec<_> = path.cloned().collect();
        let record = match its.of {
            None => None,
            Some((record, _)) => {
                // The last of them: `/api/orders/{id}/lines/{line}/cancel` is done to a line.
                let of =
                    |p: &&Value| p.pointer("/schema/x-of").and_then(Value::as_str) == Some(record);
                let name = parameters.iter().rfind(of).and_then(|p| p["name"].as_str());
                let name = name.ok_or_else(|| {
                    format!("its form is about {record}, and its address has the id of none")
                })?;
                Some(name.to_owned())
            }
        };
        let plan = Arc::new((its.plan)()?);
        parameters.extend(plan.parameters());
        let ask = its.ask.clone();
        let look = move |visit, incoming: Arc<Incoming>| -> BoxFuture<'static, _> {
            let id = match &record {
                None => None,
                Some(name) => {
                    let mut all = incoming.path.iter();
                    let id = all.find(|(n, _)| n == name).map(|(_, id)| id.parse());
                    match id {
                        Some(Ok(id)) => Some(id),
                        // An address that cannot be is one that is not there.
                        _ => return Box::pin(async { Err(Refusal::not_found().into()) }),
                    }
                }
            };
            ask(visit, plan.clone(), id, incoming)
        };
        Ok(Some(Self {
            action: Action {
                access: self.action.access,
                ..Action::new(format!("{}_form", self.action.name))
            },
            everywhere: false,
            lists: None,
            method: Method::GET,
            path: format!("{}/form", self.path),
            options: Options {
                live: true,
                before_second_factor: self.options.before_second_factor,
                as_himself: self.options.as_himself,
                ..Options::default()
            },
            described: Described {
                names: self.described.names.clone(),
                parameters,
                ..Described::default()
            },
            status: 200,
            answer: Some(roka_core::AskedForm::schema()),
            maybe: false,
            versioned: false,
            goes_on: Vec::new(),
            form: None,
            about: Some(format!(
                "What is asked of whoever does {} {}, for this one and for him now; done, it is checked by the same.",
                self.method, self.path
            )),
            call: Call::Look {
                by_itself: false,
                look: Arc::new(look),
            },
        }))
    }
}
