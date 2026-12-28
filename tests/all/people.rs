//! Accounts and those who look after them: a second factor that cannot be stepped round, what is not done in the name of who is
//! shut out, and what goes with an account.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::future::join_all;
use jiff::Timestamp;
use roka::{
    permissions::Permit as _,
    prelude::{Departure, Leaves, Module, Tx, Verified},
};
use roka_testing::{Client, Device, PASSWORD, SignedDuration, TestApp, Value, json};

use crate::shop::{
    by_passkey, code_of, let_in, open_store, order, passkey, payer, sent_in, shop, signed,
};

const REQUIRED: [(&str, &str); 2] = [
    ("APP_REGISTRATION", "open"),
    ("APP_SECOND_FACTOR", "required"),
];

/// Shows a passkey anew in the session he is in, as the page does.
async fn shows(client: &Client, device: &Device) {
    let asked = client
        .post("/api/auth/confirm/passkey/begin", json!({}))
        .await
        .ok();
    client
        .post(
            "/api/auth/confirm/passkey",
            json!({"ceremony": asked["ceremony"], "credential": device.get(&asked["options"], None)}),
        )
        .await
        .ok();
}

/// A password alone does not add a factor of one's own to an account that has one: the one there is, is shown.
#[tokio::test]
async fn who_has_a_passkey_and_came_by_his_password_shows_it_and_sets_up_no_other() {
    let app = TestApp::start(shop::app(), &REQUIRED).await;
    let bob = app.sign_up("bob@example.com").await;
    let laptop = Device::new("https://example.test");
    passkey(&bob, &laptop, "laptop").await;
    // A passkey is a second factor, and not the code of a telephone.
    let me = bob.get("/api/me").await.ok();
    assert_eq!(
        (&me["has_second_factor"], &me["has_code"]),
        (&json!(true), &json!(false))
    );
    let thief = app.anyone().signed_in("bob@example.com", PASSWORD).await;
    thief
        .get("/api/orders")
        .await
        .refused(403, "second_factor_missing");
    thief
        .post("/api/me/factor", json!({}))
        .await
        .refused(403, "second_factor_missing");
    thief
        .post("/api/me/passkeys/begin", json!({"name": "mine"}))
        .await
        .refused(403, "second_factor_missing");
    // Bob himself comes by his password too, and shows the one he has.
    let elsewhere = app.anyone().signed_in("bob@example.com", PASSWORD).await;
    shows(&elsewhere, &laptop).await;
    elsewhere.get("/api/orders").await.ok();
    let phone = Device::new("https://example.test");
    passkey(&elsewhere, &phone, "phone").await;
}

/// Begun while there was none, finished once there is one: the second of two is not the first.
#[tokio::test]
async fn a_factor_begun_before_another_was_there_is_not_finished_after_it() {
    let app = TestApp::start(shop::app(), &REQUIRED).await;
    let bob = app.sign_up("bob@example.com").await;
    let thief = app.anyone().signed_in("bob@example.com", PASSWORD).await;
    let asked = thief
        .post("/api/me/passkeys/begin", json!({"name": "mine"}))
        .await
        .ok();
    let begun = thief.post("/api/me/factor", json!({})).await.ok();
    let laptop = Device::new("https://example.test");
    passkey(&bob, &laptop, "laptop").await;
    // His other sessions ended with it; one that comes in again has nothing to go on with.
    thief.get("/api/me").await.refused(401, "not_signed_in");
    let thief = app.anyone().signed_in("bob@example.com", PASSWORD).await;
    let his = Device::new("https://example.test");
    thief
        .post(
            "/api/me/passkeys",
            json!({"ceremony": asked["ceremony"], "credential": his.create(&asked["options"])}),
        )
        .await
        .refused(403, "second_factor_missing");
    let code = code_of(&app, begun["secret"].as_str().unwrap());
    thief
        .post("/api/me/factor/verify", json!({"code": code}))
        .await
        .refused(403, "second_factor_missing");
}

/// The link who manages accounts gives is for who lost everything: his passkeys go as the code of his telephone does, and where a
/// second factor is wanted he sets one up anew.
#[tokio::test]
async fn a_link_from_who_manages_accounts_takes_the_passkeys_away_too() {
    let app = TestApp::start(shop::app(), &[("APP_REGISTRATION", "open")]).await;
    let bob = app.sign_up("bob@example.com").await;
    let laptop = Device::new("https://example.test");
    passkey(&bob, &laptop, "laptop").await;
    app.later(SignedDuration::from_mins(2));
    app.mails();
    app.admin()
        .await
        .post(
            &format!("/api/accounts/{}/link", bob.account().await),
            json!({}),
        )
        .await
        .ok();
    app.work().await;
    let secret = app.link_to("bob@example.com");
    let whose = app
        .anyone()
        .post("/api/auth/link", json!({"secret": secret}))
        .await
        .ok();
    assert_eq!(whose["logins"], json!(["bob@example.com"]));
    app.anyone()
        .post(
            "/api/auth/recover/complete",
            json!({"secret": secret, "password": "another long password"}),
        )
        .await
        .ok();
    let (_, _, done) = by_passkey(&app, &laptop, None).await;
    done.refused(401, "login_failed");
    app.work().await;
    let told: Vec<_> = app.mails().into_iter().map(|m| m.subject).collect();
    assert_eq!(told, ["shop: your password was changed"]);
}

/// Who sets his first password has changed nothing: he is not told that his password is another, as if somebody else had been there.
#[tokio::test]
async fn the_first_password_of_an_account_made_for_somebody_alarms_nobody() {
    let app = TestApp::start(shop::app(), &[]).await;
    app.admin()
        .await
        .post(
            "/api/accounts",
            json!({"kind": "person", "email": "cat@example.com"}),
        )
        .await
        .ok();
    app.work().await;
    let secret = app.link_to("cat@example.com");
    app.mails();
    let set = json!({"secret": secret, "password": "a first long password"});
    app.anyone()
        .post("/api/auth/recover/complete", set)
        .await
        .ok();
    app.work().await;
    assert!(app.mails().is_empty());
    app.anyone()
        .signed_in("cat@example.com", "a first long password")
        .await;
}

/// How somebody shows who he is becomes another: he is told, for it may not have been he.
#[tokio::test]
async fn whoever_gets_or_loses_a_second_factor_is_told_by_mail() {
    let app = shop().await;
    let bob = app.sign_up("bob@example.com").await;
    app.work().await;
    app.mails();
    let told = async || {
        app.work().await;
        let all = app.mails();
        assert!(all.iter().all(|m| m.to == "bob@example.com"), "{all:?}");
        all.into_iter().map(|m| m.subject).collect::<Vec<_>>()
    };
    let begun = bob.post("/api/me/factor", json!({})).await.ok();
    assert!(told().await.is_empty(), "nothing is another yet");
    let code = code_of(&app, begun["secret"].as_str().unwrap());
    bob.post("/api/me/factor/verify", json!({"code": code}))
        .await
        .ok();
    assert_eq!(told().await, ["shop: a code is asked when you sign in"]);
    let laptop = Device::new("https://example.test");
    let made = passkey(&bob, &laptop, "laptop").await;
    assert_eq!(told().await, ["shop: a passkey was added"]);
    bob.delete("/api/me/factor").await.ok();
    assert_eq!(told().await, ["shop: no code is asked any more"]);
    // Taken away though it was not there: nothing to tell.
    bob.delete("/api/me/factor").await.ok();
    assert!(told().await.is_empty());
    let id = made["id"].as_str().unwrap();
    bob.delete(&format!("/api/me/passkeys/{id}")).await.ok();
    assert_eq!(told().await, ["shop: a passkey was removed"]);
}

/// A key is the program's account: it is given only by who holds as much, and only for what there is.
#[tokio::test]
async fn a_key_of_a_program_is_not_given_by_who_holds_less_than_it() {
    let app = shop().await;
    let admin = app.admin().await;
    admin
        .post(
            "/api/roles",
            json!({"name": "support", "title": "Support", "permissions": ["accounts.manage"]}),
        )
        .await
        .ok();
    let ops = app.person("ops").await;
    app.grant(&ops.account().await, "support", None).await;
    let (_, strong) = app.program("strong").await;
    app.grant(&strong.to_string(), "administrator", None).await;
    let (_, weak) = app.program("weak").await;
    let until = app.now() + SignedDuration::from_hours(24);
    let keys = |id: &dyn std::fmt::Display| format!("/api/accounts/{id}/keys");
    ops.post(&keys(&strong), json!({"name": "mine", "until": until}))
        .await
        .refused(403, "not_allowed");
    // Not for a part of it either: what is in the part may be more tomorrow.
    let part = json!({"name": "mine", "until": until, "permissions": ["accounts.manage"]});
    ops.post(&keys(&strong), part)
        .await
        .refused(403, "not_allowed");
    ops.post(&keys(&weak), json!({"name": "his", "until": until}))
        .await
        .ok();
    let unknown = json!({"name": "his", "until": until, "permissions": ["accounts.manage", "accounts.manege"]});
    let answer = ops.post(&keys(&weak), unknown).await;
    answer.refused(422, "input_invalid");
    assert_eq!(
        answer.body["faults"],
        json!([{"field": "permissions.1", "code": "unknown"}])
    );
}

/// Shuts an account out (`disable`), or lets it in again (`enable`), as who manages accounts does.
async fn does(app: &TestApp, account: &str, what: &str) {
    let admin = app.admin().await;
    admin
        .post("/api/auth/confirm", json!({"password": PASSWORD}))
        .await
        .ok();
    let to = format!("/api/accounts/{account}/{what}");
    admin.post(&to, json!({})).await.ok();
}

/// The letter to whom an account was made for says what he signs in by; without either a name or an address there is no account, and
/// both fields are marked.
#[tokio::test]
async fn who_gets_an_account_is_told_his_login() {
    let app = TestApp::start(shop::app(), &[]).await;
    let admin = app.admin().await;
    app.mails();
    for new in [
        json!({"kind": "person", "username": "ann", "email": "ann@example.com"}),
        json!({"kind": "person", "email": "bob@example.com"}),
    ] {
        admin.post("/api/accounts", new).await.ok();
    }
    app.work().await;
    let letters: Vec<String> = app.mails().into_iter().map(|m| m.text).collect();
    assert!(letters[0].contains("you sign in as ann."), "{letters:?}");
    assert!(
        letters[1].contains("you sign in as bob@example.com."),
        "{letters:?}"
    );
    let no = admin.post("/api/accounts", json!({"kind": "person"})).await;
    no.refused(422, "login_missing");
    assert_eq!(
        no.body["faults"],
        json!([{"field": "username", "code": "login_missing"}, {"field": "email", "code": "login_missing"}])
    );
}

/// How many passkeys one may have is the same everywhere: an account is in no store.
#[tokio::test]
async fn how_many_passkeys_one_may_have_is_set_for_no_place() {
    let app = TestApp::start(shop::app(), &[]).await;
    let admin = app.admin().await;
    let set = "/api/settings/accounts.most_passkeys";
    let there = format!("{set}?place_kind=store&place_id={}", uuid::Uuid::new_v4());
    let no = admin.put(&there, json!({"value": 1})).await;
    no.refused(422, "setting_is_for_all");
    admin.put(set, json!({"value": 1})).await.ok();
}

/// One with a name and an address, by whose password he comes in.
async fn of_two_logins(app: &TestApp, name: &str) -> (String, Client) {
    let address = format!("{name}@example.com");
    let new = json!({"kind": "person", "username": name, "email": address});
    let made = app.admin().await.post("/api/accounts", new).await.ok();
    app.work().await;
    let body = json!({"secret": app.link_to(&address), "password": PASSWORD});
    let anyone = app.anyone();
    anyone.post("/api/auth/recover/complete", body).await.ok();
    let id = made["account"]["id"].as_str().unwrap().to_owned();
    (id, anyone.signed_in(name, PASSWORD).await)
}

/// What somebody who is not in is answered.
async fn tries(app: &TestApp, login: &str, password: &str) -> (u16, Value) {
    let body = json!({"login": login, "password": password});
    let came = app.anyone().post("/api/auth/login", body).await;
    (came.status, came.body)
}

/// His password is looked at ten times in a quarter of an hour, whichever of his logins it comes by, and whether to come in or to show
/// anew that it is he.
#[tokio::test]
async fn a_password_is_tried_so_often_by_all_the_logins_of_an_account_together() {
    let app = TestApp::start(shop::app(), &[]).await;
    let (id, ann) = of_two_logins(&app, "ann").await;
    for _ in 0..4 {
        assert_eq!(tries(&app, "ann", "wrong guess").await.0, 401);
        assert_eq!(tries(&app, "ann@example.com", "wrong guess").await.0, 401);
    }
    for _ in 0..2 {
        let wrong = json!({"password": "wrong guess"});
        let no = ann.post("/api/auth/confirm", wrong).await;
        no.refused(401, "login_failed");
    }
    // By neither was it ten times, and he is not told to wait: who tries both would know that they are one's. The right one is not
    // looked at all the same.
    let nobody = tries(&app, "nobody", PASSWORD).await;
    assert_eq!(nobody.0, 401);
    assert_eq!(tries(&app, "ann", PASSWORD).await, nobody);
    assert_eq!(tries(&app, "ann@example.com", PASSWORD).await, nobody);
    // Who is in already hears it.
    let right = json!({"password": PASSWORD});
    let no = ann.post("/api/auth/confirm", right.clone()).await;
    no.refused(429, "too_many_attempts");
    let admin = app.admin().await;
    let seen = format!("/api/accounts/{id}");
    assert_eq!(admin.get(&seen).await.ok()["waits"], true);
    // What was not looked at makes him wait no longer.
    app.later(SignedDuration::from_mins(14));
    assert_eq!(tries(&app, "ann", PASSWORD).await.0, 401);
    app.later(SignedDuration::from_mins(2));
    assert_eq!(tries(&app, "ann", PASSWORD).await.0, 204);
    assert_eq!(tries(&app, "ann@example.com", PASSWORD).await.0, 204);
    ann.post("/api/auth/confirm", right).await.ok();
    assert_eq!(admin.get(&seen).await.ok()["waits"], false);
}

/// Whoever knows a name and guesses an address of the same person learns nothing: after the one was tried too often, the other is
/// answered like one that nobody has, from the first time to the one that waits.
#[tokio::test]
async fn a_login_is_answered_like_one_nobody_has_while_the_account_waits() {
    let app = TestApp::start(shop::app(), &[]).await;
    let (id, _) = of_two_logins(&app, "ann").await;
    for nth in 0..=10 {
        let wait = tries(&app, "ann@example.com", "wrong guess").await.0;
        assert_eq!(wait, if nth < 10 { 401 } else { 429 });
    }
    for nth in 0..=10 {
        let hers = tries(&app, "ann", PASSWORD).await;
        assert_eq!(hers, tries(&app, "nobody", PASSWORD).await, "{nth}");
        assert_eq!(hers.0, if nth < 10 { 401 } else { 429 });
    }
    // Who knows that it was not she ends the wait, by both.
    let end = format!("/api/accounts/{id}/unlock");
    app.admin().await.post(&end, json!({})).await.ok();
    assert_eq!(tries(&app, "ann", PASSWORD).await.0, 204);
    assert_eq!(tries(&app, "ann@example.com", PASSWORD).await.0, 204);
}

#[tokio::test]
async fn nothing_is_told_by_a_webhook_nor_done_for_a_source_in_the_name_of_a_shut_account() {
    let other = roka_testing::Receiver::start().await;
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_OUTGOING_ALLOW", &other.allow()),
        ],
    )
    .await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let admin = app.admin().await;
    let account = payer(&app, &store).await;
    let hook = admin
        .post(
            "/api/hooks",
            json!({"url": format!("{}/in", other.url), "kinds": ["order"], "account_id": account}),
        )
        .await
        .ok();
    let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    admin
        .put(
            "/api/inbound/sources/payments",
            json!({"account_id": account, "secret": secret}),
        )
        .await
        .ok();
    does(&app, &account, "disable").await;
    let bob = app.sign_up("bob@example.com").await;
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    // What is paid is not booked in the name of the shut account: it waits for a person, and says why.
    let (headers, body) = signed(
        secret,
        "msg_1",
        app.now().as_second(),
        &json!({"order": id}),
    );
    assert_eq!(sent_in(&app, &headers, body).await, 204);
    app.work().await;
    let seen = bob.get(&format!("/api/orders/{id}")).await.ok();
    assert_eq!(seen["order"]["status"], "placed");
    let stuck = admin.get("/api/inbound/stuck").await.ok()["data"].take();
    assert_eq!(stuck[0]["their_id"], "msg_1");
    let why = stuck[0]["error"].as_str().unwrap();
    assert!(why.contains("account_shut"), "{why}");
    assert_eq!(stuck[0]["refusal"]["code"], "account_shut");
    // And where it is said as whom it is done, that nothing can be.
    let sources = admin.get("/api/inbound/sources").await.ok();
    let payments = sources
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "payments")
        .unwrap();
    assert_eq!(payments["unfit"], "account_shut");
    // Nor is another system told by it.
    let deliveries = format!(
        "/api/hooks/{}/deliveries",
        hook["hook"]["id"].as_str().unwrap()
    );
    let mut told = Value::Null;
    for _ in 0..100 {
        app.round_until("hooks.tail", || true).await;
        told = admin.get(&deliveries).await.ok()["data"].take();
        if told[0]["state"].is_string() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        (told[0]["state"].clone(), told[0]["error"].clone()),
        (json!("not_seen"), json!("account_shut"))
    );
    assert_eq!(other.waiting(), 0);
}

/// Bob, who chose to be told by mail of what he paid; and an order of his paid, by its id.
async fn told_by_mail(app: &TestApp) -> Client {
    let bob = app.sign_up("bob@example.com").await;
    bob.put(
        "/api/me/notices/choices",
        json!({"chosen": [{"kind": "shop.order_paid", "channel": "mail"}]}),
    )
    .await
    .ok();
    bob
}
async fn pays(manager: &Client, bob: &Client, order: Value) -> String {
    let placed = bob.post("/api/orders", order).await.ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    manager
        .post(&format!("/api/orders/{id}/payment"), json!({}))
        .await
        .ok();
    id
}
/// What went to him of orders paid, since it was last asked.
fn paid(app: &TestApp) -> Vec<String> {
    let all = app.mails().into_iter();
    all.filter(|m| m.text.contains("is paid"))
        .map(|m| m.text)
        .collect()
}

/// Whoever is shut out is told nothing outside, of what comes now or of what waited to go; his inbox has it.
#[tokio::test]
async fn whoever_is_shut_out_gets_no_mail_of_his_notices_and_finds_them_when_he_is_back() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 20).await;
    let bob = told_by_mail(&app).await;
    let me = bob.account().await;
    pays(&manager, &bob, order(&store, &product, 1)).await;
    app.work().await;
    assert_eq!(paid(&app).len(), 1);
    // Held for ten minutes after the first; then he is shut out, and another comes.
    pays(&manager, &bob, order(&store, &product, 1)).await;
    app.work().await;
    let last = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    does(&app, &me, "disable").await;
    app.later(SignedDuration::from_mins(11));
    let last = last["order"]["id"].as_str().unwrap();
    manager
        .post(&format!("/api/orders/{last}/payment"), json!({}))
        .await
        .ok();
    app.work().await;
    app.later(SignedDuration::from_mins(11));
    app.work().await;
    // The channel sends to no shut account whatever: that nothing is even handed to it is in what went.
    assert!(paid(&app).is_empty());
    let went: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka_notices.sent WHERE account_id = $1::text::uuid",
            &[&me],
        )
        .await;
    assert_eq!(went, [1]);
    does(&app, &me, "enable").await;
    let bob = app.anyone().signed_in("bob@example.com", PASSWORD).await;
    assert_eq!(bob.get("/api/me/notices").await.ok()["unread"], 3);
}

/// What waited to go together is looked at when it goes: what he sees no more by then is not told.
#[tokio::test]
async fn what_waited_to_go_together_says_nothing_of_what_he_sees_no_more() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 20).await;
    let bob = told_by_mail(&app).await;
    let cid = app.sign_up("cid@example.com").await;
    let buys = || order(&store, &product, 1);
    pays(&manager, &bob, buys()).await;
    app.work().await;
    paid(&app);
    let (lost, his, other) = (
        pays(&manager, &bob, buys()).await,
        pays(&manager, &bob, buys()).await,
        pays(&manager, &bob, buys()).await,
    );
    app.work().await;
    app.owner_connection()
        .await
        .execute(
            "UPDATE shop.orders SET customer_id = $1::text::uuid WHERE id = $2::text::uuid",
            &[&cid.account().await, &lost],
        )
        .await
        .unwrap();
    app.later(SignedDuration::from_mins(11));
    app.work().await;
    let went = paid(&app);
    assert_eq!(went.len(), 1, "{went:?}");
    assert!(went[0].contains(&his) && went[0].contains(&other));
    assert!(!went[0].contains(&lost), "{}", went[0]);
    assert!(went[0].contains("2 of the same kind"), "{}", went[0]);
}

/// All that points to an account goes when it is closed: how he signed in, by the company's login too, so that who comes by it
/// again is somebody new.
#[tokio::test]
async fn nothing_that_lets_somebody_in_is_left_of_a_closed_account() {
    let company = roka_testing::Company::start().await;
    let app = crate::elsewhere::open_with(&[(&company, &[("TRUST_ADDRESS", "yes")])]).await;
    let bob = app.anyone();
    company.sign_in(&bob, "7", "bob@example.com", "").await;
    let first = bob.account().await;
    let laptop = Device::new("https://example.test");
    passkey(&bob, &laptop, "laptop").await;
    bob.post("/api/me/factor", json!({})).await.ok();
    bob.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    // Whatever table of the accounts points to one, now and in time to come; but for when it was shut, which lets nobody in, and by
    // which nobody is said to have held anything after.
    let tables: Vec<String> = app
        .sql(
            "SELECT DISTINCT format('SELECT count(*) FROM %s WHERE %I = $1::text::uuid', c.conrelid::regclass, a.attname) FROM pg_constraint c
             JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = c.conkey[1]
             WHERE c.contype = 'f' AND c.confrelid = 'roka_accounts.account'::regclass AND c.connamespace = 'roka_accounts'::regnamespace AND c.conrelid <> 'roka_accounts.shut'::regclass",
            &[],
        )
        .await;
    assert!(tables.len() >= 6, "{tables:?}");
    for left in &tables {
        assert_eq!(app.sql::<i64>(left, &[&first]).await, [0], "{left}");
    }
    let again = app.anyone();
    let to = company.sign_in(&again, "7", "bob@example.com", "").await;
    assert_eq!(to, "/");
    assert_ne!(again.account().await, first);
}

/// Anybody may say he is an assistant's program: one nobody lets in is let go of after a day, one somebody has in stays.
#[tokio::test]
async fn a_program_of_an_assistant_nobody_let_in_is_let_go_of() {
    let app = shop().await;
    let bob = app.sign_up("bob@example.com").await;
    let_in(&app, &bob, json!([])).await;
    let nobodys =
        json!({"client_name": "Nobody's", "redirect_uris": ["https://assistant.example/cb"]});
    app.anyone().post("/api/oauth/register", nobodys).await.ok();
    let names = "SELECT name FROM roka_oauth.client ORDER BY name";
    app.later(SignedDuration::from_hours(23));
    app.rounds().await;
    assert_eq!(app.sql::<String>(names, &[]).await, ["Helper", "Nobody's"]);
    app.later(SignedDuration::from_hours(2));
    app.rounds().await;
    assert_eq!(app.sql::<String>(names, &[]).await, ["Helper"]);
    // Nor is one kept for ever that nobody has in any more.
    app.later(SignedDuration::from_hours(24 * 100));
    app.rounds().await;
    app.later(SignedDuration::from_hours(2));
    app.rounds().await;
    assert!(app.sql::<String>(names, &[]).await.is_empty());
}

/// A list that is longer than a page says so: nobody takes the first fifty for all there are.
#[tokio::test]
async fn the_list_of_grants_says_where_it_goes_on() {
    let app = shop().await;
    let admin = app.admin().await;
    let ann = app.sign_up("ann@example.com").await.account().await;
    app.owner_connection()
        .await
        .execute(
            "INSERT INTO roka_permissions.grant (id, account_id, role, scope, place_kind, place_id, given_at) SELECT gen_random_uuid(), $1::text::uuid, 'store_clerk', 'place', 'store', gen_random_uuid(), now() FROM generate_series(1, 150)",
            &[&ann],
        )
        .await
        .unwrap();
    let of = |more: &str| format!("/api/grants?account={ann}{more}");
    let first = admin.get(&of("")).await.ok();
    assert_eq!(first["data"].as_array().unwrap().len(), 50);
    let next = first["next_cursor"].as_str().unwrap();
    let rest = of(&format!("&limit=150&cursor={next}"));
    let rest = admin.get(&rest).await.ok();
    assert_eq!(rest["data"].as_array().unwrap().len(), 100);
    assert!(rest.get("next_cursor").is_none(), "{rest}");
    let elsewhere = format!("/api/grants?cursor={next}");
    admin.get(&elsewhere).await.refused(400, "cursor_invalid");
}

/// He ends all his other sessions at once: he does not know which of them somebody else has.
#[tokio::test]
async fn one_ends_all_his_other_sessions_and_stays_himself() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let other = app.anyone().signed_in("ann@example.com", PASSWORD).await;
    let telephone = app
        .anyone()
        .post(
            "/api/auth/login",
            json!({"login": "ann@example.com", "password": PASSWORD, "device": "telephone"}),
        )
        .await
        .ok();
    let telephone = telephone["token"].as_str().unwrap().to_owned();
    let telephone = app
        .anyone()
        .with_header("authorization", &format!("Bearer {telephone}"));
    telephone.get("/api/me").await.ok();
    ann.delete("/api/me/sessions").await.ok();
    other.get("/api/me").await.refused(401, "not_signed_in");
    telephone.get("/api/me").await.refused(401, "not_signed_in");
    let left = ann.get("/api/me/sessions").await.ok();
    assert_eq!(left.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn while_one_request_writes_that_he_is_there_the_others_go_on() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    app.away(SignedDuration::from_mins(2));
    let seen = "SELECT max(seen_at) FROM roka_accounts.session";
    let before = app.sql::<Timestamp>(seen, &[]).await;
    let one = app.owner_connection().await;
    one.batch_execute("BEGIN; UPDATE roka_accounts.session SET seen_at = seen_at")
        .await
        .unwrap();
    let others = join_all((0..9).map(|_| ann.get("/api/me")));
    let others = tokio::time::timeout(Duration::from_secs(20), others).await;
    for answer in others.unwrap() {
        answer.ok();
    }
    assert_eq!(app.sql::<Timestamp>(seen, &[]).await, before);
    one.batch_execute("ROLLBACK").await.unwrap();
    ann.get("/api/me").await.ok();
    assert_eq!(app.sql::<Timestamp>(seen, &[]).await, [app.now()]);
}

/// Whoever may see all that happens looks it up; what he asked is in the audit before he is shown anything.
#[tokio::test]
async fn what_was_done_is_looked_up_by_who_may_and_that_is_written_down() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let bob = app.sign_up("bob@example.com").await;
    let me = bob.account().await;
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap();
    bob.get("/api/audit").await.refused(403, "not_allowed");
    app.anyone()
        .post(
            "/api/auth/login",
            json!({"login": "bob@example.com", "password": "not his password"}),
        )
        .await
        .refused(401, "login_failed");
    let admin = app.admin().await;
    let found = async |query: &str| {
        let page = admin.get(&format!("/api/audit?{query}")).await.ok();
        page["data"].as_array().unwrap().clone()
    };
    let of_order = found(&format!("kind=order&record_id={id}")).await;
    assert_eq!(of_order.len(), 1, "{of_order:?}");
    assert_eq!(
        (of_order[0]["op"].clone(), of_order[0]["account"].clone()),
        (json!("insert"), json!("bob@example.com"))
    );
    assert!(of_order[0].get("changes").is_none() && of_order[0].get("detail").is_none());
    let refused = found(&format!("account={me}&outcome=refused")).await;
    let what: Vec<&str> = refused
        .iter()
        .map(|l| l["action"].as_str().unwrap())
        .collect();
    assert_eq!(what, ["accounts.login", "audit.search"], "the newest first");
    // Both days count, whole.
    let today = app.now().to_string()[..10].to_owned();
    let days = format!("account={me}&from={today}&to={today}");
    assert!(!found(&days).await.is_empty());
    assert!(
        found(&format!("account={me}&to=2020-01-01"))
            .await
            .is_empty()
    );
    admin
        .get(&format!("/api/audit?from={today}&to=2020-01-01"))
        .await
        .refused(422, "input_invalid");
    // What was looked for is written down, and is found itself.
    let asked: Vec<Value> = app
        .sql(
            "SELECT detail FROM roka.audit WHERE action = 'audit.search' AND outcome = 'done' AND detail ? 'record_id'",
            &[],
        )
        .await;
    assert_eq!(asked, [json!({"kind": "order", "record_id": id})]);
    // A page says where it goes on.
    for _ in 0..101 {
        app.context()
            .record(
                &roka::core::Caller::system("test"),
                roka::core::Event::new("test.made", roka::core::Outcome::Done),
            )
            .await;
    }
    let first = admin.get("/api/audit?action=test.made").await.ok();
    assert_eq!(
        found("action=test.made,nobody.does,accounts.login&outcome=done")
            .await
            .len(),
        50,
        "any of them"
    );
    // By the kind of record and the end of the name: what the page of an order calls it.
    let ends = |l: &Value| {
        l["action"]
            .as_str()
            .unwrap()
            .rsplit('.')
            .next()
            .unwrap()
            .to_owned()
    };
    let last = ends(&found(&format!("kind=order&record_id={id}")).await[0]);
    let so_called = found(&format!("action=order:{last}")).await;
    assert!(
        !so_called.is_empty()
            && so_called
                .iter()
                .all(|l| l["kind"] == "order" && ends(l) == last)
    );
    assert_eq!(first["data"].as_array().unwrap().len(), 50);
    let path = "/api/audit?action=test.made";
    let whole = admin.get(&format!("{path}&limit=200")).await.ok()["data"].clone();
    assert_eq!(whole.as_array().unwrap().len(), 101);
    let next = first["next_cursor"].as_str().unwrap();
    let on = admin.get(&format!("{path}&cursor={next}")).await.ok();
    assert_eq!(on["data"][0], whole[50]);
    // Where it went on stands in it, and not the cursor, which says nothing to whoever reads it.
    let seen = "SELECT detail FROM roka.audit WHERE action = 'audit.search' AND detail ? 'after'";
    let seen: Vec<Value> = app.sql(seen, &[]).await;
    assert_eq!(
        seen,
        [json!({"action": ["test.made"], "after": whole[49]["id"]})]
    );
    // A cursor is of what was asked with it.
    for other in ["/api/audit?action=test.other", "/api/audit?outcome=done"] {
        let other = admin.get(&format!("{other}&cursor={next}")).await;
        other.refused(400, "cursor_invalid");
    }
    // Around one of them, by its id or by its moment, and on from there to both ends.
    let of = |page: &Value| page["data"].as_array().unwrap().clone();
    let one = whole[60]["id"].as_str().unwrap();
    let around = admin.get(&format!("{path}&around={one}&limit=20")).await;
    let around = around.ok();
    let at = usize::try_from(around["at"].as_u64().unwrap()).unwrap();
    assert_eq!(around["data"][at], whole[60]);
    let (mut newer, mut older) = (around.clone(), around.clone());
    let mut all = of(&around);
    while let Some(cursor) = newer["prev_cursor"].as_str() {
        let more = format!("{path}&limit=20&cursor={cursor}");
        newer = admin.get(&more).await.ok();
        all.splice(0..0, of(&newer));
    }
    while let Some(cursor) = older["next_cursor"].as_str() {
        let more = format!("{path}&limit=20&cursor={cursor}");
        older = admin.get(&more).await.ok();
        all.extend(of(&older));
    }
    assert_eq!(json!(all), whole);
    let at = whole[60]["at"].as_str().unwrap();
    let then = admin.get(&format!("{path}&around={at}&limit=3")).await.ok();
    assert!(of(&then).iter().any(|one| one["at"] == at), "{then}");
    let none = "01000000-0000-7000-8000-000000000000";
    let none = admin.get(&format!("{path}&around={none}")).await;
    none.refused(404, "not_found");
}

/// A setting, a role, a day, a hook, where a source's messages go: none of them is a record with a history one can open, so the
/// audit itself says which it was, what it was before and what it is.
#[tokio::test]
async fn what_has_no_history_of_its_own_says_in_the_audit_what_became_of_it() {
    let app = TestApp::start(shop::app(), &[]).await;
    let admin = app.admin().await;
    let me = admin.account().await;
    let said = async |action: &str| -> Vec<Value> {
        let page = admin.get(&format!("/api/audit?action={action}")).await.ok();
        let lines = page["data"].as_array().unwrap().iter().rev();
        lines.map(|line| line["said"].clone()).collect()
    };
    let setting = "/api/settings/work_days.week";
    for week in [json!(["monday"]), json!(["friday"])] {
        admin.put(setting, json!({"value": week})).await.ok();
    }
    // Who changed it last, and when, stands with it.
    let all = admin.get("/api/settings").await.ok();
    let week = all
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "work_days.week");
    let set = &week.unwrap()["set"][0];
    assert_eq!(
        (&set["changed_by"], &set["changed_at"]),
        (&json!(me), &json!(app.now().to_string()))
    );
    admin.delete(setting).await.ok();
    let of = |was, became| json!({"setting": {"name": "work_days.week", "place_kind": null, "place_id": null, "was": was, "became": became}});
    assert_eq!(
        said("settings.put_settings_name").await,
        [
            of(json!([]), json!([["monday"]])),
            of(json!([["monday"]]), json!([["friday"]]))
        ]
    );
    assert_eq!(
        said("settings.delete_settings_name").await,
        [of(json!([["friday"]]), json!([]))]
    );
    let day = "/api/work-days/2027-05-01";
    admin.put(day, json!({"working": true})).await.ok();
    admin.delete(day).await.ok();
    let of = |working| json!({"work_day": {"day": "2027-05-01", "working": working, "place_kind": null, "place_id": null}});
    assert_eq!(
        said("work_days.delete_work_days_day").await,
        [of(json!([true, null]))]
    );
    let role = json!({"name": "clerk", "title": "Clerk", "permissions": ["audit.read"]});
    admin.post("/api/roles", role).await.ok();
    let role = json!({"title": "Clerk", "permissions": [], "disabled": true});
    admin.put("/api/roles/clerk", role).await.ok();
    // What stayed as it was is not among it.
    assert_eq!(
        said("permissions.put_roles_name").await,
        [
            json!({"role": "clerk", "changes": {"permissions": [["audit.read"], []], "disabled": [false, true]}})
        ]
    );
    let hook = json!({"url": "https://a.example/in", "kinds": ["order"], "account_id": me});
    let made = admin.post("/api/hooks", hook).await.ok();
    let at = format!("/api/hooks/{}", made["hook"]["id"].as_str().unwrap());
    let hook = json!({"url": "https://b.example/in", "kinds": ["order"], "account_id": me, "active": false});
    admin.put(&at, hook).await.ok();
    admin.delete(&at).await.ok();
    assert_eq!(
        said("hooks.put_hooks_id").await,
        [
            json!({"hook": "https://a.example/in", "changes": {"url": ["https://a.example/in", "https://b.example/in"], "active": [true, false]}})
        ]
    );
    assert_eq!(
        said("hooks.delete_hooks_id").await[0]["changes"]["kinds"],
        json!([["order"], null])
    );
    let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    let source = json!({"account_id": me, "secret": secret});
    admin
        .put("/api/inbound/sources/payments", source)
        .await
        .ok();
    // That the secret is another is said, not what it is.
    assert_eq!(
        said("hooks.put_inbound_sources_name").await,
        [
            json!({"source": "payments", "changes": {"account_id": [null, me], "secret": [null, null]}})
        ]
    );
}

/// One account is opened by whoever sees the list of them, and by nobody else.
#[tokio::test]
async fn one_account_is_opened_by_who_sees_the_list() {
    let app = TestApp::start(shop::app(), &[]).await;
    let ann = app.person("ann").await;
    let at = format!("/api/accounts/{}", ann.account().await);
    let admin = app.admin().await;
    let one = admin.get(&at).await.ok();
    let list = admin.get("/api/accounts?search=ann").await.ok();
    assert_eq!(one, list["data"][0]);
    assert_eq!(one["username"], "ann");
    // By their ids, for the names of those another page speaks of.
    let bob = app.person("bob").await.account().await;
    let two = format!("/api/accounts?id={},{bob}", ann.account().await);
    let two = admin.get(&two).await.ok();
    let names: Vec<_> = two["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["username"])
        .collect();
    assert_eq!(names, ["bob", "ann"]);
    // Only those of programs, where something is to be done as one.
    app.program("carrier").await;
    let programs = admin.get("/api/accounts?kind=program").await.ok();
    assert_eq!(programs["data"].as_array().unwrap().len(), 1);
    assert_eq!(programs["data"][0]["kind"], "program");
    ann.get(&at).await.refused(403, "not_allowed");
    app.anyone().get(&at).await.refused(401, "not_signed_in");
    admin
        .get(&format!("/api/accounts/{}", uuid::Uuid::new_v4()))
        .await
        .refused(404, "not_found");
}

/// Whoever asks what another holds asks it in his own transaction: with every connection in use nobody waits for a second.
#[tokio::test]
async fn as_many_at_once_as_like_look_into_accounts_with_few_connections() {
    // A place for each of them: a busy machine must not turn one away before he comes to the connections.
    let few = [("APP_DB_MAX_CONNS", "2"), ("APP_MAX_REQUESTS", "24")];
    let app = TestApp::start(shop::app(), &few).await;
    let bob = app.person("bob").await.account().await;
    let admin = app.admin().await;
    let link = format!("/api/accounts/{bob}/link");
    let close = format!("/api/accounts/{bob}/close");
    let gives = (0..12).map(|_| admin.post(&link, json!({})));
    let looks = (0..12).map(|_| admin.get(&close));
    let (gave, looked) = tokio::join!(join_all(gives), join_all(looks));
    for answer in gave.into_iter().chain(looked) {
        answer.ok();
    }
}

/// Shut out, he keeps what he was given, for he may only be locked for a while; a system where he has gone for good takes it from
/// him then, and it is not his again when he comes back.
#[tokio::test]
async fn a_module_hears_whose_an_address_is_once_he_has_shown_it() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let hears = heard.clone();
    let guests = Module::new("guests").hears(move |_: Tx, it: Arc<Verified>| {
        hears
            .lock()
            .unwrap()
            .push((it.address.clone(), it.account.to_string()));
        async { Ok(()) }
    });
    let app = TestApp::start(shop::app().module(guests), &[("APP_REGISTRATION", "open")]).await;
    let ann = app.sign_up("ann@example.com").await;
    let id = ann.account().await;
    ann.put("/api/me/email", json!({"email": "ann@new.example"}))
        .await
        .ok();
    app.work().await;
    let before = heard.lock().unwrap().clone();
    let link = app.link_to("ann@new.example");
    app.anyone()
        .post("/api/auth/email/complete", json!({"secret": link}))
        .await
        .ok();
    let heard = heard.lock().unwrap();
    let of_ann = |address: &str| heard.contains(&(address.to_owned(), id.clone()));
    assert!(of_ann("ann@example.com") && of_ann("ann@new.example"));
    // Asking for another address shows nothing yet.
    assert!(
        !before
            .iter()
            .any(|(address, _)| address == "ann@new.example")
    );
}

#[tokio::test]
async fn who_is_let_in_again_has_what_he_was_given_unless_the_system_took_it_when_he_was_shut_out()
{
    for takes in [false, true] {
        let gone = Module::new("leavers").hears(move |tx: Tx, left: Arc<Leaves>| async move {
            if takes && left.how == Departure::Disabled {
                tx.take_all(left.account).await?;
            }
            Ok(())
        });
        let app = TestApp::start(shop::app().module(gone), &[("APP_REGISTRATION", "open")]).await;
        let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
        let me = app.sign_up("clerk@example.com").await.account().await;
        app.grant(&me, "store_clerk", Some(("store", &store))).await;
        does(&app, &me, "disable").await;
        does(&app, &me, "enable").await;
        let clerk = app.anyone().signed_in("clerk@example.com", PASSWORD).await;
        let path = format!("/api/products/{product}");
        let was = manager.get(&path).await.ok();
        let edited =
            json!({"name": "Black tea", "price": was["price"], "stock": 10, "published": true});
        let done = clerk.put(&path, edited).await;
        assert_eq!(done.status == 200, !takes, "{takes}: {}", done.status);
    }
}

#[tokio::test]
async fn an_account_that_cannot_be_made_says_which_field_is_not_right() {
    let app = shop().await;
    let admin = app.admin().await;
    let add = async |sent: Value| admin.post("/api/accounts", sent).await;
    let one = json!({"kind": "program", "username": "robot", "email": "robot@example.com"});
    add(one).await.ok();
    for (sent, status, field, code) in [
        (
            json!({"username": "a robot"}),
            422,
            "username",
            "username_invalid",
        ),
        (json!({"username": "Robot"}), 409, "username", "login_taken"),
        (
            json!({"username": "other", "email": "robot@example.com"}),
            409,
            "email",
            "login_taken",
        ),
    ] {
        let mut sent = sent;
        sent["kind"] = "program".into();
        let no = add(sent).await;
        no.refused(status, code);
        assert_eq!(no.body["faults"], json!([{"field": field, "code": code}]));
    }
}
