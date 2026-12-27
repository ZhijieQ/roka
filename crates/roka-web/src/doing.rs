//! An operation of a record at its own address, with nothing of it said twice: [`operation`].

use std::{future::Future, sync::Arc};

use roka_core::{Access, Id, Opened, Operation, Resource, Result, Schema, Tx};
use serde::de::DeserializeOwned;

use crate::{
    Argument, Described, Incoming, Json, Path, Route, SIGNED_IN,
    route::{post, put},
};

/// What an operation does to a record once it is locked: `async fn(&Tx, &mut T) -> Result<()>`, with what is sent for it behind, where
/// anything is.
#[diagnostic::on_unimplemented(
    message = "this does nothing to a record",
    note = "an operation is done by an `async fn(&Tx, &mut T) -> Result<()>`, or `async fn(&Tx, &mut T, Input) -> Result<()>`",
    note = "what it waits for has to be Send"
)]
pub trait Does<'a, T, I>: Send + Sync {
    type Doing: Future<Output = Result<()>> + Send + 'a;
    fn does(&self, tx: &'a Tx, it: &'a mut T, said: I) -> Self::Doing;
}

impl<'a, T: 'a, F, Fut> Does<'a, T, ()> for F
where
    F: Fn(&'a Tx, &'a mut T) -> Fut + Send + Sync,
    Fut: Future<Output = Result<()>> + Send + 'a,
{
    type Doing = Fut;
    fn does(&self, tx: &'a Tx, it: &'a mut T, (): ()) -> Fut {
        self(tx, it)
    }
}
impl<'a, T: 'a, I, F, Fut> Does<'a, T, (I,)> for F
where
    F: Fn(&'a Tx, &'a mut T, I) -> Fut + Send + Sync,
    Fut: Future<Output = Result<()>> + Send + 'a,
{
    type Doing = Fut;
    fn does(&self, tx: &'a Tx, it: &'a mut T, (said,): (I,)) -> Fut {
        self(tx, it, said)
    }
}

/// What is sent for it: nothing, or one thing as JSON.
pub struct Sent<I>(I);

impl Argument for Sent<()> {
    type Plan = ();
    fn plan(_: &mut Described) -> Result<(), String> {
        Ok(())
    }
    fn take((): &(), _: &Incoming) -> Result<Self> {
        Ok(Self(()))
    }
}
impl<I: DeserializeOwned + Schema + Send + 'static> Argument for Sent<(I,)> {
    type Plan = <Json<I> as Argument>::Plan;
    fn plan(described: &mut Described) -> Result<Self::Plan, String> {
        Json::<I>::plan(described)
    }
    fn take(plan: &Self::Plan, from: &Incoming) -> Result<Self> {
        Json::<I>::take(plan, from).map(|Json(said)| Self((said,)))
    }
}

/// Does an operation to the record at this address (`/api/orders/{id}`): locks it for that, has `does` change it, saves it, and answers
/// with it as it is then, opened ([`Opened`]). Where the operation is asked for hangs on its name, which is said nowhere else: `cancel` is
/// `POST /api/orders/{id}/cancel`, `change` is `PUT /api/orders/{id}`; in the audit it is `orders.order.cancel`. Who may do it the
/// operation says: where nobody may without one permission, the address needs that; else whoever is signed in may ask.
///
/// ```ignore
/// operation("/api/orders/{id}", cancelling, cancel)
///
/// async fn cancel(tx: &Tx, order: &mut Order) -> Result<()> {
///     order.status = Status::Cancelled;
///     put_back(tx, order.id).await
/// }
/// ```
///
/// What answers with something else, asks a form ([`Route::asks`]), takes the record away or out of the sight of who does it is a
/// `post` of its own, with a handler that calls [`Tx::lock`], [`Tx::save`] and [`roka_core::Reader::open`] itself.
pub fn operation<T, I, F>(path: &str, operation: fn() -> Operation<T>, does: F) -> Route
where
    T: Resource + Schema,
    I: Send + 'static,
    F: for<'a> Does<'a, T, I> + 'static,
    Sent<I>: Argument,
{
    let does = Arc::new(does);
    let handler = move |tx: Tx, Path(id): Path<Id<T>>, Sent(said): Sent<I>| {
        let does = does.clone();
        async move {
            let mut it = tx.lock(id, operation()).await?;
            does.does(&tx, &mut it, said).await?;
            tx.save(&mut it).await?;
            let opened: Opened<T> = tx.open(id).await?;
            Ok(Json(opened))
        }
    };
    let name = operation().name();
    let access = operation().needed().map_or(SIGNED_IN, Access::Needs);
    let route = if name == "change" {
        put(path, access, handler)
    } else {
        post(&format!("{path}/{name}"), access, handler)
    };
    let mut route = route.named(&format!("{}.{name}", T::NAME));
    if name == "remove" || !T::operations().iter().any(|one| one.name() == name) {
        let kind = T::NAME;
        let said = format!(
            "it does {name:?} to a {kind}, which is none of its operations (Resource::operations), or takes it away: then nothing is there to answer with, and it is a `delete`"
        );
        route.prepare = Box::new(move |_| Err(said));
    }
    route
}
