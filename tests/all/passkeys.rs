//! Tries at the routes of passkeys, as whoever would get in would.

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use roka_testing::{Answer, Client, Device, PASSWORD, SignedDuration, TestApp, Value, json};

use crate::shop::{by_passkey, passkey};

const OPEN: [(&str, &str); 1] = [("APP_REGISTRATION", "open")];
const HERE: &str = "https://example.test";
const IN: &str = "/api/auth/passkey";
const ANEW: &str = "/api/auth/confirm/passkey";
const NEW: &str = "/api/me/passkeys";

async fn asked(client: &Client, what: &str) -> Value {
    client
        .post(&format!("{what}/begin"), json!({"name": "x"}))
        .await
        .ok()
}
fn body(ceremony: &Value, credential: Value) -> Value {
    json!({"ceremony": ceremony["ceremony"], "credential": credential})
}
async fn system() -> TestApp {
    TestApp::start(shop::app(), &OPEN).await
}

/// Turned off where people had them: none is added, those there are open nothing and count for nothing.
#[tokio::test]
async fn where_they_are_off_one_he_had_opens_nothing() {
    let app = TestApp::start(shop::app(), &[OPEN[0], ("APP_PASSKEYS", "off")]).await;
    let bob = app.sign_up("bob@example.com").await;
    let sql = "INSERT INTO roka_accounts.passkey (id, account_id, name, key_id, public, counter, copies, reached, created_at)
        SELECT id, id, 'laptop', '\\x01', '\\x01', 0, false, '{}', now() FROM roka_accounts.account RETURNING name";
    assert_eq!(app.sql::<String>(sql, &[]).await.last().unwrap(), "laptop");
    for what in [IN, NEW, ANEW] {
        bob.post(&format!("{what}/begin"), json!({"name": "x"}))
            .await
            .refused(503, "passkeys_unavailable");
    }
    let ways = bob.get("/api/auth/ways").await.ok();
    assert_eq!(ways["passkeys"], false);
    assert_eq!(bob.get("/api/me").await.ok()["has_second_factor"], false);
}

/// What was asked for one thing is none for another, whichever two they are.
#[tokio::test]
async fn an_answer_to_one_question_is_none_to_another() {
    let app = system().await;
    let bob = app.sign_up("bob@example.com").await;
    let laptop = Device::new(HERE);
    passkey(&bob, &laptop, "laptop").await;
    for from in [IN, ANEW, NEW] {
        for to in [IN, ANEW, NEW] {
            if from == to {
                continue;
            }
            let options = asked(&bob, from).await;
            let credential = if to == NEW {
                Device::new(HERE).create(&json!({"publicKey": {"challenge": options["options"]["publicKey"]["challenge"], "user": {"id": B64.encode([1; 16])}}}))
            } else {
                laptop.get(&options["options"], None)
            };
            bob.post(to, body(&options, credential))
                .await
                .refused(422, "passkey_not_asked");
        }
    }
}

/// Another's question, a changed one, an old one, none.
#[tokio::test]
async fn only_what_was_asked_of_him_a_short_while_ago() {
    let app = system().await;
    let (bob, ann) = (
        app.sign_up("bob@example.com").await,
        app.sign_up("ann@example.com").await,
    );
    let (his, hers) = (Device::new(HERE), Device::new(HERE));
    passkey(&bob, &his, "laptop").await;
    passkey(&ann, &hers, "laptop").await;
    // Ann finishes what Bob began, with a key of hers; and shows by Bob's question that she is Ann.
    let options = asked(&bob, NEW).await;
    ann.post(
        NEW,
        body(&options, Device::new(HERE).create(&options["options"])),
    )
    .await
    .refused(422, "passkey_not_asked");
    let options = asked(&bob, ANEW).await;
    ann.post(ANEW, body(&options, hers.get(&options["options"], None)))
        .await
        .refused(422, "passkey_not_asked");
    // One byte of it another, anywhere.
    let options = asked(&bob, IN).await;
    let sealed = B64.decode(options["ceremony"].as_str().unwrap()).unwrap();
    for at in [0, 1, 3, 10, 20, sealed.len() / 2, sealed.len() - 1] {
        let mut other = sealed.clone();
        other[at] ^= 1;
        let sent = json!({"ceremony": B64.encode(other), "credential": his.get(&options["options"], None)});
        app.anyone()
            .post(IN, sent)
            .await
            .refused(422, "passkey_not_asked");
    }
    for none in ["AA", "!", "null"] {
        let sent = json!({"ceremony": none, "credential": his.get(&options["options"], None)});
        app.anyone()
            .post(IN, sent)
            .await
            .refused(422, "passkey_not_asked");
    }
    // Six minutes.
    let options = asked(&bob, IN).await;
    app.later(SignedDuration::from_mins(6));
    app.anyone()
        .post(IN, body(&options, his.get(&options["options"], None)))
        .await
        .refused(422, "passkey_not_asked");
}

/// The same answer sent many times at once lets one in.
#[tokio::test]
async fn at_once_it_is_good_once() {
    let app = system().await;
    let bob = app.sign_up("bob@example.com").await;
    let laptop = Device::new(HERE);
    passkey(&bob, &laptop, "laptop").await;
    for to in [IN, ANEW] {
        let options = asked(&bob, to).await;
        let sent = body(&options, laptop.get(&options["options"], None));
        let who = || if to == IN { app.anyone() } else { bob.copied() };
        let all = futures_util::future::join_all((0..6).map(|_| {
            let (one, sent) = (who(), sent.clone());
            async move { one.post(to, sent).await.status }
        }))
        .await;
        assert_eq!(all.iter().filter(|s| **s < 300).count(), 1, "{to}: {all:?}");
        if to == IN {
            assert!(all.iter().all(|s| *s < 300 || *s == 422), "{all:?}");
        }
    }
}

/// Whose it is: his alone, whatever it says.
#[tokio::test]
async fn a_key_is_of_one_account() {
    let app = system().await;
    let (bob, ann) = (
        app.sign_up("bob@example.com").await,
        app.sign_up("ann@example.com").await,
    );
    let his = Device::new(HERE);
    let options = asked(&bob, NEW).await;
    let created = his.create(&options["options"]);
    let made = bob.post(NEW, body(&options, created.clone())).await.ok();
    // Ann knows its id and its public key, and says it is hers: nothing shows that she has the private one.
    let as_hers = |options: &Value| {
        let mut credential = created.clone();
        let mut client: Value = serde_json::from_slice(
            &B64.decode(created["response"]["clientDataJSON"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        client["challenge"] = options["options"]["publicKey"]["challenge"].clone();
        credential["response"]["clientDataJSON"] = json!(B64.encode(client.to_string()));
        body(options, credential)
    };
    let options = asked(&ann, NEW).await;
    let done = ann.post(NEW, as_hers(&options)).await;
    assert!(matches!(done.status, 409 | 422), "{}", done.body);
    // Bob does without it; it is still on his device. Now she gets it.
    let id = made["id"].as_str().unwrap();
    bob.delete(&format!("{NEW}/{id}")).await.ok();
    let options = asked(&ann, NEW).await;
    ann.post(NEW, as_hers(&options)).await.ok();
    // He is not let into her account by it unawares.
    let (_, _, done) = by_passkey(&app, &his, None).await;
    done.refused(401, "login_failed");
    // Without saying whose it is nobody comes in.
    let ann_id = B64.encode([0; 16]);
    for user in [json!(null), json!(""), json!(ann_id)] {
        let options = asked(&app.anyone(), IN).await;
        let mut credential = his.get(&options["options"], None);
        credential["response"]["userHandle"] = user;
        app.anyone()
            .post(IN, body(&options, credential))
            .await
            .refused(401, "login_failed");
    }
}

/// The page has words for `passkey_there_already`, and the guide says it is answered.
#[tokio::test]
async fn a_key_that_is_there_already_is_called_so() {
    let app = system().await;
    let bob = app.sign_up("bob@example.com").await;
    let laptop = Device::new(HERE);
    let options = asked(&bob, NEW).await;
    let created = laptop.create(&options["options"]);
    bob.post(NEW, body(&options, created.clone())).await.ok();
    let options = asked(&bob, NEW).await;
    let mut again = created.clone();
    let mut client: Value = serde_json::from_slice(
        &B64.decode(created["response"]["clientDataJSON"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    client["challenge"] = options["options"]["publicKey"]["challenge"].clone();
    again["response"]["clientDataJSON"] = json!(B64.encode(client.to_string()));
    bob.post(NEW, body(&options, again))
        .await
        .refused(422, "passkey_there_already");
}

/// Who is shut out, gone, or has done without it.
#[tokio::test]
async fn shut_closed_and_removed() {
    let app = system().await;
    let admin = app.admin().await;
    let bob = app.sign_up("bob@example.com").await;
    let laptop = Device::new(HERE);
    passkey(&bob, &laptop, "laptop").await;
    let id = bob.account().await;
    let open = asked(&app.anyone(), IN).await;
    let ready = body(&open, laptop.get(&open["options"], None));
    admin
        .post(&format!("/api/accounts/{id}/disable"), json!({}))
        .await;
    app.anyone()
        .post(IN, ready)
        .await
        .refused(401, "login_failed");
    admin
        .post(&format!("/api/accounts/{id}/enable"), json!({}))
        .await;
    let (again, _, done) = by_passkey(&app, &laptop, None).await;
    done.ok();
    again.post("/api/me/close", json!({})).await;
    let (_, _, done) = by_passkey(&app, &laptop, None).await;
    done.refused(401, "login_failed");
    let left: Vec<i64> = app
        .sql("SELECT count(*) FROM roka_accounts.passkey", &[])
        .await;
    assert_eq!(left, [0]);
}

/// What was refused of an account, latest first: the codes.
async fn refused_of(app: &TestApp, account: &str) -> Vec<Vec<String>> {
    let sql = "SELECT codes FROM roka.audit WHERE outcome = 'refused' AND account_id::text = $1 ORDER BY id DESC";
    app.sql(sql, &[&account]).await
}

/// A key that signs wrongly, or whose counter goes back, for an account that is known: somebody can see that afterwards, as with a
/// wrong password; and of one that may have been copied he is told himself, once a day.
#[tokio::test]
async fn a_try_that_fails_can_be_seen_afterwards() {
    let app = system().await;
    let bob = app.sign_up("bob@example.com").await;
    let id = bob.account().await;
    let laptop = Device::new(HERE);
    passkey(&bob, &laptop, "laptop").await;
    app.work().await;
    let letters = || {
        let all = app
            .mails()
            .into_iter()
            .filter(|mail| mail.subject.contains("copy of your passkey laptop"));
        all.count()
    };
    for (n, to) in [IN, ANEW, IN].into_iter().enumerate() {
        let options = asked(&bob, to).await;
        let first = laptop.get(&options["options"], None);
        by_passkey(&app, &laptop, None).await.2.ok();
        // Its counter goes back, as a copy's does.
        let who = if to == IN { app.anyone() } else { bob.clone() };
        who.post(to, body(&options, first))
            .await
            .refused(401, "login_failed");
        let all = refused_of(&app, &id).await;
        assert_eq!(all.len(), n + 1, "{to}: {all:?}");
        assert_eq!(all[0], ["login_failed", "passkey_copied"]);
        app.work().await;
        assert_eq!(letters(), usize::from(n == 0), "once a day");
    }
    // A day later once more.
    app.later(SignedDuration::from_hours(24));
    let bob = app.anyone().signed_in("bob@example.com", PASSWORD).await;
    let options = asked(&bob, IN).await;
    let first = laptop.get(&options["options"], None);
    by_passkey(&app, &laptop, None).await.2.ok();
    bob.post(IN, body(&options, first))
        .await
        .refused(401, "login_failed");
    app.work().await;
    assert_eq!(letters(), 1);

    // Signed by none: that says nothing of his key, and he is told nothing.
    let options = asked(&bob, IN).await;
    let mut by_none = laptop.get(&options["options"], None);
    by_none["response"]["signature"] = json!("AAAA");
    app.anyone()
        .post(IN, body(&options, by_none.clone()))
        .await
        .refused(401, "login_failed");
    let all = refused_of(&app, &id).await;
    assert_eq!(
        (all.len(), &all[0][..]),
        (5, &["login_failed".to_owned()][..])
    );
    // Of a key nobody has nothing is written down, or anybody could fill the audit.
    (by_none["id"], by_none["rawId"]) = (json!("AAAA"), json!("AAAA"));
    app.anyone()
        .post(IN, body(&options, by_none))
        .await
        .refused(401, "login_failed");
    assert_eq!(refused_of(&app, &id).await.len(), 5);
}

/// What goes wrong says no more than that.
#[tokio::test]
async fn all_that_fail_look_the_same() {
    let app = system().await;
    let bob = app.sign_up("bob@example.com").await;
    let laptop = Device::new(HERE);
    passkey(&bob, &laptop, "laptop").await;
    let look = |a: Answer| {
        (
            a.status,
            a.body["code"].clone(),
            a.body
                .as_object()
                .map(|o| o.keys().cloned().collect::<Vec<_>>()),
        )
    };
    let mut seen = Vec::new();
    for case in 0..5 {
        let options = asked(&app.anyone(), IN).await;
        let mut c = laptop.get(&options["options"], None);
        match case {
            0 => (c["id"], c["rawId"]) = (json!("AAAA"), json!("AAAA")),
            1 => c["response"]["userHandle"] = json!(B64.encode([7; 16])),
            2 => c["response"]["signature"] = json!("AAAA"),
            3 => c["response"]["authenticatorData"] = json!("AAAA"),
            _ => c = json!({}),
        }
        seen.push(look(app.anyone().post(IN, body(&options, c)).await));
    }
    assert!(seen.windows(2).all(|two| two[0] == two[1]), "{seen:?}");
}

/// A credential of any shape breaks nothing.
#[tokio::test]
async fn any_shape_of_an_answer() {
    let app = system().await;
    let bob = app.sign_up("bob@example.com").await;
    let deep = (0..100).fold(json!(1), |v, _| json!([v]));
    let wide = Value::Array(vec![json!([]); 30_000]);
    for (to, who) in [(IN, app.anyone()), (NEW, bob.clone())] {
        for c in [
            json!(null),
            json!(1),
            json!([]),
            deep.clone(),
            wide.clone(),
            json!({"id": deep, "rawId": wide}),
        ] {
            let options = asked(&who, to).await;
            let done = who.post(to, body(&options, c)).await;
            assert!(matches!(done.status, 400..500), "{to}: {}", done.status);
        }
    }
    let long = app
        .anyone()
        .post(
            IN,
            json!({"ceremony": "A".repeat(200_000), "credential": {}}),
        )
        .await;
    assert!(matches!(long.status, 400..500), "{}", long.status);
}

/// What is asked where he is signed in is answered there; a wrong answer leaves the question open, a right one ends it.
#[tokio::test]
async fn what_is_asked_in_one_place_is_not_answered_in_another() {
    let app = system().await;
    let bob = app.sign_up("bob@example.com").await;
    let laptop = Device::new(HERE);
    passkey(&bob, &laptop, "laptop").await;
    let elsewhere = app.anyone().signed_in("bob@example.com", PASSWORD).await;
    let options = asked(&elsewhere, ANEW).await;
    let sent = body(&options, laptop.get(&options["options"], None));
    bob.post(ANEW, sent.clone())
        .await
        .refused(422, "passkey_not_asked");
    elsewhere.post(ANEW, sent).await.ok();
    let options = asked(&elsewhere, NEW).await;
    let sent = body(&options, Device::new(HERE).create(&options["options"]));
    bob.post(NEW, sent.clone())
        .await
        .refused(422, "passkey_not_asked");
    elsewhere.post(NEW, sent).await.ok();

    let options = asked(&app.anyone(), IN).await;
    let good = laptop.get(&options["options"], None);
    let mut bad = good.clone();
    bad["response"]["signature"] = json!("AAAA");
    app.anyone()
        .post(IN, body(&options, bad))
        .await
        .refused(401, "login_failed");
    app.anyone()
        .post(IN, body(&options, good.clone()))
        .await
        .ok();
    app.anyone()
        .post(IN, body(&options, good))
        .await
        .refused(422, "passkey_not_asked");
}

/// So many and no more, whichever way he gets there.
#[tokio::test]
async fn an_account_has_only_so_many() {
    let app = system().await;
    let bob = app.sign_up("bob@example.com").await;
    for _ in 0..9 {
        passkey(&bob, &Device::new(HERE), "one more").await;
    }
    let (one, other) = (asked(&bob, NEW).await, asked(&bob, NEW).await);
    let sent = |options: &Value| body(options, Device::new(HERE).create(&options["options"]));
    let made = bob.post(NEW, sent(&one)).await.ok();
    bob.post(NEW, sent(&other))
        .await
        .refused(422, "too_many_passkeys");
    bob.post(&format!("{NEW}/begin"), json!({"name": "x"}))
        .await
        .refused(422, "too_many_passkeys");
    bob.delete(&format!("{NEW}/{}", made["id"].as_str().unwrap()))
        .await
        .ok();
    bob.post(NEW, sent(&other)).await.ok();
}

/// A password that was changed shuts no passkey out: the letter says how many there are, and where he sees them.
#[tokio::test]
async fn the_letter_of_a_new_password_says_what_else_opens_the_account() {
    let app = system().await;
    let bob = app.sign_up("bob@example.com").await;
    let last = async || {
        app.work().await;
        app.mails().pop().unwrap().text
    };
    bob.put(
        "/api/me/password",
        json!({"password": "another long one of his"}),
    )
    .await
    .ok();
    assert!(!last().await.contains("asskeys"));
    passkey(&bob, &Device::new(HERE), "laptop").await;
    passkey(&bob, &Device::new(HERE), "telephone").await;
    app.later(SignedDuration::from_mins(2));
    app.anyone()
        .post("/api/auth/recover", json!({"email": "bob@example.com"}))
        .await
        .ok();
    app.work().await;
    let secret = app.link_to("bob@example.com");
    app.anyone()
        .post(
            "/api/auth/recover/complete",
            json!({"secret": secret, "password": "a third long one of his"}),
        )
        .await
        .ok();
    let said = last().await;
    assert!(
        said.contains("without it: 2.") && said.contains(HERE),
        "{said}"
    );
}
