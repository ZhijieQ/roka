//! Signing in by a code sent to a telephone number (`APP_TEXT_SIGN_IN`): nobody learns whose a number is, a code is good once and
//! for a few tries, and whoever has only the number gets no further than somebody who is not sure to be he.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use roka::{core::Id, notices::Channel, prelude::*};
use roka_testing::{Answer, Client, PASSWORD, TestApp};

use crate::shop::code_of;

/// A service for texts that keeps what it was given.
#[derive(Default)]
struct Telephones(Mutex<Vec<(String, String)>>);

impl Channel for Telephones {
    fn name(&self) -> &'static str {
        "text"
    }
    fn reaches<'a>(&'a self, db: &'a Reader, to: Id<Account>) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            Ok(roka::accounts::number_of_account(db.context(), to)
                .await?
                .is_some())
        })
    }
    fn send(&self, _: &Tx, _: Id<Account>, _: &str, _: Option<&str>) -> Result<()> {
        Ok(())
    }
    fn texts(&self) -> bool {
        true
    }
    fn text(&self, tx: &Tx, number: &str, words: &Secret) -> Result<()> {
        assert!(!format!("{words:?}").contains(|c: char| c.is_ascii_digit()));
        let sent = (number.to_owned(), tx.context().reveal(words)?);
        self.0.lock().unwrap().push(sent);
        Ok(())
    }
}

impl Telephones {
    /// What came since it was last asked.
    fn take(&self) -> Vec<(String, String)> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

const BOB: &str = "+491511234567";
const NOBODY: &str = "+491517654321";

struct World {
    app: TestApp,
    telephones: Arc<Telephones>,
}

impl World {
    async fn start(more: &[(&str, &str)]) -> Self {
        let telephones = Arc::new(Telephones::default());
        let app = App::new("texts", "0.1.0").channel(telephones.clone());
        let settings = [
            &[("APP_TEXT_SIGN_IN", "+49"), ("APP_REGISTRATION", "open")],
            more,
        ];
        let app = TestApp::start(app, &settings.concat()).await;
        Self { app, telephones }
    }

    /// Asks for a code to sign in by.
    async fn asks(&self, number: &str) -> Answer {
        let asked = json!({"number": number});
        self.app.anyone().post("/api/auth/text", asked).await
    }

    /// The code that was sent to this number, and nothing else to anybody.
    async fn code(&self, number: &str) -> String {
        self.app.work().await;
        let sent = self.telephones.take();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, number);
        let (_, code) = sent[0].1.rsplit_once("\n@example.test #").unwrap();
        assert!(sent[0].1.starts_with(code), "{}", sent[0].1);
        code.to_owned()
    }

    /// Gives an account this number, as its owner does.
    async fn gives(&self, client: &Client, number: &str) -> Answer {
        let asked = client
            .put("/api/me/number", json!({"number": number}))
            .await;
        let id = asked.ok()["id"].clone();
        let shown = json!({"id": id, "sent": self.code(number).await});
        client.post("/api/me/number/verify", shown).await
    }

    /// Somebody who signs in by this number, with what else he shows.
    async fn comes(&self, number: &str, code: Option<&str>) -> (Client, Answer) {
        self.app.later(SignedDuration::from_mins(2));
        let id = self.asks(number).await.ok()["id"].clone();
        let sent = self.code(number).await;
        let client = self.app.anyone();
        let shown = json!({"id": id, "sent": sent, "code": code});
        let answer = client.post("/api/auth/text/login", shown).await;
        (client, answer)
    }
}

/// Another code than this one.
fn other(code: &str) -> &'static str {
    if code == "000000" { "000001" } else { "000000" }
}

#[tokio::test]
async fn a_code_signs_in_whose_number_it_is_and_shows_no_more_than_that_he_has_it() {
    let world = World::start(&[]).await;
    let bob = world.app.sign_up("bob@example.com").await;
    bob.put("/api/me/number", json!({"number": "0151 1234567"}))
        .await
        .refused(422, "number_invalid");
    bob.put("/api/me/number", json!({"number": "+1 212 5550100"}))
        .await
        .refused(422, "number_not_reached");
    let asked = json!({"number": "+49 (151) 123-4567"});
    let id = bob.put("/api/me/number", asked).await.ok()["id"].clone();
    let code = world.code(BOB).await;
    let wrong = json!({"id": id, "sent": other(&code)});
    bob.post("/api/me/number/verify", wrong)
        .await
        .refused(422, "code_wrong");
    assert_eq!(bob.get("/api/me").await.ok()["number"], Value::Null);
    let right = json!({"id": id, "sent": code});
    bob.post("/api/me/number/verify", right.clone()).await.ok();
    bob.post("/api/me/number/verify", right)
        .await
        .refused(422, "code_wrong");
    assert_eq!(bob.get("/api/me").await.ok()["number"], BOB);
    world.app.work().await;
    let mails = world.app.mails();
    assert!(mails.last().unwrap().subject.contains("telephone number"));
    // The same answer whether it is somebody's; only one is sent to.
    world.app.later(SignedDuration::from_mins(2));
    let (his, nobodys) = (world.asks(BOB).await, world.asks(NOBODY).await);
    assert_eq!((his.status, nobodys.status), (200, 200));
    let fields = |a: &Answer| {
        a.body
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(fields(&his), fields(&nobodys));
    let code = world.code(BOB).await;
    let come = async |id: &Value, sent: &str| {
        let client = world.app.anyone();
        let answer = client
            .post("/api/auth/text/login", json!({"id": id, "sent": sent}))
            .await;
        (client, answer)
    };
    let (_, answer) = come(&nobodys.body["id"], &code).await;
    answer.refused(401, "code_wrong");
    let (_, answer) = come(&his.body["id"], other(&code)).await;
    answer.refused(401, "code_wrong");
    let (client, answer) = come(&his.body["id"], &code).await;
    answer.ok();
    assert_eq!(client.get("/api/me").await.ok()["email"], "bob@example.com");
    // Once.
    let (_, answer) = come(&his.body["id"], &code).await;
    answer.refused(401, "code_wrong");
    // Whoever only has the number changes nothing about how he signs in, until he shows more.
    let another = json!({"number": NOBODY});
    client
        .put("/api/me/number", another.clone())
        .await
        .refused(401, "confirmation_required");
    client
        .put(
            "/api/me/password",
            json!({"password": "another horse battery"}),
        )
        .await
        .refused(401, "confirmation_required");
    client
        .post("/api/auth/confirm", json!({"password": PASSWORD}))
        .await
        .ok();
    world.app.later(SignedDuration::from_mins(2));
    client.put("/api/me/number", another).await.ok();
}

#[tokio::test]
async fn a_code_is_good_for_three_tries_and_five_minutes_and_a_number_gets_ten_a_day() {
    let world = World::start(&[]).await;
    let bob = world.app.sign_up("bob@example.com").await;
    world.gives(&bob, BOB).await.ok();
    world.app.work().await;
    world.telephones.take();
    let come = async |id: &Value, sent: &str| {
        let shown = json!({"id": id, "sent": sent});
        world.app.anyone().post("/api/auth/text/login", shown).await
    };
    world.app.later(SignedDuration::from_mins(2));
    let id = world.asks(BOB).await.ok()["id"].clone();
    let code = world.code(BOB).await;
    // One a minute, whosever it is.
    for number in [BOB, NOBODY] {
        world.asks(number).await;
        world.asks(number).await.refused(429, "too_many_attempts");
    }
    // Three wrong ones, and the right one is no good; another that was asked for is.
    world.app.later(SignedDuration::from_mins(2));
    let second = world.asks(BOB).await.ok()["id"].clone();
    let last = world.code(BOB).await;
    for _ in 0..3 {
        come(&second, other(&last)).await.refused(401, "code_wrong");
    }
    come(&second, &last).await.refused(401, "code_wrong");
    come(&id, &code).await.ok();
    world.app.later(SignedDuration::from_mins(2));
    let id = world.asks(BOB).await.ok()["id"].clone();
    let code = world.code(BOB).await;
    world.app.later(SignedDuration::from_mins(6));
    come(&id, &code).await.refused(401, "code_wrong");
    // Ten a day, for one that is nobody's as for his.
    for number in [BOB, NOBODY] {
        let mut asked = 0;
        while world.asks(number).await.status == 200 {
            asked += 1;
            world.app.later(SignedDuration::from_mins(2));
        }
        assert!(asked <= 9, "{asked}");
        world.asks(number).await.refused(429, "too_many_attempts");
    }
    let counted: Vec<i64> = world
        .app
        .sql(
            "SELECT count(*) FROM roka_accounts.text_code GROUP BY number",
            &[],
        )
        .await;
    assert_eq!(counted, [10, 10]);
    // Who manages accounts lets him try again.
    let account = bob.account().await;
    let admin = world.app.admin().await;
    let waits = async || {
        let seen = admin.get(&format!("/api/accounts/{account}")).await.ok();
        seen["waits"].clone()
    };
    assert_eq!(waits().await, true);
    let unlock = format!("/api/accounts/{account}/unlock");
    admin.post(&unlock, json!({})).await.ok();
    assert_eq!(waits().await, false);
    world.asks(BOB).await.ok();
}

#[tokio::test]
async fn no_more_go_out_in_a_day_than_the_deployment_has_it() {
    let world = World::start(&[("APP_TEXTS_A_DAY", "2")]).await;
    let bob = world.app.sign_up("bob@example.com").await;
    world.gives(&bob, BOB).await.ok();
    let (_, answer) = world.comes(BOB, None).await;
    answer.ok();
    world.app.later(SignedDuration::from_mins(2));
    world.asks(BOB).await.ok();
    world.app.work().await;
    assert_eq!(world.telephones.take(), []);
    world.app.later(SignedDuration::from_hours(25));
    let (_, answer) = world.comes(BOB, None).await;
    answer.ok();
}

#[tokio::test]
async fn it_is_never_the_second_factor() {
    let world = World::start(&[("APP_SECOND_FACTOR", "required")]).await;
    let bob = world.app.sign_up("bob@example.com").await;
    let secret = bob.post("/api/me/factor", json!({})).await.ok()["secret"].clone();
    let secret = secret.as_str().unwrap();
    let code = json!({"code": code_of(&world.app, secret)});
    bob.post("/api/me/factor/verify", code).await.ok();
    world.gives(&bob, BOB).await.ok();
    world.app.later(SignedDuration::from_mins(2));
    let id = world.asks(BOB).await.ok()["id"].clone();
    let sent = world.code(BOB).await;
    let come = async |code: Option<&str>| {
        let client = world.app.anyone();
        let shown = json!({"id": id, "sent": sent, "code": code});
        let answer = client.post("/api/auth/text/login", shown).await;
        (client, answer)
    };
    come(None).await.1.refused(401, "code_required");
    come(Some(&sent)).await.1.refused(401, "code_wrong");
    let (client, answer) = come(Some(&code_of(&world.app, secret))).await;
    answer.ok();
    // Both shown: it is he.
    world.app.later(SignedDuration::from_mins(2));
    client
        .put("/api/me/number", json!({"number": NOBODY}))
        .await
        .ok();
    // Who has none is no further by a code than by a password alone.
    let eve = world.app.sign_up("eve@example.com").await;
    world.telephones.take();
    eve.put("/api/me/number", json!({"number": BOB}))
        .await
        .refused(403, "second_factor_missing");
}

#[tokio::test]
async fn a_number_goes_to_whoever_shows_it_is_his_and_away_with_what_a_lost_telephone_takes() {
    let world = World::start(&[]).await;
    let bob = world.app.sign_up("bob@example.com").await;
    let ann = world.app.sign_up("ann@example.com").await;
    world.gives(&bob, BOB).await.ok();
    world.app.later(SignedDuration::from_mins(2));
    let before = world.asks(BOB).await.ok()["id"].clone();
    let code = world.code(BOB).await;
    world.app.later(SignedDuration::from_mins(2));
    // The number is given to somebody else by the telephone company.
    world.gives(&ann, BOB).await.ok();
    assert_eq!(bob.get("/api/me").await.ok()["number"], Value::Null);
    world.app.work().await;
    let told = world.app.mails();
    assert!(
        told.iter()
            .any(|m| m.to == "bob@example.com" && m.subject.contains("no more"))
    );
    let shown = json!({"id": before, "sent": code});
    world
        .app
        .anyone()
        .post("/api/auth/text/login", shown)
        .await
        .refused(401, "code_wrong");
    let (client, answer) = world.comes(BOB, None).await;
    answer.ok();
    assert_eq!(client.get("/api/me").await.ok()["email"], "ann@example.com");
    // Another number: the one before is told, and who came by it is out.
    world.app.later(SignedDuration::from_mins(2));
    world.gives(&ann, NOBODY).await.ok();
    client.get("/api/me").await.refused(401, "not_signed_in");
    let told = world.telephones.take();
    assert_eq!(told.len(), 1);
    assert!(
        told[0].0 == BOB && told[0].1.contains("no more"),
        "{told:?}"
    );
    let known = ann.post("/api/me/known", json!({})).await.ok();
    assert_eq!(known["known"]["account"]["numbers"][0]["value"], NOBODY);
    // A link of who manages accounts is for a telephone that is lost.
    let account = ann.account().await;
    let admin = world.app.admin().await;
    let seen = admin.get("/api/accounts?search=%2B49151").await.ok();
    assert_eq!(seen["data"][0]["id"], account.as_str());
    let link = format!("/api/accounts/{account}/link");
    admin.post(&link, json!({})).await.ok();
    world.app.work().await;
    let secret = world.app.link_to("ann@example.com");
    let new = json!({"secret": secret, "password": PASSWORD});
    world
        .app
        .anyone()
        .post("/api/auth/recover/complete", new)
        .await
        .ok();
    assert_eq!(
        admin.get(&format!("/api/accounts/{account}")).await.ok()["number"],
        Value::Null
    );
    // Taken off by himself, and gone with the account.
    world.app.later(SignedDuration::from_mins(2));
    let bob = world
        .app
        .anyone()
        .signed_in("bob@example.com", PASSWORD)
        .await;
    world.gives(&bob, BOB).await.ok();
    bob.delete("/api/me/number").await.ok();
    bob.delete("/api/me/number").await.refused(404, "no_number");
    assert_eq!(world.telephones.take().len(), 1);
    world.app.later(SignedDuration::from_mins(2));
    world.gives(&bob, BOB).await.ok();
    bob.post("/api/me/close", json!({})).await.ok();
    let left: Vec<i64> = world
        .app
        .sql(
            "SELECT (SELECT count(*) FROM roka_accounts.number) + (SELECT count(*) FROM roka_accounts.text_code WHERE number = $1)",
            &[&BOB],
        )
        .await;
    assert_eq!(left, [0]);
}

#[tokio::test]
async fn it_is_off_until_the_deployment_has_it() {
    let telephones: Arc<Telephones> = Arc::default();
    let app = App::new("texts", "0.1.0").channel(telephones);
    let app = TestApp::start(app, &[]).await;
    let anyone = app.anyone();
    assert_eq!(anyone.get("/api/auth/ways").await.ok()["text"], false);
    anyone
        .post("/api/auth/text", json!({"number": BOB}))
        .await
        .refused(403, "text_sign_in_off");
    let on = World::start(&[]).await;
    let ways = on.app.anyone().get("/api/auth/ways").await;
    assert_eq!(ways.ok()["text"], true);
}

#[tokio::test]
#[should_panic(expected = "no channel that sends texts to a number")]
async fn it_does_not_start_where_nothing_reaches_a_number() {
    TestApp::start(App::new("texts", "0.1.0"), &[("APP_TEXT_SIGN_IN", "+")]).await;
}

/// A number that is put right signs nobody in before he has shown that it is his; who came in by the one before is out.
#[tokio::test]
async fn a_number_put_right_by_another_signs_in_once_it_is_shown_to_be_his() {
    let world = World::start(&[]).await;
    let (bob, ann) = (
        world.app.sign_up("bob@example.com").await,
        world.app.sign_up("ann@example.com").await,
    );
    world.gives(&bob, BOB).await.ok();
    let (came, answer) = world.comes(BOB, None).await;
    answer.ok();
    let admin = world.app.admin().await.clone();
    let puts = async |whose: &Client, number: &str| {
        let at = format!("/api/accounts/{}/number", whose.account().await);
        admin.put(&at, json!({"number": number})).await
    };
    puts(&ann, BOB).await.refused(409, "login_taken");
    let at = format!("/api/accounts/{}", bob.account().await);
    let seen = puts(&bob, NOBODY).await.ok();
    assert_eq!(
        (&seen["number"], &seen["number_verified"]),
        (&json!(NOBODY), &json!(false))
    );
    came.get("/api/me").await.refused(401, "not_signed_in");
    // The one before is told, and neither signs in.
    world.app.work().await;
    let sent = world.telephones.take();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, BOB);
    world.app.later(SignedDuration::from_mins(2));
    for number in [BOB, NOBODY] {
        world.asks(number).await.ok();
        world.app.work().await;
        assert!(world.telephones.take().is_empty(), "{number}");
    }
    let bob = world
        .app
        .anyone()
        .signed_in("bob@example.com", PASSWORD)
        .await;
    world.app.later(SignedDuration::from_mins(2));
    world.gives(&bob, NOBODY).await.ok();
    assert_eq!(admin.get(&at).await.ok()["number_verified"], true);
    let (_, answer) = world.comes(NOBODY, None).await;
    answer.ok();
}
