//! What a system hands to people from its own operations: an invitation to sign up (`roka::accounts::invite_to`), and one record
//! shared with somebody (`tx.share`), both with the commit and in the audit.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, Value, json};

use crate::shop::{open_store, shop};

const HANDLE: Permission = Permission::new("parcels.handle", "Handle a consignment");

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Consignment {
    id: Id<Consignment>,
    name: String,
}

impl Resource for Consignment {
    const NAME: &'static str = "consignment";
    const TABLE: &'static str = "through.consignment";
    const SHAREABLE: bool = true;
    fn visible() -> Rule<Self> {
        may(HANDLE)
    }
}

#[derive(Deserialize, Schema)]
struct Invited {
    email: String,
    on_behalf_of: Option<String>,
}

/// Invites the one who will handle it.
async fn invite(tx: Tx, Json(input): Json<Invited>) -> Result<()> {
    roka::accounts::invite_to(&tx, &input.email, input.on_behalf_of.as_deref()).await
}

/// Takes the invitation back before it is taken up.
async fn uninvite(tx: Tx, Json(input): Json<Invited>) -> Result<()> {
    roka::accounts::uninvite(&tx, &input.email).await
}

#[derive(Deserialize, Schema)]
struct To {
    account_id: Id<Account>,
}

/// Made, and handed to somebody to handle, in one transaction.
async fn hand(tx: Tx, Json(input): Json<To>) -> Result<Created<Consignment>> {
    let it = Consignment {
        id: tx.new_id(),
        name: "crates".to_owned(),
    };
    tx.insert(&it).await?;
    tx.share(input.account_id, it.id, &[HANDLE], None).await?;
    Ok(Created(it))
}

/// Closes it: all the system handed of it goes back.
async fn close(tx: Tx, Path(id): Path<Id<Consignment>>) -> Result<()> {
    tx.unshare_all(id).await
}

/// Takes back what the system handed to somebody.
async fn take_back(tx: Tx, Path(id): Path<Id<Consignment>>, Json(input): Json<To>) -> Result<()> {
    tx.unshare(input.account_id, id).await
}

#[derive(Deserialize, Schema)]
struct Shared {
    account_id: Id<Account>,
    permissions: Vec<String>,
}

/// Hands one to somebody with the permissions named: to see what is refused.
async fn hand_these(
    tx: Tx,
    Path(id): Path<Id<Consignment>>,
    Json(input): Json<Shared>,
) -> Result<()> {
    let these: Vec<Permission> = input
        .permissions
        .iter()
        .filter(|p| *p == HANDLE.name)
        .map(|_| HANDLE)
        .collect();
    tx.share(input.account_id, id, &these, None).await
}

/// Who may handle this one.
async fn who(db: Reader, Path(id): Path<Id<Consignment>>) -> Result<Json<Vec<Id<Account>>>> {
    Ok(Json(
        roka::permissions::who_may(&db, id, may(HANDLE)).await?,
    ))
}

/// Who may handle all there are, asked where there is none yet.
async fn who_all(db: Reader) -> Result<Json<Vec<Id<Account>>>> {
    Ok(Json(
        roka::permissions::who_holds(&db, HANDLE, Scope::Everything).await?,
    ))
}

/// Made, and who may handle it asked in the same transaction: the new one is there for the question.
async fn made_and_who(tx: Tx) -> Result<Json<Vec<Id<Account>>>> {
    let it = Consignment {
        id: tx.new_id(),
        name: "new".to_owned(),
    };
    tx.insert(&it).await?;
    Ok(Json(
        roka::permissions::who_may(&tx, it.id, may(HANDLE)).await?,
    ))
}

/// Given the role, and asked who may handle a new one, in one transaction; then the role taken back, and asked again.
async fn granted_and_who(tx: Tx, Json(input): Json<To>) -> Result<Json<Vec<Vec<Id<Account>>>>> {
    let it = Consignment {
        id: tx.new_id(),
        name: "granted".to_owned(),
    };
    tx.insert(&it).await?;
    tx.grant(input.account_id, &HANDLER, Scope::Everything)
        .await?;
    let with = roka::permissions::who_may(&tx, it.id, may(HANDLE)).await?;
    tx.take_role(input.account_id, &HANDLER, Scope::Everything)
        .await?;
    let without = roka::permissions::who_may(&tx, it.id, may(HANDLE)).await?;
    Ok(Json(vec![with, without]))
}

/// Takes one role back, or all he holds, as the code of a system does for one who leaves.
async fn no_administrator(tx: Tx, Json(input): Json<To>) -> Result<()> {
    let role = &roka::permissions::ADMINISTRATOR;
    tx.take_role(input.account_id, role, Scope::Everything)
        .await
}
async fn takes_all(tx: Tx, Json(input): Json<To>) -> Result<()> {
    tx.take_all(input.account_id).await.map(drop)
}

async fn forget(tx: Tx, Path(id): Path<Id<Consignment>>) -> Result<()> {
    let it = tx.lock(id, may(HANDLE)).await?;
    tx.delete(&it).await
}

async fn read(db: Reader, Path(id): Path<Id<Consignment>>) -> Result<Json<Consignment>> {
    Ok(Json(db.find(id).await?))
}

const HANDLER: Role = Role::new("handler", "Handles consignments", &[HANDLE]);

fn parcels() -> App {
    App::new("handed", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("parcels")
                .resource::<Consignment>()
                .shareable::<Consignment>()
                .permissions(&[HANDLE])
                .role(HANDLER)
                .routes([
                    post("/api/invite", SIGNED_IN, invite).refuses(roka::accounts::INVITING),
                    post("/api/uninvite", SIGNED_IN, uninvite),
                    post("/api/consignments", SIGNED_IN, hand),
                    post("/api/consignments/made-and-who", SIGNED_IN, made_and_who),
                    post(
                        "/api/consignments/granted-and-who",
                        SIGNED_IN,
                        granted_and_who,
                    ),
                    get("/api/who-handles", SIGNED_IN, who_all),
                    post("/api/no-administrator", SIGNED_IN, no_administrator)
                        .refuses(&["last_administrator"])
                        .refuses(&["last_administrator"]),
                    post("/api/takes-all", SIGNED_IN, takes_all).refuses(&["last_administrator"]),
                    get("/api/consignments/{id}", SIGNED_IN, read),
                    delete("/api/consignments/{id}", SIGNED_IN, forget),
                    get("/api/consignments/{id}/who", SIGNED_IN, who),
                    post("/api/consignments/{id}/take-back", SIGNED_IN, take_back),
                    post("/api/consignments/{id}/close", SIGNED_IN, close),
                    post("/api/consignments/{id}/hand", SIGNED_IN, hand_these)
                        .refuses(roka::permissions::SHARING)
                        .refuses(roka::permissions::SHARING),
                ]),
        )
}

fn ids(found: &Value) -> Vec<String> {
    let mut all: Vec<String> = found
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_owned())
        .collect();
    all.sort();
    all
}

#[tokio::test]
async fn who_may_is_judged_in_the_callers_own_transaction() {
    let app = TestApp::start(parcels(), &[]).await;
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    app.grant(&ann.account().await, "handler", None).await;
    let admin = app.admin().await.account().await;
    let mut want = vec![ann.account().await, admin];
    want.sort();
    assert_eq!(
        ids(&bob
            .post("/api/consignments/made-and-who", json!({}))
            .await
            .ok()),
        want
    );
}

#[tokio::test]
async fn a_role_given_and_taken_back_in_the_transaction_counts_there_at_once() {
    let app = TestApp::start(parcels(), &[]).await;
    let (bob, cid) = (app.person("bob").await, app.person("cid").await);
    let (admin, cid_id) = (app.admin().await.account().await, cid.account().await);
    let got = bob
        .post(
            "/api/consignments/granted-and-who",
            json!({"account_id": cid_id}),
        )
        .await
        .ok();
    let mut with = vec![admin.clone(), cid_id];
    with.sort();
    assert_eq!(ids(&got[0]), with);
    assert_eq!(ids(&got[1]), [admin]);
    // and what was taken back stays so once committed
    let held: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka_permissions.grant WHERE role = 'handler' AND ended_at IS NULL",
            &[],
        )
        .await;
    assert_eq!(held, [0]);
}

#[tokio::test]
async fn who_may_do_something_to_a_record_is_judged_by_the_rule_for_each() {
    let app = TestApp::start(parcels(), &[]).await;
    let (ann, bob, cid) = (
        app.person("ann").await,
        app.person("bob").await,
        app.person("cid").await,
    );
    app.grant(&ann.account().await, "handler", None).await;
    // Another system may as well: nobody is told anything through it.
    let (_, feed) = app.program("feed").await;
    app.grant(&feed.to_string(), "handler", None).await;
    let admin = app.admin().await.account().await;
    let made = bob
        .post(
            "/api/consignments",
            json!({"account_id": cid.account().await}),
        )
        .await
        .ok();
    let id = made["id"].as_str().unwrap();
    let mut want = vec![ann.account().await, admin, cid.account().await];
    want.sort();
    assert_eq!(
        ids(&bob.get(&format!("/api/consignments/{id}/who")).await.ok()),
        want
    );
}

#[tokio::test]
async fn who_holds_a_permission_over_everything_is_told_apart_from_who_holds_it_over_his_own() {
    let app = TestApp::start(parcels(), &[]).await;
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    app.grant(&ann.account().await, "handler", None).await;
    let admin = app.admin().await;
    let own = json!({"account_id": bob.account().await, "role": "handler", "scope": "own"});
    admin.post("/api/grants", own).await.ok();
    let (_, feed) = app.program("feed").await;
    app.grant(&feed.to_string(), "handler", None).await;
    let mut want = vec![ann.account().await, admin.account().await];
    want.sort();
    assert_eq!(ids(&bob.get("/api/who-handles").await.ok()), want);
    // An account that is shut is told nothing.
    let shut = format!("/api/accounts/{}/disable", ann.account().await);
    admin.post(&shut, json!({})).await.ok();
    let left = ids(&bob.get("/api/who-handles").await.ok());
    assert_eq!(left, [admin.account().await]);
}

#[tokio::test]
async fn what_the_system_shares_it_takes_back_and_a_person_s_share_stands_beside_it() {
    let app = TestApp::start(parcels(), &[]).await;
    let (ann, zoe) = (app.person("ann").await, app.person("zoe").await);
    let zoe_id = zoe.account().await;
    let made = ann
        .post("/api/consignments", json!({"account_id": zoe_id}))
        .await
        .ok();
    let id = made["id"].as_str().unwrap();
    let path = format!("/api/consignments/{id}");
    // a share somebody gave by hand stands beside the system's; neither overwrites the other
    app.owner_connection()
        .await
        .execute(
            "INSERT INTO roka.share (account_id, kind, record_id, permissions, given_at) VALUES ($1, 'consignment', $2, '{parcels.handle}', now())",
            &[&zoe_id.parse::<uuid::Uuid>().unwrap(), &id.parse::<uuid::Uuid>().unwrap()],
        )
        .await
        .unwrap();
    ann.post(
        &format!("{path}/hand"),
        json!({"account_id": zoe_id, "permissions": ["parcels.handle"]}),
    )
    .await
    .ok();
    let rows: Vec<i64> = app.sql("SELECT count(*) FROM roka.share", &[]).await;
    assert_eq!(rows, [2]);
    ann.post(&format!("{path}/take-back"), json!({"account_id": zoe_id}))
        .await
        .ok();
    let left: Vec<String> = app.sql("SELECT source FROM roka.share", &[]).await;
    assert_eq!(left, ["person"]);
    // handed again, and closed: all the system handed goes, what was shared by hand stays
    ann.post(
        &format!("{path}/hand"),
        json!({"account_id": zoe_id, "permissions": ["parcels.handle"]}),
    )
    .await
    .ok();
    ann.post(&format!("{path}/close"), json!({})).await.ok();
    let left: Vec<String> = app.sql("SELECT source FROM roka.share", &[]).await;
    assert_eq!(left, ["person"]);
    app.owner_connection()
        .await
        .execute("DELETE FROM roka.share", &[])
        .await
        .unwrap();
    zoe.get(&path).await.refused(404, "not_found");
    // nobody to share with, or nothing to share, is refused at once
    ann.post(
        &format!("{path}/hand"),
        json!({"account_id": uuid::Uuid::new_v4(), "permissions": ["parcels.handle"]}),
    )
    .await
    .refused(422, "account_unknown");
    ann.post(
        &format!("{path}/hand"),
        json!({"account_id": zoe_id, "permissions": []}),
    )
    .await
    .refused(422, "permissions_missing");
}

#[tokio::test]
async fn each_share_taken_back_has_a_line_of_its_own_and_one_never_given_has_none() {
    let app = TestApp::start(parcels(), &[]).await;
    let (ann, zoe, bob, cid) = (
        app.person("ann").await,
        app.person("zoe").await,
        app.person("bob").await,
        app.person("cid").await,
    );
    let (zoe_id, bob_id) = (zoe.account().await, bob.account().await);
    let made = ann
        .post("/api/consignments", json!({"account_id": zoe_id}))
        .await
        .ok();
    let path = format!("/api/consignments/{}", made["id"].as_str().unwrap());
    ann.post(
        &format!("{path}/hand"),
        json!({"account_id": bob_id, "permissions": ["parcels.handle"]}),
    )
    .await
    .ok();
    let taken_back = "SELECT record_id::text FROM roka.audit WHERE action = 'permissions.unshare' ORDER BY record_id";
    ann.post(
        &format!("{path}/take-back"),
        json!({"account_id": cid.account().await}),
    )
    .await
    .ok();
    assert_eq!(
        app.sql::<String>(taken_back, &[]).await,
        Vec::<String>::new()
    );
    ann.post(&format!("{path}/close"), json!({})).await.ok();
    let mut want = vec![zoe_id, bob_id];
    want.sort();
    assert_eq!(app.sql::<String>(taken_back, &[]).await, want);
}

/// Whom he is invited for the letter says, and what the system is called, in the words the system has for it.
#[tokio::test]
async fn an_invitation_says_for_whom_and_into_what() {
    const WORDS: &str = r#"{
        "roka.system": {"en": "Parcels & Porto"},
        "roka.letter.html": {"en": "<html><title>{subject}</title><body><h1>{system}</h1>{body}</body></html>"}
    }"#;
    let named = parcels().words(WORDS);
    let app = TestApp::start(named, &[("APP_REGISTRATION", "invited")]).await;
    let ann = app.person("ann").await;
    let yan = json!({"email": "yan@example.com", "on_behalf_of": "Lamps & Co"});
    ann.post("/api/invite", yan).await.ok();
    app.work().await;
    let mails = app.mails();
    let letter = mails.iter().find(|m| m.to == "yan@example.com").unwrap();
    assert_eq!(
        letter.subject,
        "Parcels & Porto: you are invited for Lamps & Co"
    );
    assert!(letter.text.contains("to act there for Lamps & Co"));
    // Every letter looks as the system has them look.
    let html = letter.html.as_deref().unwrap();
    let head = "<html><title>Parcels &amp; Porto: you are invited for Lamps &amp; Co</title><body><h1>Parcels &amp; Porto</h1><p>";
    assert!(html.starts_with(head), "{html}");
    assert!(html.contains("<a href=\"https://") && html.ends_with("</p></body></html>"));
}

#[tokio::test]
async fn a_text_that_is_not_written_right_is_said_at_the_start() {
    for (key, text, why) in [
        ("roka.letter.html", "<p>Hello</p>", "it has no {body}"),
        (
            "parcels.many",
            "{n, plural, one {# parcel}}",
            "the case other",
        ),
    ] {
        let words = json!({key: {"en": text}}).to_string();
        let begun = roka::Program::described(parcels().words(words.leak())).await;
        let no = begun.err().unwrap().to_string();
        assert!(no.contains(key) && no.contains(why), "{no}");
    }
}

#[tokio::test]
async fn an_invitation_taken_back_lets_nobody_in() {
    let app = TestApp::start(parcels(), &[("APP_REGISTRATION", "invited")]).await;
    let ann = app.person("ann").await;
    ann.post("/api/invite", json!({"email": "yan@example.com"}))
        .await
        .ok();
    app.work().await;
    let link = app.link_to("yan@example.com");
    ann.post("/api/uninvite", json!({"email": "Yan@Example.com"}))
        .await
        .ok();
    let yan = app.anyone();
    let done = yan
        .post(
            "/api/auth/register/complete",
            json!({"secret": link, "password": "a long one, really"}),
        )
        .await;
    assert!(done.status >= 400, "{}", done.status);
}

/// Invited to the wrong place, taken back, and invited to the right one: whoever does it is told that no letter goes yet.
#[tokio::test]
async fn an_invitation_that_cannot_go_yet_is_refused_and_one_that_went_just_now_is_enough() {
    let app = TestApp::start(parcels(), &[("APP_REGISTRATION", "invited")]).await;
    let ann = app.person("ann").await;
    let yan = json!({"email": "yan@example.com"});
    ann.post("/api/invite", yan.clone()).await.ok();
    ann.post("/api/invite", yan.clone()).await.ok();
    app.work().await;
    assert_eq!(app.mails().len(), 1);
    ann.post("/api/uninvite", yan.clone()).await.ok();
    let too_soon = ann.post("/api/invite", yan.clone()).await;
    too_soon.refused(429, "letter_just_sent");
    app.later(jiff::SignedDuration::from_mins(2));
    ann.post("/api/invite", yan).await.ok();
    app.work().await;
    let link = app.link_to("yan@example.com");
    let chosen = json!({"secret": link, "password": "a long one, really"});
    let yan = app.anyone();
    yan.post("/api/auth/register/complete", chosen).await.ok();
}

#[tokio::test]
async fn the_code_takes_back_only_the_invitations_it_sent_not_one_a_person_sent() {
    let app = TestApp::start(parcels(), &[("APP_REGISTRATION", "invited")]).await;
    let admin = app.admin().await;
    admin
        .post("/api/invitations", json!({"email": "yan@example.com"}))
        .await
        .ok();
    app.work().await;
    let link = app.link_to("yan@example.com");
    admin
        .post("/api/uninvite", json!({"email": "yan@example.com"}))
        .await
        .ok();
    app.anyone()
        .post(
            "/api/auth/register/complete",
            json!({"secret": link, "password": "a long one, really"}),
        )
        .await
        .ok();
}

#[tokio::test]
async fn the_code_neither_voids_nor_doubles_an_invitation_a_person_sent() {
    // a person's first, then the code's, then the code takes its own back: the person's still lets him in
    let app = TestApp::start(parcels(), &[("APP_REGISTRATION", "invited")]).await;
    let admin = app.admin().await;
    admin
        .post("/api/invitations", json!({"email": "yan@example.com"}))
        .await
        .ok();
    app.work().await;
    let link = app.link_to("yan@example.com");
    app.later(jiff::SignedDuration::from_mins(2));
    admin
        .post("/api/invite", json!({"email": "yan@example.com"}))
        .await
        .ok();
    admin
        .post("/api/uninvite", json!({"email": "yan@example.com"}))
        .await
        .ok();
    app.anyone()
        .post(
            "/api/auth/register/complete",
            json!({"secret": link, "password": "a long one, really"}),
        )
        .await
        .ok();
    // the code's first, then a person's: the person's stands, and the code taking back its own leaves it
    let app = TestApp::start(parcels(), &[("APP_REGISTRATION", "invited")]).await;
    let admin = app.admin().await;
    admin
        .post("/api/invite", json!({"email": "zia@example.com"}))
        .await
        .ok();
    app.work().await;
    app.later(jiff::SignedDuration::from_mins(2));
    admin
        .post("/api/invitations", json!({"email": "zia@example.com"}))
        .await
        .ok();
    app.work().await;
    let link = app.link_to("zia@example.com");
    admin
        .post("/api/uninvite", json!({"email": "zia@example.com"}))
        .await
        .ok();
    app.anyone()
        .post(
            "/api/auth/register/complete",
            json!({"secret": link, "password": "a long one, really"}),
        )
        .await
        .ok();
}

#[tokio::test]
async fn an_invitation_from_code_brings_somebody_in_and_a_record_shared_from_code_is_his() {
    let app = TestApp::start(parcels(), &[("APP_REGISTRATION", "invited")]).await;
    let ann = app.person("ann").await;
    ann.post("/api/invite", json!({"email": "zoe@example.com"}))
        .await
        .ok();
    app.work().await;
    let link = app.link_to("zoe@example.com");
    let zoe = app.anyone();
    zoe.post(
        "/api/auth/register/complete",
        json!({"secret": link, "password": "a long one, really"}),
    )
    .await
    .ok();
    let zoe = zoe.signed_in("zoe@example.com", "a long one, really").await;
    ann.post("/api/invite", json!({"email": "zoe@example.com"}))
        .await
        .refused(422, "address_taken");
    for wrong in [
        "",
        "zoe",
        "zoe@example",
        "zoe smith@example.com",
        "<zoe@example.com>",
    ] {
        ann.post("/api/invite", json!({"email": wrong}))
            .await
            .refused(422, "email_invalid");
    }
    let made = ann
        .post(
            "/api/consignments",
            json!({"account_id": zoe.account().await}),
        )
        .await
        .ok();
    let path = format!("/api/consignments/{}", made["id"].as_str().unwrap());
    zoe.get(&path).await.ok();
    ann.get(&path).await.refused(404, "not_found");
    let audited: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka.audit WHERE action = 'permissions.share'",
            &[],
        )
        .await;
    assert_eq!(audited, [1]);
}

/// Code takes roles back as a person does: the last administrator keeps his, by whichever way it would go.
#[tokio::test]
async fn code_does_not_take_its_role_from_the_last_administrator() {
    let app = TestApp::start(parcels(), &[("APP_REGISTRATION", "open")]).await;
    let admin = app.admin().await;
    let me = json!({"account_id": admin.account().await});
    for way in ["/api/no-administrator", "/api/takes-all"] {
        admin
            .post(way, me.clone())
            .await
            .refused(422, "last_administrator");
    }
    admin.get("/api/accounts").await.ok();
    // Where there is another, it goes.
    let ann = app.sign_up("ann@example.com").await;
    let ann_id = ann.account().await;
    app.grant(&ann_id, "administrator", None).await;
    ann.post("/api/takes-all", json!({"account_id": ann_id}))
        .await
        .ok();
    ann.get("/api/accounts").await.refused(403, "not_allowed");
}

/// Nobody is left with a share of what is gone, nor with one whose time is over.
#[tokio::test]
async fn shares_go_with_what_is_shared_and_when_they_are_over() {
    let app = TestApp::start(parcels(), &[]).await;
    let (ann, zoe) = (app.person("ann").await, app.person("zoe").await);
    let to = json!({"account_id": zoe.account().await});
    let mut made = Vec::new();
    for _ in 0..3 {
        let one = ann.post("/api/consignments", to.clone()).await.ok();
        made.push(one["id"].as_str().unwrap().to_owned());
    }
    app.sql::<i32>(
        "UPDATE roka.share SET until = $2::timestamptz + interval '1 hour' WHERE record_id = $1::text::uuid RETURNING 1",
        &[&made[1], &app.now()],
    )
    .await;
    zoe.delete(&format!("/api/consignments/{}", made[0]))
        .await
        .ok();
    let left = || async {
        let sql = "SELECT record_id::text FROM roka.share ORDER BY record_id";
        app.sql::<String>(sql, &[]).await
    };
    assert_eq!(left().await, made[1..]);
    app.rounds().await;
    assert_eq!(left().await, made[1..]);
    app.later(roka_testing::SignedDuration::from_hours(1));
    app.rounds().await;
    assert_eq!(left().await, made[2..]);
}

/// Who can do everything for good is always somebody: not by taking it back only, by giving it anew till a day too. And it is held
/// over everything, never over one place.
#[tokio::test]
async fn somebody_can_always_do_everything_for_good() {
    let app = shop().await;
    let admin = app.admin().await.clone();
    let me = admin.account().await;
    let other = app.person("other").await;
    let his = other.account().await;
    app.grant(&his, "administrator", None).await;
    let soon = (app.now() + SignedDuration::from_hours(1)).to_string();
    let give = |to: &str| json!({"account_id": to, "role": "administrator", "scope": "everything", "until": soon});
    admin.post("/api/grants", give(&his)).await.ok();
    let no = other.post("/api/grants", give(&me)).await;
    no.refused(422, "last_administrator");
    // For good again, he can do so to the other; but not both to each other.
    app.grant(&his, "administrator", None).await;
    other.post("/api/grants", give(&me)).await.ok();
    let no = admin.post("/api/grants", give(&his)).await;
    assert!([403, 422].contains(&no.status), "{} {}", no.status, no.body);
    // One that ends anyway is taken back without asking who is left.
    let mine = other.get(&format!("/api/grants?account={me}")).await.ok()["data"][0]["id"].clone();
    other
        .delete(&format!("/api/grants/{}", mine.as_str().unwrap()))
        .await
        .ok();
    let store = uuid::Uuid::new_v4();
    let there = json!({"account_id": me, "role": "administrator", "scope": "place", "place_kind": "store", "place_id": store});
    other
        .post("/api/grants", there)
        .await
        .refused(422, "role_not_for_place");
}

/// What he holds by a role that is out of use is nothing to give away by.
#[tokio::test]
async fn a_role_out_of_use_does_not_make_what_he_gives_last_longer() {
    let app = shop().await;
    let (_, store, _) = open_store(&app, "m@example.com", 1).await;
    let bob = app.sign_up("bob@example.com").await;
    let ann = app.sign_up("ann@example.com").await;
    let admin = app.admin().await;
    let roles = admin.get("/api/roles").await.ok();
    let all = roles.as_array().unwrap().iter();
    let mut same = all.filter(|r| r["name"] == "store_manager");
    let same = same.next().unwrap()["permissions"].clone();
    admin
        .post(
            "/api/roles",
            json!({"name": "old", "title": "Old", "permissions": same}),
        )
        .await
        .ok();
    let his = bob.account().await;
    app.grant(&his, "old", Some(("store", &store))).await;
    let give = |to: &str, until: Option<&str>| json!({"account_id": to, "role": "store_manager", "scope": "place", "place_kind": "store", "place_id": store, "until": until});
    let soon = (app.now() + SignedDuration::from_hours(1)).to_string();
    admin
        .post("/api/grants", give(&his, Some(&soon)))
        .await
        .ok();
    let out = json!({"title": "Old", "permissions": same, "disabled": true});
    admin.put("/api/roles/old", out).await.ok();
    let anns = ann.account().await;
    let no = bob.post("/api/grants", give(&anns, None)).await;
    assert_eq!(
        (no.status, &no.body["reason"]),
        (403, &json!("longer_than_his"))
    );
    bob.post("/api/grants", give(&anns, Some(&soon))).await.ok();
}

/// A page has a word of its own for a role of the program, until somebody here calls it otherwise.
#[tokio::test]
async fn a_role_that_is_called_otherwise_here_says_so() {
    let app = shop().await;
    let admin = app.admin().await;
    let seen = async |name: &str| {
        let roles = admin.get("/api/roles").await.ok();
        let mut all = roles.as_array().unwrap().iter();
        all.find(|r| r["name"] == name).unwrap().clone()
    };
    let is = seen("store_manager").await;
    assert_eq!(is["renamed"], json!(false));
    let one = |title: &Value| json!({"title": title, "permissions": is["permissions"], "disabled": false});
    let put = |title: Value| admin.put("/api/roles/store_manager", one(&title));
    put(json!("Shopkeeper")).await.ok();
    assert_eq!(seen("store_manager").await["renamed"], json!(true));
    put(is["title"].clone()).await.ok();
    assert_eq!(seen("store_manager").await["renamed"], json!(false));
    let new = json!({"name": "helper", "title": "Helper", "permissions": is["permissions"]});
    let made = admin.post("/api/roles", new).await.ok();
    assert_eq!(made["renamed"], json!(true));
}
