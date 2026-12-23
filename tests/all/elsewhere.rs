//! Signing in where somebody else knows who he is: the login of a company, Google's, one with a way of its own; several at once, and
//! being tied to them.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::{collections::BTreeMap, sync::Arc};

use futures_util::future::BoxFuture;
use roka::accounts::{Elsewhere, Going, Vouches, Who};
use roka_testing::{Client, Company, PASSWORD, SignedDuration, TestApp, Value, json};

/// The shop where everybody may sign up and these vouch for people, with more settings for each of them.
pub(crate) async fn open_with(all: &[(&Company, &[(&str, &str)])]) -> TestApp {
    let mut settings = Company::settings(all);
    settings.push(("APP_REGISTRATION".to_owned(), "open".to_owned()));
    let settings: Vec<(&str, &str)> = settings
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    TestApp::start(shop::app(), &settings).await
}

/// Those he is tied to, by name.
async fn tied(who: &Client) -> Vec<String> {
    let all = who.get("/api/me/logins").await.ok();
    let all = all.as_array().unwrap().iter();
    let tied = all.filter(|one| !one["since"].is_null());
    tied.map(|one| one["name"].as_str().unwrap().to_owned())
        .collect()
}

/// Ties him to one from his account, as the page does; gives where he is sent at the end.
async fn tie(who: &Client, to: &Company, subject: &str) -> String {
    let go = who
        .post(&format!("/api/me/logins/{}", to.name), json!({}))
        .await
        .ok();
    let go = format!("{}&next=/account", go["go"].as_str().unwrap());
    to.take(who, subject, "another@example.com", &go).await
}

#[tokio::test]
async fn the_one_login_of_a_company_counts_by_the_number_it_gives() {
    let company = roka_testing::Company::start().await;
    let app = open_with(&[(&company, &[("TRUST_ADDRESS", "yes")])]).await;
    let ann = app.sign_up("ann@example.com").await;
    let ann_id = ann.account().await;
    // The first time by the address that is hers here, and to where she wanted to go.
    let browser = app.anyone();
    let to = company
        .sign_in(&browser, "1", "Ann@example.com", "?next=/orders")
        .await;
    assert_eq!(to, "/orders");
    assert_eq!(browser.account().await, ann_id);
    // From then on by her number there: another with her address is not she, and she is she by another address.
    let other = app.anyone();
    let to = company.sign_in(&other, "2", "ann@example.com", "").await;
    assert_eq!(to, "/?login=not_known_here");
    other.get("/api/me").await.refused(401, "not_signed_in");
    // Somebody new where everybody may sign up gets an account, and goes only where this site is.
    let bob = app.anyone();
    let to = company
        .sign_in(&bob, "3", "bob@example.com", "?next=//evil.example")
        .await;
    assert_eq!(to, "/");
    assert_ne!(bob.account().await, ann_id);
    let again = app.anyone();
    company
        .sign_in(&again, "1", "new.name@example.com", "")
        .await;
    assert_eq!(again.account().await, ann_id);
    // An answer nobody asked for leads nowhere.
    let stray = app
        .anyone()
        .get("/api/auth/with/firm/callback?code=c&state=s")
        .await;
    assert_eq!(stray.headers.get("location").unwrap(), "/?login=login_over");
}

/// Customers sign up, staff come by the company's login: who is not here already gets no account from it, nor one who was shut.
#[tokio::test]
async fn the_company_login_lets_in_only_those_who_are_here_where_newcomers_are_refused() {
    let company = roka_testing::Company::start().await;
    let app = open_with(&[(
        &company,
        &[("TRUST_ADDRESS", "yes"), ("NEWCOMERS", "refused")],
    )])
    .await;
    let ann = app.sign_up("ann@example.com").await;
    let ann_id = ann.account().await;
    let browser = app.anyone();
    let to = company.sign_in(&browser, "1", "ann@example.com", "").await;
    assert_eq!(to, "/");
    assert_eq!(browser.account().await, ann_id);
    // Nobody here by that address: no account is made.
    let bob = app.anyone();
    let to = company.sign_in(&bob, "2", "bob@example.com", "").await;
    assert_eq!(to, "/?login=not_known_here");
    bob.get("/api/me").await.refused(401, "not_signed_in");
    let accounts: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka_accounts.login WHERE value = 'bob@example.com'",
            &[],
        )
        .await;
    assert_eq!(accounts, [0]);
    // Shut, she does not come in by it either.
    app.admin()
        .await
        .post(&format!("/api/accounts/{ann_id}/disable"), json!({}))
        .await
        .ok();
    let again = app.anyone();
    let to = company.sign_in(&again, "1", "ann@example.com", "").await;
    assert_eq!(to, "/?login=not_known_here");
    again.get("/api/me").await.refused(401, "not_signed_in");
}

/// An address the company does not say it has seen to is nobody's here, even where its addresses are trusted; and they are trusted
/// only where it is said.
#[tokio::test]
async fn an_address_the_company_has_not_seen_to_lets_nobody_in() {
    let company = roka_testing::Company::start().await;
    let app = open_with(&[(&company, &[("TRUST_ADDRESS", "yes")])]).await;
    app.sign_up("ann@example.com").await;
    company.verifies(false);
    let stranger = app.anyone();
    let to = company.sign_in(&stranger, "9", "ann@example.com", "").await;
    assert_eq!(to, "/?login=sign_in_here_first");
    let to = company
        .sign_in(&stranger, "10", "new@example.com", "")
        .await;
    assert_eq!(to, "/?login=sign_in_here_first");
    stranger.get("/api/me").await.refused(401, "not_signed_in");
    // Where nothing is said, its addresses are not trusted.
    let other = open_with(&[(&company, &[])]).await;
    other.sign_up("bea@example.com").await;
    company.verifies(true);
    let to = company
        .sign_in(&other.anyone(), "11", "bea@example.com", "")
        .await;
    assert_eq!(to, "/?login=sign_in_here_first");
}

/// Several at once: the page where one signs in is told of them, he ties himself to each, and comes in by any of them as himself.
#[tokio::test]
async fn one_is_tied_to_several_and_comes_in_by_any() {
    let (firm, google) = (Company::start().await, Company::called("google").await);
    let app = open_with(&[
        (&firm, &[]),
        (&google, &[("TITLE", "Google"), ("TRUST_ADDRESS", "yes")]),
    ])
    .await;
    let ways = app.anyone().get("/api/auth/ways").await.ok();
    assert_eq!(
        ways,
        json!({"passkeys": true, "register": true, "recover": true, "text": false, "mail": false, "own_keys": false, "elsewhere": [{"name": "firm", "title": "firm"}, {"name": "google", "title": "Google"}]})
    );
    let ann = app.sign_up("ann@example.com").await;
    let ann_id = ann.account().await;
    // By an address nobody has seen to, or that is not trusted, nobody is let in.
    let stranger = app.anyone();
    let to = firm.sign_in(&stranger, "7", "ann@example.com", "").await;
    assert_eq!(to, "/?login=sign_in_here_first");
    stranger.get("/api/me").await.refused(401, "not_signed_in");
    // That she comes from there while she is signed in here ties her to nothing: she did not say so.
    let to = firm
        .sign_in(&ann, "7", "ann@example.com", "?next=/orders")
        .await;
    assert_eq!(to, "/?login=sign_in_here_first&next=%2Forders");
    assert!(tied(&ann).await.is_empty());
    // Tied, each lets her in, whatever address it says, and she is told of it by mail.
    assert_eq!(tie(&ann, &firm, "7").await, "/account");
    assert_eq!(tie(&ann, &google, "g1").await, "/account");
    assert_eq!(tied(&ann).await, ["firm", "google"]);
    app.work().await;
    let letters = app.mails();
    let told = letters
        .iter()
        .filter(|l| l.subject.contains("another login opens your account"));
    assert_eq!(told.count(), 2);
    for (by, subject) in [(&firm, "7"), (&google, "g1")] {
        let browser = app.anyone();
        assert_eq!(
            by.sign_in(&browser, subject, "new@example.com", "").await,
            "/"
        );
        assert_eq!(browser.account().await, ann_id);
    }
    // One there is one here, and one here is one there.
    let bob = app.sign_up("bob@example.com").await;
    assert_eq!(tie(&bob, &firm, "7").await, "/account?login=tied_already");
    assert_eq!(tie(&ann, &firm, "8").await, "/account?login=tied_already");
}

/// Being tied is another way in: only who has just shown that it is he asks for it, for himself, and goes at once.
#[tokio::test]
async fn one_is_tied_only_by_himself_and_after_showing_it_is_he() {
    let firm = Company::start().await;
    let app = open_with(&[(&firm, &[])]).await;
    let ann = app.sign_up("ann@example.com").await;
    let bob = app.sign_up("bob@example.com").await;
    let go = async |who: &Client| {
        let go = who.post("/api/me/logins/firm", json!({})).await.ok();
        format!("{}&next=/account", go["go"].as_str().unwrap())
    };
    // What Bob is given to go there with ties nobody else.
    let his = go(&bob).await;
    let sent = async |who: &Client, to: &str| {
        let to = who.get(to).await;
        to.headers
            .get("location")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    };
    for who in [&ann, &app.anyone()] {
        assert_eq!(sent(who, &his).await, "/?login=login_over&next=%2Faccount");
    }
    // Nor him, a while later.
    app.later(SignedDuration::from_mins(2));
    assert_eq!(sent(&bob, &his).await, "/?login=login_over&next=%2Faccount");
    bob.post("/api/me/logins/nobody", json!({}))
        .await
        .refused(404, "not_found");
    app.later(SignedDuration::from_hours(1));
    bob.post("/api/me/logins/firm", json!({}))
        .await
        .refused(401, "confirmation_required");
    bob.delete("/api/me/logins/firm")
        .await
        .refused(401, "confirmation_required");
}

/// The answer of one, brought to the address of another, is no answer; nor is one to something else that was asked.
#[tokio::test]
async fn the_answer_of_one_who_vouches_is_none_of_another_s() {
    let (firm, google) = (Company::start().await, Company::called("google").await);
    let trusted: &[(&str, &str)] = &[("TRUST_ADDRESS", "yes")];
    let app = open_with(&[(&firm, trusted), (&google, trusted)]).await;
    app.sign_up("ann@example.com").await;
    let who = app.anyone();
    let gone = who.get("/api/auth/with/firm/start").await;
    let to = gone.headers.get("location").unwrap().to_str().unwrap();
    let state = to.split_once("state=").unwrap().1;
    let state = state.split('&').next().unwrap();
    let back = who
        .get(&format!(
            "/api/auth/with/google/callback?code=c&state={state}"
        ))
        .await;
    assert_eq!(back.headers.get("location").unwrap(), "/?login=login_over");
    who.get("/api/auth/with/firm/start").await;
    let back = who
        .get("/api/auth/with/firm/callback?code=c&state=another")
        .await;
    assert_eq!(back.headers.get("location").unwrap(), "/?login=login_over");
    who.get("/api/me").await.refused(401, "not_signed_in");
}

/// One is let go of where he gets in without it: by his password, or by another that is there still.
#[tokio::test]
async fn one_is_untied_where_he_gets_in_without_it() {
    let (firm, google) = (Company::start().await, Company::called("google").await);
    let app = open_with(&[(&firm, &[]), (&google, &[("TRUST_ADDRESS", "yes")])]).await;
    let ann = app.sign_up("ann@example.com").await;
    let elsewhere = app.anyone();
    google.sign_in(&elsewhere, "1", "ann@example.com", "").await;
    assert_eq!(ann.get("/api/me").await.ok()["has_login_elsewhere"], true);
    ann.delete("/api/me/logins/google").await.ok();
    assert_eq!(ann.get("/api/me").await.ok()["has_login_elsewhere"], false);
    // Whoever came in by it is out.
    elsewhere.get("/api/me").await.refused(401, "not_signed_in");
    // Bob has no password: he keeps one of the two.
    let bob = app.anyone();
    google.sign_in(&bob, "2", "bob@example.com", "").await;
    bob.delete("/api/me/logins/google")
        .await
        .refused(422, "last_way_in");
    assert_eq!(tie(&bob, &firm, "9").await, "/account");
    bob.delete("/api/me/logins/google").await.ok();
    bob.delete("/api/me/logins/firm")
        .await
        .refused(422, "last_way_in");
    assert_eq!(tied(&bob).await, ["firm"]);
}

/// Who has no password shows by the one he comes in by that it is he, and only as himself.
#[tokio::test]
async fn one_shows_anew_that_it_is_he_by_the_one_he_comes_in_by() {
    let google = Company::called("google").await;
    let app = open_with(&[(&google, &[("TRUST_ADDRESS", "yes")])]).await;
    let bob = app.anyone();
    google.sign_in(&bob, "2", "bob@example.com", "").await;
    app.later(SignedDuration::from_hours(1));
    let wanted = json!({"password": PASSWORD});
    let asks = async || bob.put("/api/me/password", wanted.clone()).await;
    asks().await.refused(401, "confirmation_required");
    let to = google
        .sign_in(&bob, "3", "bob@example.com", "?anew=1&next=/account?x=1")
        .await;
    assert_eq!(to, "/account?x=1&login=somebody_else");
    asks().await.refused(401, "confirmation_required");
    let to = google
        .sign_in(&bob, "2", "bob@example.com", "?anew=1&next=/account")
        .await;
    assert_eq!(to, "/account");
    asks().await.ok();
}

/// One that does not say when he last showed who he is cannot show it anew: nobody is sent there for it, and the page knows.
#[tokio::test]
async fn one_that_says_no_times_shows_nothing_anew() {
    let google = Company::called("google").await;
    google.tells_no_times();
    let app = open_with(&[(&google, &[("TRUST_ADDRESS", "yes")])]).await;
    let bob = app.anyone();
    google.sign_in(&bob, "2", "bob@example.com", "").await;
    let his = bob.get("/api/me/logins").await.ok();
    assert_eq!(his[0]["shows_anew"], false, "{his}");
    let gone = bob
        .get("/api/auth/with/google/start?anew=1&next=/account")
        .await;
    let to = gone.headers.get("location").unwrap().to_str().unwrap();
    assert_eq!(to, "/account?login=shows_nothing_anew");
}

/// One with a way of its own, as a Gear would bring: it says who he is by what comes back, and Roka does the rest.
struct Chat;
impl Vouches for Chat {
    fn issuer(&self) -> &str {
        "chat:corp1"
    }
    fn way<'a>(&'a self, going: &'a Going) -> BoxFuture<'a, anyhow::Result<(reqwest::Url, Value)>> {
        Box::pin(async move {
            let mut to = reqwest::Url::parse("https://chat.example/qr")?;
            to.query_pairs_mut()
                .append_pair("redirect_uri", &going.back)
                .append_pair("state", &going.state);
            Ok((to, json!({"asked": "corp1"})))
        })
    }
    fn who<'a>(
        &'a self,
        kept: Value,
        answer: &'a BTreeMap<String, String>,
    ) -> BoxFuture<'a, anyhow::Result<Who>> {
        Box::pin(async move {
            assert_eq!(kept["asked"], "corp1");
            Ok(Who {
                subject: answer["authCode"].clone(),
                login: String::new(),
                verified: false,
            })
        })
    }
}

#[tokio::test]
async fn one_with_a_way_of_its_own_is_let_in_like_the_others() {
    let app = shop::app().login(|_| {
        Ok(Some(Elsewhere {
            name: "chat".to_owned(),
            title: "Chat".to_owned(),
            trusts_address: false,
            newcomers: false,
            by: Arc::new(Chat),
        }))
    });
    let app = TestApp::start(app, &[("APP_REGISTRATION", "open")]).await;
    let ann = app.sign_up("ann@example.com").await;
    let comes = async |who: &Client, start: &str| {
        let gone = who.get(start).await;
        let to = gone.headers.get("location").unwrap().to_str().unwrap();
        let to = reqwest::Url::parse(to).unwrap();
        let asked: BTreeMap<_, _> = to.query_pairs().into_owned().collect();
        assert_eq!(
            asked["redirect_uri"],
            "https://example.test/api/auth/with/chat/callback"
        );
        let state = &asked["state"];
        let back = format!("/api/auth/with/chat/callback?authCode=ann&state={state}");
        who.get(&back).await
    };
    let go = ann.post("/api/me/logins/chat", json!({})).await.ok();
    comes(&ann, go["go"].as_str().unwrap()).await;
    let browser = app.anyone();
    comes(&browser, "/api/auth/with/chat/start").await;
    assert_eq!(browser.account().await, ann.account().await);
    // It has nobody show anything anew.
    let to = browser
        .get("/api/auth/with/chat/start?anew=1&next=/account")
        .await;
    assert_eq!(
        to.headers.get("location").unwrap(),
        "/account?login=shows_nothing_anew"
    );
}
