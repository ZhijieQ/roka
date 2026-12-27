//! Guests: accounts that are let in only where a route says so, whatever else there is and whatever comes to be.

use super::shop::code_of;
use roka::{App, prelude::*};
use roka_testing::{Answer, Body, Client, Method, PASSWORD, TestApp, Value, json};

/// Who asks, as the handler finds him.
async fn who(db: Reader) -> Result<Json<Option<Id<Account>>>> {
    Ok(Json(db.caller().account))
}

fn app() -> App {
    App::new("guests", "0.1.0").module(Module::new("doors").routes([
        get("/api/signed", SIGNED_IN, who),
        get("/api/public", PUBLIC, who),
        get("/api/opened", SIGNED_IN, who).for_guests(),
        get("/api/both", PUBLIC, who).for_guests(),
    ]))
}

async fn guest(app: &TestApp, username: &str) -> (Client, String) {
    let new = json!({"kind": "guest", "username": username, "password": PASSWORD});
    let made = app.admin().await.post("/api/accounts", new).await.ok();
    let id = made["account"]["id"].as_str().unwrap().to_owned();
    assert_eq!(made["link"], json!(null), "nobody is sent a link: {made}");
    (app.anyone().signed_in(username, PASSWORD).await, id)
}

/// A route that says nothing refuses him where one signs in, and takes him for nobody where anybody may ask: whoever writes a route
/// need not think of guests.
#[tokio::test]
async fn a_guest_is_let_in_only_where_it_says_so() {
    let app = TestApp::start(app(), &[]).await;
    let (him, id) = guest(&app, "lin").await;
    let no = him.get("/api/signed").await;
    no.refused(403, "not_allowed");
    assert_eq!(no.body["reason"], "guests_not_here");
    assert_eq!(him.get("/api/public").await.ok(), json!(null));
    assert_eq!(him.get("/api/opened").await.ok(), json!(id));
    assert_eq!(him.get("/api/both").await.ok(), json!(id));
    assert_eq!(him.get("/api/me").await.ok()["kind"], "guest");
}

/// He is given nothing, by whatever way there is to give: he would hold it nowhere, and count as one who does.
#[tokio::test]
async fn a_guest_is_given_nothing() {
    let app = TestApp::start(app(), &[]).await;
    let (_, id) = guest(&app, "lin").await;
    let admin = app.admin().await;
    let role = json!({"account_id": id, "role": "administrator", "scope": "everything"});
    let no = admin.post("/api/grants", role).await;
    no.refused(422, "account_unknown");
    let key = json!({"name": "script", "until": app.now() + jiff::SignedDuration::from_hours(1)});
    let no = admin.post(&format!("/api/accounts/{id}/keys"), key).await;
    no.refused(422, "not_a_program");
    let look = json!({"why": "to see"});
    let no = admin.post(&format!("/api/accounts/{id}/look"), look).await;
    no.refused(422, "not_a_person");
    let link = admin
        .post(&format!("/api/accounts/{id}/link"), json!({}))
        .await;
    link.refused(422, "account_shut");
}

/// Whoever adds him says his password, as good as anybody's has to be; nobody else is given one.
#[tokio::test]
async fn a_guest_has_a_username_and_the_password_he_is_given() {
    let app = TestApp::start(app(), &[]).await;
    let admin = app.admin().await;
    for (new, code) in [
        (
            json!({"kind": "guest", "username": "lin"}),
            "password_of_guest",
        ),
        (
            json!({"kind": "guest", "password": PASSWORD}),
            "login_missing",
        ),
        (
            json!({"kind": "guest", "username": "lin", "email": "lin@example.com", "password": PASSWORD}),
            "guest_by_username",
        ),
        (
            json!({"kind": "guest", "username": "lin", "password": "admin"}),
            "password_too_short",
        ),
        (
            json!({"kind": "person", "username": "lin", "password": PASSWORD}),
            "password_of_guest",
        ),
    ] {
        admin.post("/api/accounts", new).await.refused(422, code);
    }
}

/// A person who is in, and has just shown that it is he.
async fn person(app: &TestApp, login: &str) -> (Client, String) {
    let him = app.person(login).await;
    let id = him.account().await;
    (him, id)
}

fn as_lin() -> Value {
    json!({"login": "lin", "password": PASSWORD})
}

async fn switch(who: &Client, to: &str) -> Answer {
    who.post("/api/me/pair/switch", json!({"to": to})).await
}

/// Both sides are shown: he is in as the person, and knows what the guest signs in by. A guest is of one person, and a person of one
/// guest.
#[tokio::test]
async fn a_pair_is_tied_by_who_shows_that_he_is_both() {
    let app = TestApp::start(app(), &[]).await;
    let (lin, guest_id) = guest(&app, "lin").await;
    guest(&app, "other").await;
    let (ann, ann_id) = person(&app, "ann").await;
    let (bob, _) = person(&app, "bob").await;
    let tie = "/api/me/pair";
    // The guest comes by it from nowhere: neither to tie, nor to be somebody.
    lin.post(tie, json!({"login": "ann", "password": PASSWORD}))
        .await
        .refused(403, "not_allowed");
    switch(&lin, "person").await.refused(422, "not_paired");
    // Whose login it is but no guest's is not told, whatever password was typed.
    for (login, password) in [
        ("lin", "not his password"),
        ("bob", PASSWORD),
        ("nobody", PASSWORD),
    ] {
        let no = ann.post(tie, json!({"login": login, "password": password}));
        no.await.refused(422, "login_failed");
    }
    // Not long after he came in, he shows once more that it is he.
    app.away(jiff::SignedDuration::from_mins(11));
    ann.post(tie, as_lin())
        .await
        .refused(401, "confirmation_required");
    let confirm = json!({"password": PASSWORD});
    ann.post("/api/auth/confirm", confirm.clone()).await.ok();
    ann.post(tie, as_lin()).await.ok();
    let pair = ann.get(tie).await.ok();
    assert_eq!(
        pair["guest"],
        json!({"account_id": guest_id, "login": "lin", "active": true})
    );
    assert_eq!(
        (&pair["person"]["account_id"], &pair["signed_in_as"]),
        (&json!(ann_id), &json!("person"))
    );
    let lin = app.anyone().signed_in("lin", PASSWORD).await;
    assert_eq!(lin.get(tie).await.ok()["signed_in_as"], "guest");

    bob.post("/api/auth/confirm", confirm).await.ok();
    bob.post(tie, as_lin()).await.refused(409, "paired_already");
    let other = json!({"login": "other", "password": PASSWORD});
    ann.post(tie, other).await.refused(409, "paired_already");
}

/// Who signed in as the person goes to and fro; who signed in as the guest does not, second factor or not: he would be the person by what
/// opens the guest.
#[tokio::test]
async fn the_session_of_the_person_goes_to_and_fro_and_that_of_the_guest_does_not() {
    let app = TestApp::start(app(), &[]).await;
    let (_, guest_id) = guest(&app, "lin").await;
    let (ann, ann_id) = person(&app, "ann").await;
    ann.post("/api/me/pair", as_lin()).await.ok();
    let lin = app.anyone().signed_in("lin", PASSWORD).await;
    switch(&lin, "person").await.refused(422, "sign_in_as_him");
    assert_eq!(lin.account().await, guest_id);

    switch(&ann, "guest").await.ok();
    assert_eq!(ann.get("/api/opened").await.ok(), json!(guest_id));
    let no = ann.get("/api/signed").await;
    assert_eq!(
        no.body["reason"], "guests_not_here",
        "he is the guest in all"
    );
    // What the guest signs in by is not changed by who did not show that he knows it; nor is it shown here that he is the person.
    for no in [
        ann.put(
            "/api/me/password",
            json!({"password": "another long password"}),
        )
        .await,
        ann.post("/api/auth/confirm", json!({"password": PASSWORD}))
            .await,
        ann.delete("/api/me/sessions").await,
    ] {
        no.refused(403, "not_allowed");
        assert_eq!(no.body["reason"], "switched");
    }
    switch(&ann, "person").await.ok();
    assert_eq!(ann.get("/api/signed").await.ok(), json!(ann_id));

    // Who did it, and to which of the two.
    let done = "SELECT count(*) FROM roka.audit WHERE action = 'accounts.switch' AND outcome = 'done' AND account_id = $1 AND record_id = $2";
    let ids: [uuid::Uuid; 2] = [ann_id.parse().unwrap(), guest_id.parse().unwrap()];
    assert_eq!(app.sql::<i64>(done, &[&ids[0], &ids[1]]).await, [1]);
    assert_eq!(app.sql::<i64>(done, &[&ids[1], &ids[0]]).await, [1]);
}

/// Whoever is shut out, has another password, or is two again: the one is out of it at once, and the other goes on.
#[tokio::test]
async fn what_ends_one_of_a_pair_leaves_the_other() {
    let app = TestApp::start(app(), &[]).await;
    let (_, guest_id) = guest(&app, "lin").await;
    let (ann, ann_id) = person(&app, "ann").await;
    ann.post("/api/me/pair", as_lin()).await.ok();
    let admin = app.admin().await;
    let of = |id: &str, what: &str| format!("/api/accounts/{id}/{what}");
    let nothing = || json!({});

    // The guest is shut: his own session is over, and who went on as him is himself again, and stays it once the guest is let in.
    let lin = app.anyone().signed_in("lin", PASSWORD).await;
    switch(&ann, "guest").await.ok();
    admin.post(&of(&guest_id, "disable"), nothing()).await.ok();
    lin.get("/api/me").await.refused(401, "not_signed_in");
    assert_eq!(ann.account().await, ann_id);
    switch(&ann, "guest").await.refused(422, "pair_shut");
    admin.post(&of(&guest_id, "enable"), nothing()).await.ok();
    assert_eq!(ann.account().await, ann_id);

    // Another password of the guest ends his own sessions and no other.
    let lin = app.anyone().signed_in("lin", PASSWORD).await;
    let new = json!({"password": "handed over anew"});
    admin
        .put(&of(&ann_id, "password"), new.clone())
        .await
        .refused(422, "not_a_guest");
    admin.put(&of(&guest_id, "password"), new).await.ok();
    lin.get("/api/me").await.refused(401, "not_signed_in");
    app.anyone().signed_in("lin", "handed over anew").await;
    switch(&ann, "guest").await.ok();

    // Two again, by who manages accounts: he is himself at once.
    let seen = admin.get(&format!("/api/accounts/{ann_id}")).await.ok();
    assert_eq!(
        (&seen["paired_with"], &seen["paired_login"]),
        (&json!(guest_id), &json!("lin"))
    );
    admin.delete(&of(&guest_id, "pair")).await.ok();
    admin
        .delete(&of(&guest_id, "pair"))
        .await
        .refused(422, "not_paired");
    assert_eq!(ann.account().await, ann_id);
    switch(&ann, "guest").await.refused(422, "not_paired");
    // And a pair anew is no way back into what he did not ask for.
    let again = json!({"login": "lin", "password": "handed over anew"});
    ann.post("/api/me/pair", again).await.ok();
    assert_eq!(ann.account().await, ann_id);

    // The person is shut: all of his is over, as the guest too; the guest himself goes on, and does not become him.
    switch(&ann, "guest").await.ok();
    let lin = app.anyone().signed_in("lin", "handed over anew").await;
    admin.post(&of(&ann_id, "disable"), nothing()).await.ok();
    ann.get("/api/opened").await.refused(401, "not_signed_in");
    assert_eq!(lin.account().await, guest_id);
    switch(&lin, "person").await.refused(422, "pair_shut");
}

/// Another password of the person, set elsewhere, ends the session in which he went on as the guest: it was opened by the one before.
#[tokio::test]
async fn another_password_of_the_person_ends_what_he_does_as_the_guest() {
    let app = TestApp::start(app(), &[]).await;
    guest(&app, "lin").await;
    let (ann, _) = person(&app, "ann").await;
    ann.post("/api/me/pair", as_lin()).await.ok();
    switch(&ann, "guest").await.ok();
    let elsewhere = app.anyone().signed_in("ann", PASSWORD).await;
    let new = json!({"password": "another long password"});
    elsewhere.put("/api/me/password", new).await.ok();
    ann.get("/api/me").await.refused(401, "not_signed_in");
}

/// He sets up a second factor, and gives its secret.
async fn second_factor(app: &TestApp, who: &Client) -> String {
    let begun = who.post("/api/me/factor", json!({})).await.ok();
    let secret = begun["secret"].as_str().unwrap().to_owned();
    let code = json!({"code": code_of(app, &secret)});
    who.post("/api/me/factor/verify", code).await.ok();
    secret
}

/// Neither account is reached by less than it asks for itself: the guest's second factor is asked for where the two are tied, and the
/// person's where the guest wants to be the person, for that is an ordinary sign-in.
#[tokio::test]
async fn a_second_factor_is_not_gone_round_by_the_other_account() {
    let app = TestApp::start(app(), &[]).await;
    let (lin, _) = guest(&app, "lin").await;
    let (ann, _) = person(&app, "ann").await;
    let of_lin = second_factor(&app, &lin).await;
    second_factor(&app, &ann).await;
    app.later(jiff::SignedDuration::from_secs(30));

    ann.post("/api/me/pair", as_lin())
        .await
        .refused(422, "code_required");
    let mut with = as_lin();
    with["code"] = json!("000000");
    ann.post("/api/me/pair", with.clone())
        .await
        .refused(422, "code_wrong");
    switch(&ann, "guest").await.refused(422, "not_paired");
    with["code"] = json!(code_of(&app, &of_lin));
    ann.post("/api/me/pair", with).await.ok();

    switch(&lin, "person").await.refused(422, "sign_in_as_him");
    let as_ann = json!({"login": "ann", "password": PASSWORD});
    lin.post("/api/auth/login", as_ann)
        .await
        .refused(401, "code_required");
    switch(&ann, "guest").await.ok();
    switch(&ann, "person").await.ok();
}

/// Where everybody has to set up a second factor, a guest goes on without: it stands before what is real.
#[tokio::test]
async fn a_guest_needs_no_second_factor_where_all_others_do() {
    let app = TestApp::start(app(), &[("APP_SECOND_FACTOR", "required")]).await;
    let admin = app.admin().await;
    second_factor(&app, admin).await;
    let new = json!({"kind": "guest", "username": "lin", "password": PASSWORD});
    let made = admin.post("/api/accounts", new).await.ok();
    let lin = app.anyone().signed_in("lin", PASSWORD).await;
    assert_eq!(lin.get("/api/opened").await.ok(), made["account"]["id"]);
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Parcel {
    id: Id<Parcel>,
    name: String,
}

impl Resource for Parcel {
    const NAME: &'static str = "parcel";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Remark {
    id: Id<Remark>,
    name: String,
}

impl Resource for Remark {
    const NAME: &'static str = "remark";
    const TABLE: &'static str = "through.consignment";
    const FOR_GUESTS: bool = true;
    fn visible() -> Rule<Self> {
        Remark::name.is("said")
    }
}

async fn give(
    tx: Tx,
    Path(to): Path<String>,
    Json(file): Json<Id<roka::files::File>>,
) -> Result<()> {
    let id = tx.new_id::<Parcel>();
    let (parcel, remark) = (
        Parcel {
            id,
            name: to.clone(),
        },
        Remark {
            id: Id::new(id.uuid()),
            name: to.clone(),
        },
    );
    if to == "parcel" {
        tx.insert(&parcel).await?;
        return tx.attach(&parcel, &[file]).await;
    }
    tx.insert(&remark).await?;
    tx.attach(&remark, &[file]).await
}

/// He opens what he sent himself, and what belongs to a kind that is for guests where he sees that one; what lies beside any other record he
/// is not told of, though anybody who works there opens it.
#[tokio::test]
async fn a_guest_opens_the_files_that_are_for_guests() {
    let files = App::new("files", "0.1.0").migrations(migrations!("through"));
    let files = files.module(
        Module::new("parcels")
            .resource::<Parcel>()
            .resource::<Remark>()
            .routes([post("/api/give/{to}", SIGNED_IN, give).for_guests()]),
    );
    let app = TestApp::start(files, &[]).await;
    let (lin, _) = guest(&app, "lin").await;
    let ann = app.person("ann").await;
    let sent = async |who: &Client| {
        let sent = who.upload("a.pdf", b"%PDF-1.4 hello".to_vec()).await;
        sent.ok()["id"].as_str().unwrap().to_owned()
    };
    let at = |id: &str| format!("/api/files/{id}");
    let opens = async |who: &Client, id: &str| {
        who.raw(Method::GET, &at(id), Body::empty(), "")
            .await
            .0
            .status
    };

    let his = sent(&lin).await;
    assert_eq!(opens(&lin, &his).await, 200);
    let hers = sent(&ann).await;
    assert_eq!(opens(&lin, &hers).await, 404);
    for (to, status) in [("parcel", 404), ("said", 200), ("unsaid", 404)] {
        let id = sent(&ann).await;
        ann.post(&format!("/api/give/{to}"), json!(id)).await.ok();
        assert_eq!(opens(&lin, &id).await, status, "{to}");
    }
}
