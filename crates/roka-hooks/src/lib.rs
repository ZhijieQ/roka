//! Other systems told what became of records here (webhooks out, and the changes one may fetch), and what other systems send here
//! (webhooks in). Every address is reached through [`roka_calls::Outgoing`].

extern crate roka_core as roka;

mod changes;
mod inbound;
mod out;
mod send;
mod sign;
mod troubled;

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

use roka_core::{GoesCold, GoesWarm, OLD_DATA, Passes, Permission, Round, Setting, Tx, Vouched};
use roka_web::{Glance, Module, PUBLIC, SIGNED_IN, delete, get, post, put};

/// To say which other systems are told of changes, and as whom what others send here is done.
pub const MANAGE: Permission = Permission::new(
    "hooks.manage",
    "Say which other systems are told of changes, and as whom what others send is done",
);

/// After how many days what went between this system and others, and came to its end, is put aside; none: it stays where it is.
pub const WARM_AFTER: Setting<Option<i64>> = Setting::new(
    "hooks.warm_after_days",
    "Days until what went between this system and others is put aside",
    || None,
)
.least(1)
.most(36_500)
.for_all()
.in_group(OLD_DATA);

/// After how many days what was put aside of it is pressed; none: it stays as it is.
pub const COLD_AFTER: Setting<Option<i64>> = Setting::new(
    "hooks.cold_after_days",
    "Days until what went between this system and others is pressed",
    || None,
)
.least(1)
.most(36_500)
.for_all()
.in_group(OLD_DATA);

pub(crate) const DELIVERED: &str = "hooks.delivered";
/// Told when what another system sent waits for a person, or does no more.
pub(crate) const STUCK: &str = "roka.hooks.stuck";

/// The columns that hold something sealed, for when the keys are changed.
pub const SEALED: [roka_guard::Place; 4] =
    [out::SECRET, out::OLDER, inbound::SECRET, inbound::BODY];

pub use out::after_a_copy;
pub use send::SERVICE;
pub use troubled::{Stuck, Troubled, begin_anew, stuck, troubled};

/// Reads one round of changes for the hooks up to `up_to`, a point taken earlier (`pg_snapshot_xmin`): for a test that commits a
/// transaction between taking it and reading.
#[doc(hidden)]
pub async fn read_round_up_to(cx: &roka_core::Context, up_to: String) -> roka_core::Result<bool> {
    out::read_round(cx, Some(up_to)).await
}

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Set = roka_core::migrations!("migrations", "hooks");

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
        .topics(&[STUCK])
        .glance(Glance::new("hooks.stuck", MANAGE, troubled::stuck_now))
        .task::<send::Send>()
        .task::<inbound::Taking>()
        .task::<inbound::Telling>()
        .round(
            Round::every(Duration::from_secs(5), "hooks.tail", out::tail)
                .at_least_every(Duration::from_mins(5)),
        )
        .setting(&WARM_AFTER)
        .warm(GoesWarm::rows(
            (DELIVERED, "roka_hooks.delivery"),
            "at",
            &WARM_AFTER,
            "roka_hooks.delivery.state = 'sent'",
        ))
        .warm(GoesWarm::rows(
            ("hooks.received", "roka_hooks.received"),
            "at",
            &WARM_AFTER,
            "roka_hooks.received.state IN ('done', 'dropped')",
        ))
        .setting(&COLD_AFTER)
        .cold(GoesCold::rows(DELIVERED, "hook_id", &COLD_AFTER))
        .cold(GoesCold::rows("hooks.received", "id", &COLD_AFTER))
        .may_be_pressed(
            "roka_hooks.delivery",
            "what was sent is looked at, and only what waits is counted",
        )
        .may_be_pressed(
            "roka_hooks.received",
            "whether it came before is known of it elsewhere, by its key",
        )
        .round(Round::every(
            Duration::from_hours(1),
            "hooks.forget_known",
            inbound::forget_known,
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
            put("/api/hooks/{id}", MANAGE, out::change)
                .always("one that stopped is put right")
                .confirmed(),
            delete("/api/hooks/{id}", MANAGE, out::remove).confirmed(),
            post("/api/hooks/{id}/secret", MANAGE, out::new_secret)
                .confirmed()
                .shown_once(),
            get("/api/hooks/{id}/deliveries", MANAGE, out::deliveries),
            post("/api/hooks/deliveries/{id}/again", MANAGE, out::again)
                .always("what was begun is brought to its end")
                .refuses(&["delivery_waiting"])
                .repeatable("it is sent again, and the other side knows it by its id"),
            get("/api/inbound/sources", MANAGE, inbound::sources),
            put("/api/inbound/sources/{name}", MANAGE, inbound::set_source).confirmed(),
            get("/api/inbound/stuck", MANAGE, inbound::stuck).live(),
            get("/api/inbound/received/{id}", MANAGE, inbound::received),
            post("/api/inbound/received/{id}/again", MANAGE, inbound::again)
                .always("what was begun is brought to its end")
                .refuses(&["not_stuck"])
                .repeatable("what came is done once"),
            post("/api/inbound/received/{id}/drop", MANAGE, inbound::let_go)
                .always("what was begun is brought to its end")
                .refuses(&["not_stuck"])
                .confirmed(),
        ])
}
