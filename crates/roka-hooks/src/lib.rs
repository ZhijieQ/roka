//! Other systems told what became of records here (webhooks out, and the changes one may fetch), and what other systems send here
//! (webhooks in). Every address is reached through [`roka_calls::Outgoing`].

extern crate roka_core as roka;

mod changes;
mod inbound;
mod out;
mod send;
mod sign;

pub use inbound::{
    Answer, Arrival, Arrived, Inbound, Judge, Message, Received, Sources, Stopped, Verify,
};
pub use out::{Delivery, Hook};

/// The header `webhook-signature` of a message, as Standard Webhooks has it: one signature for each secret. For a system's tests,
/// which send here as another system would.
pub fn signature(secrets: &[&str], id: &str, at: i64, body: &[u8]) -> String {
    sign::signature(secrets, id, at, body)
}

use std::{sync::Arc, time::Duration};

use roka_core::{Passes, Permission, Round, Tx, Vouched};
use roka_web::{Module, PUBLIC, SIGNED_IN, delete, get, post, put};

/// To say which other systems are told of changes, and as whom what others send here is done.
pub const MANAGE: Permission = Permission::new(
    "hooks.manage",
    "Say which other systems are told of changes, and as whom what others send is done",
);

/// The columns that hold something sealed, for when the keys are changed.
pub const SEALED: [roka_guard::Place; 4] =
    [out::SECRET, out::OLDER, inbound::SECRET, inbound::BODY];

pub use out::after_a_copy;

/// Reads one round of changes for the hooks up to `up_to`, a point taken earlier (`pg_snapshot_xmin`): for a test that commits a
/// transaction between taking it and reading.
#[doc(hidden)]
pub async fn read_round_up_to(cx: &roka_core::Context, up_to: String) -> roka_core::Result<bool> {
    out::read_round(cx, Some(up_to)).await
}

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Migrations = roka_core::migrations!("migrations", "hooks");

/// The routes, the tasks and the rounds.
pub fn module() -> Module {
    Module::new("hooks")
        .permissions(&[MANAGE])
        .hears(|tx: Tx, asked: Arc<Passes>| async move {
            out::there(&tx, &asked).await?;
            inbound::there(&tx, &asked).await
        })
        .hears(|tx: Tx, it: Arc<Vouched>| async move {
            for table in ["hook", "source"] {
                let sql =
                    format!("UPDATE roka_hooks.{table} SET vouched_by = $2 WHERE id = ANY ($1)");
                tx.execute(&sql, &[&it.ids, &it.by]).await?;
            }
            Ok(())
        })
        .notices(&["roka.hooks.stopped"])
        .task::<send::Send>()
        .task::<inbound::Taking>()
        .task::<inbound::Telling>()
        .round(Round::every(
            Duration::from_secs(5),
            "hooks.tail",
            out::tail,
        ))
        .round(Round::every(
            Duration::from_hours(1),
            "hooks.forget_deliveries",
            out::forget_old,
        ))
        .round(Round::every(
            Duration::from_hours(1),
            "hooks.forget_received",
            inbound::forget_old,
        ))
        .axum(PUBLIC, inbound::router())
        .describes("POST /api/inbound/{source}", inbound::described())
        .routes([
            get("/api/changes", SIGNED_IN, changes::changes)
                .refuses(&["after_invalid", "kind_unknown"])
                .live(),
            get("/api/hooks", MANAGE, out::hooks),
            post("/api/hooks", MANAGE, out::add)
                .confirmed()
                .shown_once(),
            get("/api/hooks/kinds", MANAGE, out::kinds),
            put("/api/hooks/{id}", MANAGE, out::change).confirmed(),
            delete("/api/hooks/{id}", MANAGE, out::remove).confirmed(),
            post("/api/hooks/{id}/secret", MANAGE, out::new_secret)
                .confirmed()
                .shown_once(),
            get("/api/hooks/{id}/deliveries", MANAGE, out::deliveries),
            post("/api/hooks/deliveries/{id}/again", MANAGE, out::again)
                .refuses(&["delivery_waiting"])
                .repeatable("it is sent again, and the other side knows it by its id"),
            get("/api/inbound/sources", MANAGE, inbound::sources),
            put("/api/inbound/sources/{name}", MANAGE, inbound::set_source).confirmed(),
            get("/api/inbound/stuck", MANAGE, inbound::stuck),
            get("/api/inbound/received/{id}", MANAGE, inbound::received),
            post("/api/inbound/received/{id}/again", MANAGE, inbound::again)
                .refuses(&["not_stuck"])
                .repeatable("what came is done once"),
            post("/api/inbound/received/{id}/drop", MANAGE, inbound::let_go)
                .refuses(&["not_stuck"])
                .confirmed(),
        ])
}
