//! Every way in, by the same door: what a stranger can do to it, what is left behind of a letter, and what somebody may come in by who
//! lost everything else.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use futures_util::stream;
use roka::prelude::SignedDuration;
use roka_testing::{Body, Company, Device, Method, PASSWORD, TestApp, Value, json};

use crate::shop::{by_passkey, passkey, shop};

const MINUTE: SignedDuration = SignedDuration::from_secs(61);

/// The key signs him in later without a name typed first, and only one kept on the device does; and the server says so, not the page.
#[tokio::test]
async fn a_passkey_is_asked_for_so_that_it_signs_him_in_later() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let asked = ann
        .post("/api/me/passkeys/begin", json!({"name": "key"}))
        .await
        .ok();
    let select = &asked["options"]["publicKey"]["authenticatorSelection"];
    assert_eq!(select["residentKey"], "required", "{select}");
    assert_eq!(select["requireResidentKey"], true, "{select}");
    assert_eq!(select["userVerification"], "required", "{select}");
    let device = Device::new("https://example.test");
    let made = device.create(&asked["options"]);
    ann.post(
        "/api/me/passkeys",
        json!({"ceremony": asked["ceremony"], "credential": made}),
    )
    .await
    .ok();
    // Shown anew, his own keys are named: one that cannot tell which it holds finds itself.
    let asked = ann
        .post("/api/auth/confirm/passkey/begin", json!({}))
        .await
        .ok();
    let named = &asked["options"]["publicKey"]["allowCredentials"];
    assert_eq!(named[0]["id"], made["id"], "{asked}");
    assert_eq!(asked["options"]["mediation"], Value::Null, "{asked}");
}

/// Who was put out while he still sent what he asks for adds nothing: neither where it is a way in, nor, sent slowly, anywhere.
#[tokio::test]
async fn who_is_put_out_while_he_sends_does_nothing_more() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let sends = |held: Duration, path: &'static str, body: Value| {
        let thief = app.anyone();
        async move {
            let thief = thief.signed_in("ann@example.com", PASSWORD).await;
            let thief = thief.with_header("idempotency-key", "one");
            let whole = stream::once(async move {
                tokio::time::sleep(held).await;
                Ok::<_, std::io::Error>(body.to_string())
            });
            let method = if path.ends_with("language") {
                Method::PUT
            } else {
                Method::POST
            };
            let whole = Body::from_stream(whole);
            thief.raw(method, path, whole, "application/json").await.0
        }
    };
    let ends = async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        ann.delete("/api/me/sessions").await.ok();
    };
    let (key, language, ()) = tokio::join!(
        sends(
            Duration::from_millis(950),
            "/api/me/passkeys/begin",
            json!({"name": "his"})
        ),
        sends(
            Duration::from_millis(1500),
            "/api/me/language",
            json!({"language": "en"})
        ),
        ends
    );
    key.refused(401, "not_signed_in");
    language.refused(401, "not_signed_in");
}

/// Whoever comes in by his passkey alone keeps it: without it nobody would get in.
#[tokio::test]
async fn the_passkey_he_comes_in_by_alone_does_not_go() {
    let google = Company::called("google").await;
    let app = crate::elsewhere::open_with(&[(&google, &[("TRUST_ADDRESS", "yes")])]).await;
    let bob = app.anyone();
    google.sign_in(&bob, "2", "bob@example.com", "").await;
    let device = Device::new("https://example.test");
    let key = passkey(&bob, &device, "laptop").await;
    bob.delete("/api/me/logins/google").await.ok();
    let key = format!("/api/me/passkeys/{}", key["id"].as_str().unwrap());
    bob.delete(&key).await.refused(422, "last_way_in");
    // Where he can set a password as well, it may go.
    bob.put("/api/me/password", json!({"password": PASSWORD}))
        .await
        .ok();
    bob.delete(&key).await.ok();
}

/// What a passkey answered is good once, for what it was asked, and is never taken from another.
#[tokio::test]
async fn an_answer_of_a_passkey_is_good_once_and_for_what_it_was_asked() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let device = Device::new("https://example.test");
    passkey(&ann, &device, "laptop").await;
    let anyone = app.anyone();
    let asked = anyone.post("/api/auth/passkey/begin", json!({})).await.ok();
    let answer =
        json!({"ceremony": asked["ceremony"], "credential": device.get(&asked["options"], None)});
    anyone.post("/api/auth/passkey", answer.clone()).await.ok();
    anyone
        .post("/api/auth/passkey", answer.clone())
        .await
        .refused(422, "passkey_not_asked");
    ann.post("/api/auth/confirm/passkey", answer)
        .await
        .refused(422, "passkey_not_asked");
    // Nor once it is old, nor one nobody asked.
    let asked = anyone.post("/api/auth/passkey/begin", json!({})).await.ok();
    let answer =
        json!({"ceremony": asked["ceremony"], "credential": device.get(&asked["options"], None)});
    app.later(SignedDuration::from_mins(6));
    anyone
        .post("/api/auth/passkey", answer)
        .await
        .refused(422, "passkey_not_asked");
}

/// Whoever is not signed in and changes nothing leaves nothing behind: neither in the audit, which nobody can clear, nor elsewhere.
#[tokio::test]
async fn who_is_nobody_and_does_nothing_leaves_nothing_behind() {
    let app = shop().await;
    let anyone = app.anyone();
    for _ in 0..5 {
        anyone.post("/api/auth/passkey/begin", json!({})).await.ok();
        let form = format!(
            "grant_type=refresh_token&refresh_token=nonsense&client_id={}",
            uuid::Uuid::new_v4()
        );
        let kind = "application/x-www-form-urlencoded";
        let said = anyone
            .raw(Method::POST, "/api/oauth/token", Body::from(form), kind)
            .await;
        assert_eq!(said.0.status, 400);
    }
    let lines: Vec<String> = app
        .sql(
            "SELECT action || ' ' || outcome FROM roka.audit WHERE account_id IS NULL AND way = 'person'",
            &[],
        )
        .await;
    assert!(lines.is_empty(), "{lines:?}");
}

/// A program of an assistant sends all the standard has, and one place says it is a program only so often.
#[tokio::test]
async fn a_program_of_an_assistant_registers_with_all_the_standard_has() {
    let app = shop().await;
    let anyone = app.anyone();
    let whole = json!({
        "client_name": "Claude", "redirect_uris": ["https://claude.ai/api/mcp/auth_callback"],
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
        "token_endpoint_auth_method": "none", "scope": "x", "logo_uri": "https://claude.ai/logo.png"
    });
    let said = anyone.post("/api/oauth/register", whole).await.ok();
    assert_eq!(said["client_name"], "Claude");
    // One that does not say its name is called by where it goes.
    let bare = json!({"redirect_uris": ["https://assistant.example/back"]});
    let said = anyone.post("/api/oauth/register", bare.clone()).await.ok();
    assert_eq!(said["client_name"], "assistant.example");
    for _ in 0..18 {
        anyone.post("/api/oauth/register", bare.clone()).await.ok();
    }
    app.later(SignedDuration::from_mins(20));
    let no = anyone.post("/api/oauth/register", bare.clone()).await;
    assert_eq!(no.headers["retry-after"], "2400");
    no.refused(429, "too_many_attempts");
    app.later(SignedDuration::from_mins(40));
    anyone.post("/api/oauth/register", bare).await.ok();
}

/// The link lets in whoever has it: it is in no table and no backup for others to read, neither is the code of a text.
#[tokio::test]
async fn a_letter_that_waits_does_not_show_its_link() {
    let app = shop().await;
    app.sign_up("ann@example.com").await;
    app.work().await;
    app.mails();
    app.later(MINUTE);
    app.anyone()
        .post("/api/auth/recover", json!({"email": "ann@example.com"}))
        .await
        .ok();
    let waits: Vec<String> = app
        .sql(
            "SELECT input::text FROM roka_tasks.task WHERE name = 'mail'",
            &[],
        )
        .await;
    assert_eq!(waits.len(), 1);
    assert!(!waits[0].contains("/account/recover"), "{waits:?}");
    app.work().await;
    let secret = app.link_to("ann@example.com");
    let whose = app
        .anyone()
        .post("/api/auth/link", json!({"secret": secret}))
        .await
        .ok();
    assert_eq!(whose["logins"], json!(["ann@example.com"]));
}

/// Whoever knows an address can have letters sent there, and thereby keeps nobody else's from it, nor voids those that went before.
#[tokio::test]
async fn a_stranger_who_asks_for_letters_keeps_none_from_an_address() {
    let app = shop().await;
    let admin = app.admin().await.clone();
    let anyone = app.anyone();
    let ask = async || {
        anyone
            .post("/api/auth/recover", json!({"email": "ann@example.com"}))
            .await
    };
    app.sign_up("ann@example.com").await;
    app.work().await;
    app.mails();
    app.later(MINUTE);
    ask().await.ok();
    app.work().await;
    let his = app.link_to("ann@example.com");
    // That to sign up by was the first of the ten.
    for _ in 0..8 {
        app.later(MINUTE);
        ask().await.ok();
    }
    app.later(MINUTE);
    let no = ask().await;
    // A day after the first of the ten, not a day from now.
    let wait: i64 = no.headers["retry-after"].to_str().unwrap().parse().unwrap();
    assert!((86_400 - 620..86_400 - 600).contains(&wait), "{wait}");
    no.refused(429, "too_many_attempts");
    // Who manages accounts reaches him all the same, and the first letter still opens.
    let id: Vec<uuid::Uuid> = app
        .sql(
            "SELECT account_id FROM roka_accounts.login WHERE value = 'ann@example.com'",
            &[],
        )
        .await;
    let reset = json!({"secret": his, "password": "another long password"});
    let whose = json!({"secret": his});
    anyone.post("/api/auth/link", whose.clone()).await.ok();
    admin
        .post("/api/auth/confirm", json!({"password": PASSWORD}))
        .await
        .ok();
    admin
        .post(&format!("/api/accounts/{}/link", id[0]), json!({}))
        .await
        .ok();
    // What he is given is in the place of all he had: his mailbox may be another's.
    anyone
        .post("/api/auth/recover/complete", reset)
        .await
        .refused(422, "link_void");
}

/// One of the letters he asked for is used: the others open nothing any more.
#[tokio::test]
async fn one_link_used_voids_the_others() {
    let app = shop().await;
    app.sign_up("ann@example.com").await;
    let mut links = Vec::new();
    for _ in 0..2 {
        app.work().await;
        app.mails();
        app.later(MINUTE);
        app.anyone()
            .post("/api/auth/recover", json!({"email": "ann@example.com"}))
            .await
            .ok();
        app.work().await;
        links.push(app.link_to("ann@example.com"));
    }
    let set = |secret: &String| json!({"secret": secret, "password": "another long password"});
    let to = "/api/auth/recover/complete";
    app.anyone().post(to, set(&links[0])).await.ok();
    app.anyone()
        .post(to, set(&links[1]))
        .await
        .refused(422, "link_void");
}

/// Who may sign up by himself does not write to strangers in our name by saying that their addresses are to be his.
#[tokio::test]
async fn one_account_has_few_letters_sent_to_addresses_that_are_to_be_his() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    for i in 0..5 {
        let to = json!({"email": format!("stranger{i}@example.com")});
        ann.put("/api/me/email", to).await.ok();
    }
    ann.put("/api/me/email", json!({"email": "stranger5@example.com"}))
        .await
        .refused(429, "too_many_attempts");
}

/// His mailbox is lost, or another's: who manages accounts hands him the link, and nothing goes to the address any more.
#[tokio::test]
async fn who_lost_his_mailbox_is_handed_the_link() {
    let app = shop().await;
    let bob = app.sign_up("bob@example.com").await;
    let id = bob.account().await;
    app.work().await;
    app.mails();
    let admin = app.admin().await.clone();
    let given = admin
        .post(
            &format!("/api/accounts/{id}/link"),
            json!({"in_hand": true}),
        )
        .await
        .ok();
    let secret = given["link"].as_str().unwrap().split_once('#').unwrap().1;
    app.work().await;
    assert!(app.mails().is_empty(), "nobody writes to the lost mailbox");
    app.later(MINUTE);
    app.anyone()
        .post("/api/auth/recover", json!({"email": "bob@example.com"}))
        .await
        .ok();
    app.work().await;
    assert!(app.mails().is_empty(), "whoever reads it now gets no link");
    let set = json!({"secret": secret, "password": "another long password"});
    app.anyone()
        .post("/api/auth/recover/complete", set)
        .await
        .ok();
    let bob = app
        .anyone()
        .signed_in("bob@example.com", "another long password")
        .await;
    // He gives an address he reads.
    bob.put("/api/me/email", json!({"email": "bob@elsewhere.example"}))
        .await
        .ok();
}

/// Who manages accounts does not shut out, open or let try again who holds more than he does.
#[tokio::test]
async fn who_manages_accounts_does_nothing_to_one_above_him() {
    let app = shop().await;
    let admin = app.admin().await.clone();
    admin
        .post(
            "/api/roles",
            json!({"name": "desk", "title": "Desk", "permissions": ["accounts.manage"]}),
        )
        .await
        .ok();
    let desk = app.person("desk").await;
    app.grant(&desk.account().await, "desk", None).await;
    let above = admin.account().await;
    for what in ["disable", "unlock", "link"] {
        let no = desk
            .post(&format!("/api/accounts/{above}/{what}"), json!({}))
            .await;
        assert_eq!(no.body["reason"], "holds_more", "{what}: {}", no.body);
    }
    // Nor makes his address, or his number, one that lets him in.
    for (what, to) in [
        ("username", json!({"username": "root"})),
        ("email", json!({"email": "desk@example.com"})),
        ("number", json!({"number": "+491511234567"})),
    ] {
        let no = desk.put(&format!("/api/accounts/{above}/{what}"), to).await;
        assert_eq!(no.body["reason"], "holds_more", "{what}: {}", no.body);
    }
    let ann = app.sign_up("ann@example.com").await.account().await;
    // Whom he gave an address while she held less: she holds more by the time it is opened.
    let hers = format!("/api/accounts/{ann}/email");
    desk.put(&hers, json!({"email": "desk@example.com"}))
        .await
        .ok();
    app.work().await;
    let secret = json!({"secret": app.link_to("desk@example.com")});
    app.grant(&ann, "administrator", None).await;
    let opens = async || {
        let anyone = app.anyone();
        anyone
            .post("/api/auth/email/complete", secret.clone())
            .await
    };
    opens().await.refused(422, "link_outgrown");
    app.revoke(&ann, "administrator").await;
    opens().await.ok();
    desk.post(&format!("/api/accounts/{ann}/disable"), json!({}))
        .await
        .ok();
}

/// An address typed wrong is put right by who manages accounts: it is no way back in before it is shown to be his, he and the address
/// before are told by whom, and what went to the wrong one opens nothing.
#[tokio::test]
async fn who_manages_accounts_puts_an_address_and_a_username_right() {
    let app = shop().await;
    let admin = app.admin().await.clone();
    let by = admin.get("/api/me").await.ok()["email"].clone();
    let by = by.as_str().unwrap();
    let bob = app.sign_up("bob@example.com").await;
    app.sign_up("ann@example.com").await;
    let at = format!("/api/accounts/{}", bob.account().await);
    app.work().await;
    app.mails();
    let recovers = async |email: &str| {
        app.later(MINUTE);
        let anyone = app.anyone();
        let asked = anyone.post("/api/auth/recover", json!({"email": email}));
        asked.await.ok();
        app.work().await;
        app.mails().len()
    };
    let email = async |to: &str| {
        let to = json!({"email": to});
        admin.put(&format!("{at}/email"), to).await
    };
    email("ann@example.com").await.refused(409, "login_taken");
    let seen = email("Bob@new.example").await.ok();
    assert_eq!(seen["email"], "bob@new.example");
    assert_eq!(seen["email_verified"], false);
    app.work().await;
    let mails = app.mails();
    let to = |address: &str| {
        let mut all = mails.iter().filter(|mail| mail.to == address);
        let one = all.next().unwrap().text.clone();
        assert!(all.next().is_none(), "{mails:?}");
        one
    };
    assert!(to("bob@example.com").starts_with(&format!("{by} ")));
    let letter = to("bob@new.example");
    let secret = letter
        .split_whitespace()
        .find_map(|word| word.split_once('#'));
    let secret = secret.unwrap().1;
    assert_eq!(recovers("bob@example.com").await, 0);
    assert_eq!(recovers("bob@new.example").await, 0);
    let opened = json!({"secret": secret});
    let anyone = app.anyone();
    anyone.post("/api/auth/email/complete", opened).await.ok();
    assert_eq!(recovers("bob@new.example").await, 1);

    let username = async |to: &str| {
        let to = json!({"username": to});
        admin.put(&format!("{at}/username"), to).await
    };
    username("bob@home").await.refused(422, "username_invalid");
    app.person("carl").await;
    username("carl").await.refused(409, "login_taken");
    username("bobb").await.ok();
    assert_eq!(username("bob").await.ok()["username"], "bob");
    app.anyone().signed_in("bob", PASSWORD).await;
    let no = json!({"login": "bobb", "password": PASSWORD});
    let anyone = app.anyone();
    anyone
        .post("/api/auth/login", no)
        .await
        .refused(401, "login_failed");

    // He is told of each, by whom; and it is known who did it to whom.
    app.work().await;
    let told = bob.get("/api/me/notices").await.ok();
    let told: Vec<_> = told["data"].as_array().unwrap().iter().collect();
    assert_eq!(told.len(), 3, "{told:?}");
    for one in told {
        assert!(
            one["text"].as_str().unwrap().starts_with(&format!("{by} ")),
            "{one}"
        );
    }
    let done = "SELECT count(*) FROM roka.audit WHERE account_id = $1 AND record_id = $2 AND outcome = 'done' AND action LIKE 'accounts.put_accounts_id_%'";
    let (by, whom): (uuid::Uuid, uuid::Uuid) = (
        admin.account().await.parse().unwrap(),
        bob.account().await.parse().unwrap(),
    );
    assert_eq!(app.sql::<i64>(done, &[&by, &whom]).await, [3]);
}

/// The first letter went to a stranger: by the one that goes to the right address he sets his password, and by the other nobody does.
#[tokio::test]
async fn who_never_came_in_sets_his_password_by_the_address_put_right() {
    let app = shop().await;
    let admin = app.admin().await.clone();
    let new = json!({"kind": "person", "username": "bob", "email": "bbo@example.com"});
    let bob = admin.post("/api/accounts", new).await.ok()["account"]["id"].clone();
    app.work().await;
    let strangers = app.link_to("bbo@example.com");
    let at = format!("/api/accounts/{}/email", bob.as_str().unwrap());
    let right = json!({"email": "bob@example.com"});
    admin.put(&at, right).await.ok();
    app.work().await;
    let his = app.link_to("bob@example.com");
    let sets = async |secret: &str| {
        let set = json!({"secret": secret, "password": PASSWORD});
        app.anyone().post("/api/auth/recover/complete", set).await
    };
    sets(&strangers).await.refused(422, "link_void");
    sets(&his).await.ok();
    let bob = app.anyone().signed_in("bob", PASSWORD).await;
    assert_eq!(bob.get("/api/me").await.ok()["email_verified"], true);
}

/// He was taken back out of the hands of who had his account while that one was still on his way in: he does not come in after all.
#[tokio::test(flavor = "multi_thread")]
async fn who_comes_in_while_the_account_is_recovered_is_not_in_afterwards() {
    let company = Company::start().await;
    let settings = Company::settings(&[(&company, &[])]);
    let mut settings: Vec<(&str, &str)> = settings
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    settings.push(("APP_REGISTRATION", "open"));
    let app = TestApp::start(shop::app(), &settings).await;
    let bob = app.sign_up("bob@example.com").await;
    let account: uuid::Uuid = bob.account().await.parse().unwrap();
    let laptop = Device::new("https://example.test");
    passkey(&bob, &laptop, "laptop").await;
    // Somebody is changing how he signs in: both ways in wait for it, and find that what they came by is gone.
    let changes = app.program.cx.write.get().await.unwrap();
    changes.batch_execute("BEGIN").await.unwrap();
    changes
        .execute(
            "SELECT pg_advisory_xact_lock(7202, hashtext($1::uuid::text))",
            &[&account],
        )
        .await
        .unwrap();
    let coming = {
        let (app, laptop) = (app.anyone(), laptop.clone());
        tokio::spawn(async move {
            let asked = app.post("/api/auth/passkey/begin", json!({})).await.ok();
            let answer = json!({"ceremony": asked["ceremony"], "credential": laptop.get(&asked["options"], None)});
            app.post("/api/auth/passkey", answer).await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!coming.is_finished(), "it did not wait");
    for table in ["passkey", "session"] {
        let sql = format!("DELETE FROM roka_accounts.{table} WHERE account_id = $1");
        changes.execute(&sql, &[&account]).await.unwrap();
    }
    changes.batch_execute("COMMIT").await.unwrap();
    coming.await.unwrap().refused(401, "login_failed");
    let left: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka_accounts.session WHERE account_id = $1",
            &[&account],
        )
        .await;
    assert_eq!(left, [0]);
    let _ = by_passkey(&app, &laptop, None).await;
}

/// What signing in answers is said as it is: a token for a device, nothing but a cookie for a browser.
#[tokio::test]
async fn the_description_says_what_signing_in_answers() {
    let app = shop().await;
    let all = app.program.server.describe("x", "1");
    for at in [
        "/api/auth/login",
        "/api/auth/text/login",
        "/api/auth/passkey",
        "/api/auth/confirm",
        "/api/auth/confirm/passkey",
    ] {
        let answers = &all["paths"][at]["post"]["responses"];
        assert!(answers["204"].is_object(), "{at} {answers}");
        assert!(answers["200"]["content"].is_object(), "{at} {answers}");
    }
    let made = &all["paths"]["/api/auth/register/complete"]["post"]["responses"]["201"];
    assert!(made["content"].is_object(), "{made}");
}

/// Kept by another cost than new ones: his password is worked out anew as he comes in, and is the same.
#[tokio::test]
async fn a_password_kept_by_another_cost_is_kept_anew_as_he_comes_in() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let account: uuid::Uuid = ann.account().await.parse().unwrap();
    let dear = roka::accounts::Cost {
        memory: 128,
        passes: 3,
    };
    let old = dear.hash(PASSWORD.to_owned()).await.unwrap();
    let db = app.program.cx.write.get().await.unwrap();
    db.execute(
        "UPDATE roka_accounts.account SET password = $2 WHERE id = $1",
        &[&account, &old],
    )
    .await
    .unwrap();
    drop(db);
    app.anyone().signed_in("ann@example.com", PASSWORD).await;
    let kept: Vec<String> = app
        .sql(
            "SELECT password FROM roka_accounts.account WHERE id = $1",
            &[&account],
        )
        .await;
    assert_ne!(kept[0], old);
    app.anyone().signed_in("ann@example.com", PASSWORD).await;
    // His session began before, and goes on: it is the same password.
    ann.get("/api/me").await.ok();
}

/// A browser drops a cookie that is too large, and he would come back to nothing: a way back so long is let go of.
#[tokio::test]
async fn a_long_way_back_does_not_keep_him_from_coming_in() {
    let company = Company::start().await;
    let settings = Company::settings(&[(&company, &[])]);
    let settings: Vec<(&str, &str)> = settings
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    let app = TestApp::start(shop::app(), &settings).await;
    for long in [10, 990, 3000] {
        let at = format!("/api/auth/with/firm/start?next=/{}", "x".repeat(long));
        let said = app.anyone().get(&at).await;
        let cookie = said.headers["set-cookie"].len();
        assert!(cookie < 4096, "{long}: {cookie}");
    }
}

/// He shows anew that it is he: what his pages asked just before is still answered, and nothing is changed by the former number.
#[tokio::test]
async fn a_session_that_was_renewed_a_moment_ago_may_still_look() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let before = ann.copied();
    ann.post("/api/auth/confirm", json!({"password": PASSWORD}))
        .await
        .ok();
    let me = ann.account().await;
    assert_eq!(before.get("/api/me").await.ok()["id"], json!(me));
    let no = before
        .put("/api/me/language", json!({"language": "zh"}))
        .await;
    no.refused(401, "not_signed_in");
    app.later(SignedDuration::from_secs(31));
    before.get("/api/me").await.refused(401, "not_signed_in");
    ann.get("/api/me").await.ok();
}

async fn by_mail() -> TestApp {
    TestApp::start(
        shop::app(),
        &[("APP_REGISTRATION", "open"), ("APP_MAIL_SIGN_IN", "on")],
    )
    .await
}

/// A link that went to his address lets him in, once, for a quarter of an hour; nobody learns by it who has an account.
#[tokio::test]
async fn a_link_in_his_mail_lets_him_in_once() {
    let app = by_mail().await;
    let anyone = app.anyone();
    assert_eq!(anyone.get("/api/auth/ways").await.ok()["mail"], true);
    app.sign_up("ann@example.com").await;
    app.later(MINUTE);
    app.mails();
    for email in ["ann@example.com", "nobody@example.com"] {
        let asked = anyone.post("/api/auth/mail", json!({"email": email})).await;
        asked.ok();
        let again = anyone.post("/api/auth/mail", json!({"email": email})).await;
        again.refused(429, "letter_just_sent");
    }
    app.work().await;
    let link = app.link_to("ann@example.com");
    let secret = json!({"secret": link});
    let whose = anyone.post("/api/auth/link", secret.clone()).await.ok();
    assert_eq!(whose, json!({"logins": ["ann@example.com"]}));
    // It sets no password.
    let set = json!({"secret": link, "password": "another long password"});
    let set = anyone.post("/api/auth/recover/complete", set).await;
    set.refused(422, "link_void");
    let ann = app.anyone();
    ann.post("/api/auth/mail/login", secret.clone()).await.ok();
    let me = ann.get("/api/me").await.ok();
    assert_eq!(me["email"], "ann@example.com");
    // Who reads his mail is not yet he.
    ann.put(
        "/api/me/password",
        json!({"password": "another long password"}),
    )
    .await
    .refused(401, "confirmation_required");
    let again = app.anyone().post("/api/auth/mail/login", secret).await;
    again.refused(422, "link_void");

    app.later(MINUTE);
    anyone
        .post("/api/auth/mail", json!({"email": "ann@example.com"}))
        .await
        .ok();
    app.work().await;
    let old = json!({"secret": app.link_to("ann@example.com")});
    app.later(SignedDuration::from_mins(16));
    let late = app.anyone().post("/api/auth/mail/login", old).await;
    late.refused(422, "link_void");
}

/// Who has a second factor is asked for it, and the link is still good then; too many wrong ones end it.
#[tokio::test]
async fn a_link_in_his_mail_is_not_his_second_factor() {
    let app = by_mail().await;
    let ann = app.sign_up("ann@example.com").await;
    let factor = ann.post("/api/me/factor", json!({})).await.ok();
    let secret = factor["secret"].as_str().unwrap();
    let code = json!({"code": crate::shop::code_of(&app, secret)});
    ann.post("/api/me/factor/verify", code).await.ok();
    let link = async || {
        app.later(MINUTE);
        app.mails();
        app.anyone()
            .post("/api/auth/mail", json!({"email": "ann@example.com"}))
            .await
            .ok();
        app.work().await;
        app.link_to("ann@example.com")
    };
    let come = async |link: &str, code: Option<&str>| {
        let shown = json!({"secret": link, "code": code, "device": "telephone"});
        app.anyone().post("/api/auth/mail/login", shown).await
    };
    let first = link().await;
    come(&first, None).await.refused(401, "code_required");
    come(&first, Some("000000"))
        .await
        .refused(401, "code_wrong");
    let code = crate::shop::code_of(&app, secret);
    let token = come(&first, Some(&code)).await.ok();
    assert!(token["token"].is_string());

    let second = link().await;
    for _ in 0..5 {
        come(&second, Some("000000"))
            .await
            .refused(401, "code_wrong");
    }
    app.later(MINUTE);
    let code = crate::shop::code_of(&app, secret);
    come(&second, Some(&code)).await.refused(422, "link_void");
}

#[tokio::test]
async fn a_link_to_come_in_by_goes_to_nobody_who_is_shut_out_and_only_where_it_is_on() {
    let off = shop().await;
    off.anyone()
        .post("/api/auth/mail", json!({"email": "ann@example.com"}))
        .await
        .refused(403, "mail_sign_in_off");
    let app = by_mail().await;
    let ann = app.sign_up("ann@example.com").await;
    let account = ann.account().await;
    app.later(MINUTE);
    app.mails();
    let ask = json!({"email": "ann@example.com"});
    app.anyone().post("/api/auth/mail", ask.clone()).await.ok();
    app.work().await;
    let link = json!({"secret": app.link_to("ann@example.com")});
    let shut = format!("/api/accounts/{account}/disable");
    app.admin().await.post(&shut, json!({})).await.ok();
    let come = app.anyone().post("/api/auth/mail/login", link).await;
    come.refused(422, "link_void");
    app.later(MINUTE);
    app.mails();
    app.anyone().post("/api/auth/mail", ask).await.ok();
    app.work().await;
    assert!(app.mails().is_empty());
}

/// A script of his own does what he may, or a part of it, and nothing that asks that it is he; it ends with his password.
#[tokio::test]
async fn a_key_he_gives_a_script_of_his_own() {
    let on = [("APP_REGISTRATION", "open"), ("APP_OWN_KEYS", "on")];
    let app = TestApp::start(shop::app(), &on).await;
    let (ann, _, product) = crate::shop::open_store(&app, "ann@example.com", 10).await;
    app.mails();
    let day = SignedDuration::from_hours(24);
    let give = async |name: &str, permissions: Value, days: i32| {
        let until = app.now() + day * days;
        let body = json!({"name": name, "until": until, "permissions": permissions});
        ann.post("/api/me/keys", body).await
    };
    // What a key may be held to is chosen from what he holds himself, with no right asked for; who gives roles sees all there are.
    let names = |seen: &Value| -> Vec<String> {
        let each = seen.as_array().unwrap().iter();
        each.map(|p| p["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let cleo = app.person("cleo").await;
    assert_eq!(cleo.get("/api/permissions").await.ok(), json!([]));
    app.grant(&cleo.account().await, "store_clerk", None).await;
    let hers = names(&cleo.get("/api/permissions").await.ok());
    let held = cleo.get("/api/me/permissions").await.ok();
    assert_eq!(hers, names(&held["permissions"]));
    assert!(!hers.is_empty() && !hers.contains(&"accounts.manage".to_owned()));
    let every = names(&ann.get("/api/permissions").await.ok());
    assert!(every.contains(&"accounts.manage".to_owned()));

    let whole = give("nightly", Value::Null, 30).await.ok();
    let part = give("orders", json!(["orders.ship"]), 30).await.ok();
    give("late", Value::Null, 400)
        .await
        .refused(422, "until_too_late");
    give("wrong", json!(["orders.shop"]), 30)
        .await
        .refused(422, "input_invalid");
    app.work().await;
    let told = app.mails();
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[0].text.contains("A key for a script was given out"));

    let by = |given: &Value| {
        let bearer = format!("Bearer {}", given["secret"].as_str().unwrap());
        app.anyone().with_header("authorization", &bearer)
    };
    let (whole_key, part_key) = (by(&whole), by(&part));
    let me = whole_key.get("/api/me").await.ok();
    assert_eq!(me["id"].as_str().unwrap(), ann.account().await);
    let to = format!("/api/products/{product}");
    let as_it_is = ann.get(&to).await.ok();
    let mut dearer =
        json!({"name": "Green tea", "price": as_it_is["price"], "stock": 10, "published": true});
    dearer["price"]["amount"] = json!(1300);
    whole_key.put(&to, dearer.clone()).await.ok();
    part_key.put(&to, dearer).await.refused(403, "not_allowed");

    // What asks that it is he is done by nobody who only has the key; nor does it make another, nor show by his password that it is he.
    let until = app.now() + day;
    let more = json!({"name": "more", "until": until});
    whole_key
        .post("/api/me/keys", more)
        .await
        .refused(401, "confirmation_required");
    whole_key
        .post("/api/auth/confirm", json!({"password": PASSWORD}))
        .await
        .refused(401, "not_signed_in");

    // What was done by it is his, and by which key.
    let account: uuid::Uuid = ann.account().await.parse().unwrap();
    let key: uuid::Uuid = whole["key"]["id"].as_str().unwrap().parse().unwrap();
    let by_it =
        "SELECT way FROM roka.audit WHERE account_id = $1 AND key_id = $2 AND outcome = 'done'";
    assert_eq!(
        app.sql::<String>(by_it, &[&account, &key]).await,
        ["person"]
    );

    let own = ann.get("/api/me/keys").await.ok();
    assert_eq!(own.as_array().unwrap().len(), 2);
    let sessions = ann.get("/api/me/sessions").await.ok();
    assert_eq!(sessions.as_array().unwrap().len(), 1, "{sessions}");
    ann.delete(&format!(
        "/api/me/keys/{}",
        part["key"]["id"].as_str().unwrap()
    ))
    .await
    .ok();
    part_key.get("/api/me").await.refused(401, "not_signed_in");
    whole_key.get("/api/me").await.ok();
    ann.put(
        "/api/me/password",
        json!({"password": "another long password"}),
    )
    .await
    .ok();
    whole_key.get("/api/me").await.refused(401, "not_signed_in");

    let off = shop().await;
    let bob = off.sign_up("bob@example.com").await;
    let body = json!({"name": "nightly", "until": off.now() + day});
    bob.post("/api/me/keys", body)
        .await
        .refused(403, "own_keys_off");
}

/// Whoever helps somebody sees what that one sees, for an hour, and changes nothing; both are written down, and the other is told.
#[tokio::test]
async fn somebody_looks_as_another_and_changes_nothing() {
    let app = shop().await;
    let (ann, _, product) = crate::shop::open_store(&app, "ann@example.com", 10).await;
    let his = ann.account().await;
    let admin = app.admin().await;
    let confirm = json!({"password": PASSWORD});
    admin.post("/api/auth/confirm", confirm.clone()).await.ok();
    let mine = admin.account().await;
    let look = format!("/api/accounts/{his}/look");
    let why = json!({"why": "She says her orders are gone"});
    // It is given by name; and nobody looks as himself.
    let bob = app.sign_up("bob@example.com").await;
    bob.post(&look, why.clone())
        .await
        .refused(403, "not_allowed");
    let himself = format!("/api/accounts/{mine}/look");
    admin
        .post(&himself, why.clone())
        .await
        .refused(422, "is_himself");
    assert_eq!(admin.get("/api/auth/look").await.ok(), Value::Null);

    let begun = admin.post(&look, why.clone()).await.ok();
    assert_eq!(begun["account_id"], json!(his));
    assert_eq!(admin.get("/api/auth/look").await.ok(), begun);
    assert_eq!(admin.get("/api/me").await.ok()["email"], "ann@example.com");
    for path in ["/api/me/permissions", "/api/stores", "/api/orders"] {
        let (hers, seen) = (ann.get(path).await, admin.get(path).await);
        assert_eq!(
            (hers.status, &hers.body),
            (seen.status, &seen.body),
            "{path}"
        );
    }
    // Not a thing is changed, what the looker may do himself included; nor is shown what she would have to confirm for.
    let to = format!("/api/products/{product}");
    for no in [
        admin.delete(&to).await,
        admin.post("/api/auth/confirm", confirm.clone()).await,
        admin
            .put(
                "/api/me/password",
                json!({"password": "another long password"}),
            )
            .await,
        admin.post(&himself, why.clone()).await,
    ] {
        no.refused(403, "not_allowed");
        assert_eq!(no.body["reason"], "only_looking", "{}", no.body);
    }
    ann.get(&to).await.ok();

    app.work().await;
    let told = ann.get("/api/me/notices").await.ok();
    let text = told["data"][0]["text"].as_str().unwrap();
    assert!(text.contains("She says her orders are gone"), "{told}");
    let (his, mine): (uuid::Uuid, uuid::Uuid) = (his.parse().unwrap(), mine.parse().unwrap());
    let both = "SELECT count(*) FROM roka.audit WHERE account_id = $1 AND acting_id = $2 AND outcome = 'refused'";
    assert_eq!(app.sql::<i64>(both, &[&his, &mine]).await, [4]);

    admin.post("/api/auth/look/end", json!({})).await.ok();
    assert_eq!(admin.account().await, mine.to_string());
    let over = admin.post("/api/auth/look/end", json!({})).await;
    over.refused(422, "not_looking");
    // By itself after an hour; and at once where the account is shut.
    admin.post("/api/auth/confirm", confirm.clone()).await.ok();
    admin.post(&look, why.clone()).await.ok();
    app.later(SignedDuration::from_mins(61));
    assert_eq!(admin.account().await, mine.to_string());
    admin.post("/api/auth/confirm", confirm.clone()).await.ok();
    admin.post(&look, why).await.ok();
    let other = app.anyone().signed_in("admin@example.test", PASSWORD).await;
    let shut = format!("/api/accounts/{his}/disable");
    other.post(&shut, json!({})).await.ok();
    assert_eq!(admin.account().await, mine.to_string());
}
