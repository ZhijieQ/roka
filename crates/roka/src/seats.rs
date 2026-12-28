//! Sitting in the seat of somebody who is made up, in a system for trying: what takes several people is gone through by one from beginning
//! to end. His session is of the other until he leaves the seat, with his own number beside it wherever something is written down. What
//! stays when the system is reset he does not change by it.

use roka_accounts::{Kind, State};
use roka_core::{
    Account, Id, Permission, Reader, Record, Refusal, Result, Schema, Tx, check, refuse, rights_of,
};
use roka_permissions::Permissions;
use roka_web::{Json, Module, Path, SIGNED_IN, get, post};
use serde::Serialize;

/// To try what is new, and to sit in the seats of those who are made up.
pub const TRY_OUT: Permission = Permission::new(
    "system.try_out",
    "Try what is new, and sit in the seats of people who are made up",
);

/// Only a system for trying has it.
pub(crate) fn module() -> Module {
    Module::new("seats").permissions(&[TRY_OUT]).routes([
        get("/api/seats", TRY_OUT, seats).as_himself(),
        post("/api/seats/{id}", TRY_OUT, sit)
            .always("where he sits alters nothing")
            .as_himself()
            .named("sit")
            .refuses(&["account_shut", "not_a_seat", "not_a_session"])
            .repeatable("whoever sits there already goes on sitting there"),
        get("/api/seats/now", SIGNED_IN, now).as_himself().live(),
        post("/api/seats/leave", SIGNED_IN, leave)
            .always("where he sits alters nothing")
            .as_himself()
            .named("leave_seat")
            .repeatable("whoever is himself already stays it"),
    ])
}

/// Somebody who is made up, and whose seat can be taken.
#[derive(Serialize, Schema)]
struct Seat {
    account_id: Id<Account>,
    username: String,
    /// As he is called, where a module knows it ([`Module::seats_by`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<String>,
    /// What his roles are called.
    roles: Vec<String>,
}

/// What those are called who are made up.
pub(crate) struct Called(pub Option<&'static str>);

#[derive(Record)]
struct Person {
    account_id: Id<Account>,
    name: String,
    place: Option<String>,
}

#[derive(Record)]
struct Row {
    account_id: Id<Account>,
    username: String,
    roles: Vec<String>,
}

async fn seats(db: Reader) -> Result<Json<Vec<Seat>>> {
    db.require_everywhere(TRY_OUT)?;
    let sql = "SELECT a.id AS account_id, l.value AS username,
        ARRAY(SELECT DISTINCT r.title FROM roka_permissions.held($1) h JOIN roka_permissions.role r ON r.name = h.role WHERE h.account_id = a.id ORDER BY 1) AS roles
        FROM roka_accounts.account a JOIN roka_accounts.login l ON l.account_id = a.id AND l.kind = 'username' WHERE a.made_up AND a.state = 'active' ORDER BY l.value";
    let rows: Vec<Row> = db.all(sql, &[&db.now()]).await?;
    let mut people = std::collections::HashMap::new();
    if let Some(sql) = db.shared::<Called>()?.0 {
        let whose: Vec<_> = rows.iter().map(|row| row.account_id).collect();
        let called: Vec<Person> = db
            .unchecked("what those are called who are made up, for whoever may sit in their seats")
            .all(sql, &[&whose])
            .await?;
        people.extend(called.into_iter().map(|one| (one.account_id, one)));
    }
    let seats = rows.into_iter().map(|row| {
        let (name, place) = people
            .remove(&row.account_id)
            .map_or((None, None), |one| (Some(one.name), one.place));
        Seat {
            account_id: row.account_id,
            username: row.username,
            name,
            place,
            roles: row.roles,
        }
    });
    Ok(Json(seats.collect()))
}

/// In whose seat he sits now.
#[derive(Serialize, Schema)]
struct Seated {
    account_id: Id<Account>,
}

async fn sit(tx: Tx, Path(whose): Path<Id<Account>>) -> Result<Json<Seated>> {
    tx.require_everywhere(TRY_OUT)?;
    let there: Option<Whose> = tx
        .maybe(
            "SELECT kind, state, made_up FROM roka_accounts.account WHERE id = $1 FOR SHARE",
            &[&whose],
        )
        .await?;
    let there = there.ok_or_else(Refusal::not_found)?;
    check(there.made_up && there.kind == Kind::Person, "not_a_seat")?;
    check(there.state == State::Active, "account_shut")?;
    seated(&tx, Some(whose)).await?;
    tx.about("account", whose);
    Ok(Json(Seated { account_id: whose }))
}

#[derive(Record)]
struct Whose {
    kind: Kind,
    state: State,
    made_up: bool,
}

/// Who he is himself, in whichever seat he sits.
#[derive(Serialize, Schema)]
struct Himself {
    account_id: Id<Account>,
    /// What he signs in with.
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    /// What he may do, somewhere or everywhere.
    permissions: Vec<String>,
}

#[derive(Serialize, Schema)]
struct SeatNow {
    /// In whose seat he sits; none while he is himself.
    #[serde(skip_serializing_if = "Option::is_none")]
    seat: Option<Id<Account>>,
    himself: Himself,
    /// When what is made up was last put in: whoever has a page open from before has it of something that is gone.
    #[serde(skip_serializing_if = "Option::is_none")]
    data_since: Option<jiff::Timestamp>,
}

async fn now(db: Reader) -> Result<Json<SeatNow>> {
    let account_id = db.account()?;
    let sql = "SELECT (SELECT value FROM roka_accounts.login WHERE account_id = $1 AND kind = 'username')";
    let username = db.scalar(sql, &[&account_id]).await?;
    let all: std::sync::Arc<Permissions> = db.shared()?;
    db.watch(crate::which::PUT_IN);
    let data_since = crate::which::data_since(&db).await?;
    let caller = db.caller();
    let permissions = caller.held.permissions(all.names());
    Ok(Json(SeatNow {
        seat: caller.seat,
        himself: Himself {
            account_id,
            username,
            permissions: permissions.into_iter().map(str::to_owned).collect(),
        },
        data_since,
    }))
}

async fn leave(tx: Tx) -> Result<()> {
    if let Some(whose) = tx.caller().seat {
        tx.about("account", whose);
    }
    seated(&tx, None).await
}

/// Only in this session, which is his own by a browser or a device: a key and an assistant sit nowhere.
async fn seated(tx: &Tx, whose: Option<Id<Account>>) -> Result<()> {
    let me = tx.account()?;
    let session = tx.caller().session.clone();
    let sql = "UPDATE roka_accounts.session SET seat = $2 WHERE digest = $1 AND account_id = $3 AND looks_as IS NULL";
    if tx.execute(sql, &[&session, &whose, &me]).await? == 0 && whose.is_some() {
        return Err(refuse("not_a_session"));
    }
    // Whatever else is open in this browser is another's now.
    tx.changed(rights_of(me));
    Ok(())
}
