//! Other systems sign people in by their account here: who gets in, what they are told, and that each thing given is good for as little
//! as it can be.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

use base64::{
    Engine as _,
    prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD},
};
use roka::{
    core::{Known, OneGroup, WhoTheyAre},
    prelude::*,
};
use roka_testing::{Answer, Body, Client, Method, PASSWORD, Receiver, TestApp};
use uuid::Uuid;

/// RFC 7636's example.
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const BACK: &str = "https://books.example/back";
const FORM: &str = "application/x-www-form-urlencoded";

static FIRM: LazyLock<Mutex<HashMap<Id<Account>, Known>>> = LazyLock::new(Mutex::default);

fn app() -> App {
    let who = |_db: Reader, asked: Arc<WhoTheyAre>| async move {
        let firm = FIRM.lock().unwrap();
        let known = asked.accounts.iter();
        let known = known.filter_map(|one| Some((*one, firm.get(one)?.clone())));
        Ok(known.collect::<HashMap<_, _>>())
    };
    shop::app().module(Module::new("firm").answers(who))
}

async fn is_in(account: &str, name: &str, groups: &[(Uuid, &str)]) {
    let all = groups.iter().map(|(id, name)| OneGroup {
        id: *id,
        name: (*name).to_owned(),
    });
    let known = Known {
        name: Some(name.to_owned()),
        groups: all.collect(),
    };
    let account = account.parse().unwrap();
    FIRM.lock().unwrap().insert(account, known);
}

async fn start(more: &[(&str, &str)]) -> TestApp {
    let settings = [&[("APP_REGISTRATION", "open")], more].concat();
    TestApp::start(app(), &settings).await
}

fn input(more: &Value) -> Value {
    let mut all = json!({
        "name": "Books", "picture": null, "redirect_uris": [BACK], "after_logout_uris": ["https://books.example/bye"],
        "logout_uri": null, "asks": false, "tells_groups": false, "tells_roles": false, "everybody": true,
        "group_ids": [], "roles": [], "account_ids": [],
    });
    for (name, value) in more.as_object().unwrap() {
        all[name] = value.clone();
    }
    all
}

struct Books {
    id: String,
    secret: Option<String>,
}

async fn books(app: &TestApp, more: Value) -> Books {
    let new = json!({"public": false, "system": input(&more)});
    let made = app.admin().await.post("/api/oauth/systems", new).await.ok();
    Books {
        id: made["system"]["id"].as_str().unwrap().to_owned(),
        secret: made["secret"].as_str().map(str::to_owned),
    }
}

fn query(all: &[(&str, &str)]) -> String {
    let part = |text: &str| -> String { url_part(text) };
    let all = all.iter().map(|(n, v)| format!("{n}={}", part(v)));
    all.collect::<Vec<_>>().join("&")
}

fn url_part(text: &str) -> String {
    let each = text.bytes().map(|b| match b {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
            char::from(b).to_string()
        }
        _ => format!("%{b:02X}"),
    });
    each.collect()
}

fn plain(text: &str) -> String {
    let mut out = Vec::new();
    let mut rest = text.bytes();
    while let Some(b) = rest.next() {
        out.push(match b {
            b'%' => {
                let two = [rest.next().unwrap(), rest.next().unwrap()];
                u8::from_str_radix(std::str::from_utf8(&two).unwrap(), 16).unwrap()
            }
            b'+' => b' ',
            _ => b,
        });
    }
    String::from_utf8(out).unwrap()
}

/// What stands behind the `?` of an address.
fn said(to: &str) -> HashMap<String, String> {
    let (_, query) = to.split_once('?').unwrap_or_else(|| panic!("{to}"));
    let pairs = query.split('&').filter_map(|one| one.split_once('='));
    pairs.map(|(n, v)| (n.to_owned(), plain(v))).collect()
}

fn location(answer: &Answer) -> String {
    assert_eq!(answer.status, 303, "{}", answer.body);
    let to = answer.headers.get("location").unwrap();
    to.to_str().unwrap().to_owned()
}

impl Books {
    fn asks(&self, more: &[(&str, &str)]) -> String {
        let usual = [
            ("client_id", self.id.as_str()),
            ("redirect_uri", BACK),
            ("response_type", "code"),
            ("scope", "openid profile email"),
            ("state", "s 1"),
            ("nonce", "n1"),
            ("code_challenge", CHALLENGE),
            ("code_challenge_method", "S256"),
        ];
        let kept = usual
            .iter()
            .filter(|(n, _)| more.iter().all(|(m, _)| m != n));
        let all: Vec<_> = kept
            .chain(more)
            .filter(|(_, v)| !v.is_empty())
            .copied()
            .collect();
        query(&all)
    }

    /// Where his browser is sent on to.
    async fn sends(&self, who: &Client, more: &[(&str, &str)]) -> String {
        let to = format!("/api/oauth/sign-in?{}", self.asks(more));
        location(&who.get(&to).await)
    }

    async fn code(&self, who: &Client, more: &[(&str, &str)]) -> String {
        let to = self.sends(who, more).await;
        assert!(to.starts_with(BACK), "{to}");
        let back = said(&to);
        assert_eq!(
            (&*back["state"], &*back["iss"]),
            ("s 1", "https://example.test")
        );
        back["code"].clone()
    }

    async fn token(&self, app: &TestApp, more: &[(&str, &str)]) -> Answer {
        let secret = self.secret.clone().unwrap_or_default();
        let usual = [("client_id", self.id.as_str()), ("client_secret", &secret)];
        let kept = usual
            .iter()
            .filter(|(n, _)| more.iter().all(|(m, _)| m != n));
        let all: Vec<_> = kept
            .chain(more)
            .filter(|(_, v)| !v.is_empty())
            .copied()
            .collect();
        form(&app.anyone(), "/api/oauth/token", &all).await
    }

    async fn takes(&self, app: &TestApp, code: &str) -> Answer {
        self.token(app, &taking(code, VERIFIER, BACK)).await
    }

    async fn renews(&self, app: &TestApp, tokens: &Value) -> Answer {
        let refresh = tokens["refresh_token"].as_str().unwrap();
        let all = [("grant_type", "refresh_token"), ("refresh_token", refresh)];
        self.token(app, &all).await
    }

    async fn signs_in(&self, app: &TestApp, who: &Client, more: &[(&str, &str)]) -> Value {
        let code = self.code(who, more).await;
        self.takes(app, &code).await.ok()
    }

    fn at(&self, more: &str) -> String {
        format!("/api/oauth/systems/{}{more}", self.id)
    }
}

fn taking<'a>(code: &'a str, verifier: &'a str, to: &'a str) -> [(&'a str, &'a str); 4] {
    [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("code_verifier", verifier),
        ("redirect_uri", to),
    ]
}

async fn form(who: &Client, path: &str, all: &[(&str, &str)]) -> Answer {
    who.raw(Method::POST, path, Body::from(query(all)), FORM)
        .await
        .0
}

fn no(answer: &Answer, status: u16, error: &str) {
    assert_eq!(
        (answer.status, &answer.body["error"]),
        (status, &json!(error))
    );
}

async fn who_is(app: &TestApp, tokens: &Value) -> Answer {
    let shown = format!("Bearer {}", tokens["access_token"].as_str().unwrap());
    let other = app.anyone().with_header("authorization", &shown);
    other.get("/api/oauth/userinfo").await
}

fn inside(token: &str) -> (Value, Value) {
    let read = |nth: usize| {
        let part = token.split('.').nth(nth).unwrap();
        let part = BASE64_URL_SAFE_NO_PAD.decode(part).unwrap();
        serde_json::from_slice(&part).unwrap()
    };
    (read(0), read(1))
}

fn claims(tokens: &Value) -> Value {
    inside(tokens["id_token"].as_str().unwrap()).1
}

#[tokio::test]
async fn nothing_is_there_until_a_system_is_put_down() {
    let app = start(&[]).await;
    let anyone = app.anyone();
    let addresses = [
        "/.well-known/openid-configuration",
        "/api/oauth/jwks",
        "/api/oauth/userinfo",
        "/api/oauth/sign-out",
    ];
    for at in addresses {
        assert_eq!(anyone.get(at).await.status, 404, "{at}");
    }
    app.rounds().await;
    let keys = "SELECT count(*) FROM roka_oauth.key";
    assert_eq!(app.sql::<i64>(keys, &[]).await, [0]);
    let bob = app.sign_up("bob@example.com").await;
    bob.get("/api/oauth/systems")
        .await
        .refused(403, "not_allowed");
    books(&app, json!({})).await;
    let known = anyone.get(addresses[0]).await;
    assert_eq!(
        known.headers.get("access-control-allow-origin").unwrap(),
        "*"
    );
    let known = known.ok();
    assert_eq!(known["issuer"], "https://example.test");
    assert_eq!(known["response_types_supported"], json!(["code"]));
    assert_eq!(known["code_challenge_methods_supported"], json!(["S256"]));
    let keys = anyone.get(addresses[1]).await.ok();
    let keys = keys["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 1);
    assert!(keys[0].get("d").is_none(), "{keys:?}");
}

#[tokio::test]
async fn he_signs_in_there_and_it_is_told_what_it_may_know() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let id = bob.account().await;
    let (sales, firm) = (Uuid::new_v4(), Uuid::new_v4());
    is_in(&id, "Bob Smith", &[(sales, "Sales"), (firm, "The firm")]).await;
    app.grant(&id, "administrator", None).await;
    let books = books(&app, json!({})).await;
    let tokens = books.signs_in(&app, &bob, &[]).await;
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["expires_in"], 600);
    assert_eq!(tokens.get("refresh_token"), None);
    let (head, it) = inside(tokens["id_token"].as_str().unwrap());
    assert_eq!(
        (&head["alg"], &head["typ"]),
        (&json!("RS256"), &json!("JWT"))
    );
    let now = app.now().as_second();
    assert_eq!(
        (&it["iss"], &it["aud"], &it["sub"], &it["nonce"]),
        (
            &json!("https://example.test"),
            &json!(books.id),
            &json!(id),
            &json!("n1")
        )
    );
    assert_eq!((&it["iat"], &it["exp"]), (&json!(now), &json!(now + 600)));
    assert_eq!(it["auth_time"], json!(now));
    assert_eq!(
        (&it["name"], &it["email"]),
        (&json!("Bob Smith"), &json!("bob@example.com"))
    );
    assert_eq!(it["email_verified"], true);
    assert_eq!((it.get("roles"), it.get("groups")), (None, None));
    let same = who_is(&app, &tokens).await.ok();
    let whole =
        json!({"sub": id, "name": "Bob Smith", "email": "bob@example.com", "email_verified": true});
    assert_eq!(same, whole);
    // Ticked, it is told them too, from the next question on.
    let more = json!({"tells_groups": true, "tells_roles": true});
    app.admin()
        .await
        .put(&books.at(""), input(&more))
        .await
        .ok();
    let more = who_is(&app, &tokens).await.ok();
    assert_eq!(more["roles"], json!(["administrator"]));
    assert_eq!(
        (&more["groups"], &more["group_ids"]),
        (&json!(["Sales", "The firm"]), &json!([sales, firm]))
    );
    // What was not asked for is not told.
    let bare = books
        .signs_in(&app, &bob, &[("scope", "openid books.write")])
        .await;
    assert_eq!(bare["scope"], "openid");
    assert_eq!(who_is(&app, &bare).await.ok(), json!({"sub": id}));
    // An address nobody has shown to be his is not.
    let ann = app.admin().await.post(
        "/api/accounts",
        json!({"kind": "person", "username": "ann"}),
    );
    let ann = ann.await.ok();
    let secret = ann["link"].as_str().unwrap().rsplit_once('#').unwrap().1;
    let body = json!({"secret": secret, "password": PASSWORD});
    app.anyone()
        .post("/api/auth/recover/complete", body)
        .await
        .ok();
    let ann = app.anyone().signed_in("ann", PASSWORD).await;
    let it = claims(&books.signs_in(&app, &ann, &[]).await);
    assert_eq!(
        (it.get("email"), it.get("email_verified"), it.get("name")),
        (None, None, None)
    );
}

#[tokio::test]
async fn nobody_is_sent_where_the_system_did_not_say_and_all_else_is_told_there() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let books = books(
        &app,
        json!({"redirect_uris": [BACK, "http://127.0.0.1:8090/back"]}),
    )
    .await;
    let elsewhere = [
        "https://books.example/back/",
        "https://books.example/back?x=1",
        "https://books.example/BACK",
        "https://books.example",
        "https://books.example.evil.example/back",
        "https://books.example@evil.example/back",
        "http://books.example/back",
        "http://127.0.0.1:8091/back",
    ];
    for to in elsewhere {
        let sent = books.sends(&bob, &[("redirect_uri", to)]).await;
        assert_eq!(
            sent, "https://example.test/let-in?wrong=redirect_unknown",
            "{to}"
        );
    }
    let other = Uuid::new_v4().to_string();
    let sent = books.sends(&bob, &[("client_id", &other)]).await;
    assert_eq!(sent, "https://example.test/let-in?wrong=client_unknown");
    let twice = format!(
        "/api/oauth/sign-in?{}&redirect_uri=https://evil.example/",
        books.asks(&[])
    );
    let sent = location(&bob.get(&twice).await);
    assert_eq!(sent, "https://example.test/let-in?wrong=redirect_unknown");
    let long = "x".repeat(2000);
    let sent = books.sends(&bob, &[("state", &long)]).await;
    assert_eq!(sent, "https://example.test/let-in?wrong=asked_too_much");

    let wrong: [(&[(&str, &str)], &str); 14] = [
        (&[("response_type", "")], "invalid_request"),
        (&[("response_type", "token")], "unsupported_response_type"),
        (
            &[("response_type", "code id_token")],
            "unsupported_response_type",
        ),
        (&[("response_mode", "fragment")], "invalid_request"),
        (&[("code_challenge", "")], "invalid_request"),
        (&[("code_challenge", "short")], "invalid_request"),
        (&[("code_challenge_method", "plain")], "invalid_request"),
        (&[("code_challenge_method", "")], "invalid_request"),
        (&[("scope", "profile")], "invalid_scope"),
        (&[("prompt", "none login")], "invalid_request"),
        (&[("max_age", "-1")], "invalid_request"),
        (
            &[("request", "eyJhbGciOiJub25lIn0.e30.")],
            "request_not_supported",
        ),
        (
            &[("request_uri", "https://evil.example/r")],
            "request_uri_not_supported",
        ),
        (&[("registration", "{}")], "registration_not_supported"),
    ];
    for (more, error) in wrong {
        let sent = books.sends(&bob, more).await;
        assert!(sent.starts_with(&format!("{BACK}?")), "{sent}");
        let back = said(&sent);
        assert_eq!(
            (
                &*back["error"],
                &*back["state"],
                &*back["iss"],
                back.get("code")
            ),
            (error, "s 1", "https://example.test", None),
            "{more:?}"
        );
    }
    let twice = format!("/api/oauth/sign-in?{}&scope=openid", books.asks(&[]));
    assert_eq!(
        said(&location(&bob.get(&twice).await))["error"],
        "invalid_request"
    );
}

#[tokio::test]
async fn who_is_not_signed_in_comes_to_our_page_with_all_that_was_asked() {
    let app = start(&[]).await;
    let books = books(&app, json!({})).await;
    let anyone = app.anyone();
    let sent = books.sends(&anyone, &[]).await;
    assert!(sent.starts_with("https://example.test/let-in?"), "{sent}");
    let page = said(&sent);
    assert_eq!((&*page["client_id"], &*page["nonce"]), (&*books.id, "n1"));
    let quiet = books.sends(&anyone, &[("prompt", "none")]).await;
    assert_eq!(said(&quiet)["error"], "login_required");
    // By a form it is the same.
    let all = [
        ("client_id", &*books.id),
        ("state", "a&b"),
        ("redirect_uri", BACK),
    ];
    let by_form = form(&anyone, "/api/oauth/sign-in", &all).await;
    let to = location(&by_form);
    let by_link = anyone
        .get(&format!("/api/oauth/sign-in?{}", books.asks(&[])))
        .await;
    for sent in [&by_form, &by_link] {
        assert_eq!(sent.status, 303);
        assert_eq!(sent.headers.get("access-control-allow-origin"), None);
        assert_eq!(sent.headers.get("referrer-policy").unwrap(), "no-referrer");
        assert_eq!(sent.headers.get("cache-control").unwrap(), "no-store");
    }
    assert!(
        to.starts_with("/api/oauth/sign-in?") && said(&to)["state"] == "a&b",
        "{to}"
    );
    // Signed in, the page goes on by what it was opened with.
    let bob = app.sign_up("bob@example.com").await;
    let query = sent.split_once('?').unwrap().1;
    let asked = bob.get(&format!("/api/oauth/authorize?{query}")).await.ok();
    assert_eq!(
        (
            &asked["client_name"],
            &asked["may"],
            &asked["asks"],
            &asked["system"]
        ),
        (&json!("Books"), &json!(true), &json!(false), &json!(true))
    );
    let back = bob.post("/api/oauth/authorize", json!(page)).await.ok();
    let code = said(back["redirect"].as_str().unwrap())["code"].clone();
    books.takes(&app, &code).await.ok();
}

#[tokio::test]
async fn a_code_is_good_once_for_a_minute_and_for_who_asked_for_it() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let mine = books(&app, json!({})).await;
    let other = books(&app, json!({"name": "Other"})).await;
    let code = mine.code(&bob, &[]).await;
    let tokens = mine.takes(&app, &code).await.ok();
    who_is(&app, &tokens).await.ok();
    // Shown again, what it gave is over too.
    no(&mine.takes(&app, &code).await, 400, "invalid_grant");
    assert_eq!(who_is(&app, &tokens).await.status, 401);

    let code = mine.code(&bob, &[]).await;
    no(&other.takes(&app, &code).await, 400, "invalid_grant");
    let code = mine.code(&bob, &[]).await;
    let wrong = "x".repeat(43);
    let said = mine.token(&app, &taking(&code, &wrong, BACK)).await;
    no(&said, 400, "invalid_grant");
    // That try was the one there is.
    no(&mine.takes(&app, &code).await, 400, "invalid_grant");
    for (verifier, to) in [
        ("", BACK),
        (VERIFIER, ""),
        (VERIFIER, "https://books.example/"),
    ] {
        let code = mine.code(&bob, &[]).await;
        let said = mine.token(&app, &taking(&code, verifier, to)).await;
        no(&said, 400, "invalid_grant");
    }
    let code = mine.code(&bob, &[]).await;
    app.later(SignedDuration::from_secs(61));
    no(&mine.takes(&app, &code).await, 400, "invalid_grant");
    // Nor is it where he signed out in the meantime.
    let code = mine.code(&bob, &[]).await;
    bob.post("/api/auth/logout", json!({})).await.ok();
    no(&mine.takes(&app, &code).await, 400, "invalid_grant");
    for (kind, error) in [
        ("password", "unsupported_grant_type"),
        ("client_credentials", "unsupported_grant_type"),
        ("", "invalid_request"),
    ] {
        no(&mine.token(&app, &[("grant_type", kind)]).await, 400, error);
    }
}

#[tokio::test]
async fn a_system_shows_its_secret_and_two_are_good_while_it_is_changed() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let books = books(&app, json!({})).await;
    let first = books.secret.clone().unwrap();
    let basic = |id: &str, secret: &str| {
        let both = BASE64_STANDARD.encode(format!("{}:{}", url_part(id), url_part(secret)));
        app.anyone()
            .with_header("authorization", &format!("Basic {both}"))
    };
    let at = "/api/oauth/token";
    let code = books.code(&bob, &[]).await;
    let wrong = form(
        &basic(&books.id, "nonsense"),
        at,
        &taking(&code, VERIFIER, BACK),
    )
    .await;
    no(&wrong, 401, "invalid_client");
    assert!(
        wrong
            .headers
            .get("www-authenticate")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("Basic")
    );
    let both = [
        &taking(&code, VERIFIER, BACK)[..],
        &[("client_secret", &first)],
    ]
    .concat();
    no(
        &form(&basic(&books.id, &first), at, &both).await,
        400,
        "invalid_request",
    );
    let none = [&taking(&code, VERIFIER, BACK)[..], &[("client_secret", "")]].concat();
    no(&books.token(&app, &none).await, 400, "invalid_client");
    // Who could not show who it is has not used the code up.
    let good = form(
        &basic(&books.id, &first),
        at,
        &taking(&code, VERIFIER, BACK),
    )
    .await;
    assert_eq!(good.headers.get("cache-control").unwrap(), "no-store");
    good.ok();

    let admin = app.admin().await;
    let second = another_secret(&app, &books, 24).await["secret"]
        .as_str()
        .unwrap()
        .to_owned();
    for secret in [&first, &second] {
        let code = books.code(&bob, &[]).await;
        form(
            &basic(&books.id, secret),
            at,
            &taking(&code, VERIFIER, BACK),
        )
        .await
        .ok();
    }
    let third = another_secret(&app, &books, 24).await;
    assert_eq!(third["system"]["secrets"].as_array().unwrap().len(), 2);
    let third = third["secret"].as_str().unwrap().to_owned();
    let try_it = async |secret: &str| {
        let code = books.code(&bob, &[]).await;
        form(
            &basic(&books.id, secret),
            at,
            &taking(&code, VERIFIER, BACK),
        )
        .await
        .status
    };
    assert_eq!(try_it(&first).await, 401);
    assert_eq!((try_it(&second).await, try_it(&third).await), (200, 200));
    app.later(SignedDuration::from_hours(25));
    assert_eq!((try_it(&second).await, try_it(&third).await), (401, 200));
    let last = another_secret(&app, &books, 0).await["secret"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!((try_it(&third).await, try_it(&last).await), (401, 200));
    // Nowhere is one shown again.
    let all = admin.get("/api/oauth/systems").await.ok().to_string();
    assert!(!all.contains(&last), "{all}");
    let kept: Vec<String> = app
        .sql("SELECT s::text FROM roka_oauth.secret s", &[])
        .await;
    assert!(!kept.concat().contains(&last));

    // One that can keep none has none.
    let new = json!({"public": true, "system": input(&json!({"redirect_uris": [BACK, "com.books.app:/back"]}))});
    let made = admin.post("/api/oauth/systems", new).await.ok();
    assert_eq!(made["secret"], json!(null));
    let books = Books {
        id: made["system"]["id"].as_str().unwrap().to_owned(),
        secret: None,
    };
    books.signs_in(&app, &bob, &[]).await;
    let more = json!({"older_for_hours": 0});
    admin
        .post(&books.at("/secret"), more)
        .await
        .refused(422, "no_secret");
}

async fn another_secret(app: &TestApp, books: &Books, older_for: i64) -> Value {
    let more = json!({"older_for_hours": older_for});
    app.admin()
        .await
        .post(&books.at("/secret"), more)
        .await
        .ok()
}

#[tokio::test]
async fn what_is_renewed_by_is_good_once_and_never_for_more() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let books = books(&app, json!({})).await;
    let stays = [("scope", "openid profile email offline_access")];
    let first = books.signs_in(&app, &bob, &stays).await;
    let more = [
        ("grant_type", "refresh_token"),
        ("refresh_token", first["refresh_token"].as_str().unwrap()),
        ("scope", "openid books.write"),
    ];
    no(&books.token(&app, &more).await, 400, "invalid_scope");
    let less = [more[0], more[1], ("scope", "openid")];
    let second = books.token(&app, &less).await.ok();
    assert_eq!(second["scope"], "openid");
    let id = bob.account().await;
    assert_eq!(who_is(&app, &second).await.ok(), json!({"sub": id}));
    assert_eq!(who_is(&app, &first).await.status, 401);
    let (was, is) = (claims(&first), claims(&second));
    assert_eq!(
        (&was["sid"], &was["auth_time"]),
        (&is["sid"], &is["auth_time"])
    );
    assert_eq!(is.get("nonce"), None);
    let third = books.renews(&app, &second).await.ok();
    assert_eq!(third["scope"], "openid profile email offline_access");
    // Shown again by whoever has it: all of it ends, for him who has the newest too.
    no(&books.renews(&app, &first).await, 400, "invalid_grant");
    assert_eq!(who_is(&app, &third).await.status, 401);
    no(&books.renews(&app, &third).await, 400, "invalid_grant");

    // Unused for thirty days it is over; used, ninety days after he signed in.
    let unused = books.signs_in(&app, &bob, &stays).await;
    app.later(SignedDuration::from_hours(24 * 31));
    no(&books.renews(&app, &unused).await, 400, "invalid_grant");
    let mut used = books.signs_in(&app, &bob, &stays).await;
    for _ in 0..4 {
        app.later(SignedDuration::from_hours(24 * 20));
        used = books.renews(&app, &used).await.ok();
    }
    app.later(SignedDuration::from_hours(24 * 11));
    no(&books.renews(&app, &used).await, 400, "invalid_grant");
}

#[tokio::test]
async fn only_who_may_gets_in_and_who_may_no_more_is_out() {
    let outside = Receiver::start().await;
    let app = start(&[("APP_OUTGOING_ALLOW", &outside.allow())]).await;
    let bob = app.sign_up("bob@example.com").await;
    let id = bob.account().await;
    let (sales, firm) = (Uuid::new_v4(), Uuid::new_v4());
    is_in(&id, "Bob", &[(sales, "Sales"), (firm, "The firm")]).await;
    let nobody = json!({"everybody": false, "logout_uri": outside.url});
    let books = books(&app, nobody.clone()).await;
    let admin = app.admin().await;
    let sent = books.sends(&bob, &[]).await;
    assert!(
        sent.starts_with("https://example.test/let-in?client_id="),
        "{sent}"
    );
    let page = said(&sent);
    let query = sent.split_once('?').unwrap().1;
    let asked = bob.get(&format!("/api/oauth/authorize?{query}")).await.ok();
    assert_eq!(asked["may"], false);
    bob.post("/api/oauth/authorize", json!(page))
        .await
        .refused(422, "not_let_in");
    let back = bob.post("/api/oauth/authorize/no", json!(page)).await.ok();
    assert_eq!(
        said(back["redirect"].as_str().unwrap())["error"],
        "access_denied"
    );
    let quiet = books.sends(&bob, &[("prompt", "none")]).await;
    assert_eq!(said(&quiet)["error"], "access_denied");
    let tried: Vec<i64> = app
        .sql("SELECT count(*) FROM roka.audit WHERE action = 'provider.sign_in' AND outcome = 'refused'", &[])
        .await;
    assert_eq!(tried, [3]);

    let lets = async |more: Value| {
        let mut all = input(&nobody);
        for (name, value) in more.as_object().unwrap() {
            all[name] = value.clone();
        }
        admin.put(&books.at(""), all).await.ok()
    };
    let stays = [("scope", "openid offline_access")];
    for more in [
        json!({"account_ids": [id]}),
        json!({"group_ids": [sales]}),
        json!({"group_ids": [firm]}),
    ] {
        lets(more.clone()).await;
        let tokens = books.signs_in(&app, &bob, &stays).await;
        // Taken from the list, he is out at that moment, and it is told.
        lets(json!({})).await;
        assert_eq!(who_is(&app, &tokens).await.status, 401, "{more}");
        no(&books.renews(&app, &tokens).await, 400, "invalid_grant");
        app.round_until("provider.tell", || outside.waiting() > 0)
            .await;
        assert_eq!(outside.take().len(), 1);
    }
    // By a role: it counts as he has it, and is looked at each time.
    lets(json!({"roles": ["administrator"]})).await;
    app.grant(&id, "administrator", None).await;
    let tokens = books.signs_in(&app, &bob, &stays).await;
    let unseen = books.signs_in(&app, &bob, &stays).await;
    app.revoke(&id, "administrator").await;
    assert_eq!(who_is(&app, &tokens).await.status, 401);
    no(&books.renews(&app, &tokens).await, 400, "invalid_grant");
    app.round_until("provider.judge", || true).await;
    app.round_until("provider.tell", || outside.waiting() > 0)
        .await;
    let left: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka_accounts.session WHERE kind = 'system'",
            &[],
        )
        .await;
    assert_eq!(left, [0]);
    no(&books.renews(&app, &unseen).await, 400, "invalid_grant");
    let mut wrong = input(&nobody);
    wrong["account_ids"] = json!([Uuid::new_v4()]);
    wrong["roles"] = json!(["nonsense"]);
    admin
        .put(&books.at(""), wrong)
        .await
        .refused(422, "input_invalid");
}

#[tokio::test]
async fn whoever_is_shut_out_here_is_out_there_and_it_is_told() {
    let outside = Receiver::start().await;
    let app = start(&[("APP_OUTGOING_ALLOW", &outside.allow())]).await;
    let bob = app.sign_up("bob@example.com").await;
    let id = bob.account().await;
    let books = books(&app, json!({"logout_uri": format!("{}/out", outside.url)})).await;
    let stays = [("scope", "openid offline_access")];
    let here = books.signs_in(&app, &bob, &[]).await;
    let on = books.signs_in(&app, &bob, &stays).await;
    // Signed out here: what was for this browser is over, what may stay on goes on, and both are told of.
    bob.post("/api/auth/logout", json!({})).await.ok();
    assert_eq!(who_is(&app, &here).await.status, 401);
    let on = books.renews(&app, &on).await.ok();
    who_is(&app, &on).await.ok();
    app.round_until("provider.tell", || outside.waiting() > 1)
        .await;
    let told = outside.take();
    let mut sessions = Vec::new();
    for one in &told {
        assert_eq!((one.path.as_str(), one.query.as_str()), ("/out", ""));
        assert_eq!(one.headers.get("content-type").unwrap(), FORM);
        let body = String::from_utf8(one.body.to_vec()).unwrap();
        let (head, it) = inside(body.strip_prefix("logout_token=").unwrap());
        let now = app.now().as_second();
        assert_eq!(head["typ"], "logout+jwt");
        assert_eq!(
            (&it["iss"], &it["aud"]),
            (&json!("https://example.test"), &json!(books.id))
        );
        assert_eq!((&it["sub"], &it["exp"]), (&json!(id), &json!(now + 120)));
        assert_eq!(it.get("nonce"), None);
        let event = "http://schemas.openid.net/event/backchannel-logout";
        assert_eq!(it["events"], json!({event: {}}));
        assert!(it["jti"].is_string());
        sessions.push(it["sid"].as_str().unwrap().to_owned());
    }
    sessions.sort();
    let mut those = [claims(&here), claims(&on)].map(|it| it["sid"].as_str().unwrap().to_owned());
    those.sort();
    assert_eq!(sessions, those);

    // Shut out, nothing is left, and what the other side did not take is told again.
    outside.answers(503);
    let admin = app.admin().await;
    admin
        .post(&format!("/api/accounts/{id}/disable"), json!({}))
        .await
        .ok();
    assert_eq!(who_is(&app, &on).await.status, 401);
    no(&books.renews(&app, &on).await, 400, "invalid_grant");
    app.round_until("provider.tell", || outside.waiting() > 0)
        .await;
    outside.take();
    outside.answers(200);
    app.later(SignedDuration::from_mins(2));
    app.work().await;
    assert_eq!(outside.take().len(), 1);
}

#[tokio::test]
async fn he_is_asked_the_first_time_and_takes_it_back() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let books = books(&app, json!({"asks": true})).await;
    let quiet = books.sends(&bob, &[("prompt", "none")]).await;
    assert_eq!(said(&quiet)["error"], "consent_required");
    let sent = books.sends(&bob, &[]).await;
    let page = said(&sent);
    let query = sent.split_once('?').unwrap().1;
    let asked = bob.get(&format!("/api/oauth/authorize?{query}")).await.ok();
    assert_eq!(
        (&asked["asks"], &asked["goes_to"]),
        (&json!(true), &json!("books.example"))
    );
    assert_eq!(asked["tells"], json!(["number", "name", "email"]));
    bob.post("/api/oauth/authorize", json!(page)).await.ok();
    // From then on he is not, but where it wants to know more, or asks for it.
    books.code(&bob, &[]).await;
    books.code(&bob, &[("prompt", "none")]).await;
    let more = [("scope", "openid profile email offline_access")];
    assert!(books.sends(&bob, &more).await.contains("/let-in?"));
    assert!(
        books
            .sends(&bob, &[("prompt", "consent")])
            .await
            .contains("/let-in?")
    );
    let had = books.signs_in(&app, &bob, &[]).await;
    let ticked = json!({"asks": true, "tells_roles": true});
    app.admin()
        .await
        .put(&books.at(""), input(&ticked))
        .await
        .ok();
    assert!(books.sends(&bob, &[]).await.contains("/let-in?"));
    // Nor is it told before he said yes, by what it has already.
    let known = who_is(&app, &had).await.ok();
    assert_eq!(
        (known.get("roles"), &known["email"]),
        (None, &json!("bob@example.com"))
    );
    let mine = bob.get("/api/me/systems").await.ok();
    assert_eq!(mine[0]["tells"], json!(["number", "name", "email"]));
    let page = said(&books.sends(&bob, &[]).await);
    bob.post("/api/oauth/authorize", json!(page)).await.ok();
    assert!(who_is(&app, &had).await.ok()["roles"].is_array());
    let mine = bob.get("/api/me/systems").await.ok();
    assert_eq!(
        mine[0]["tells"],
        json!(["number", "name", "email", "roles"])
    );

    app.admin()
        .await
        .put(&books.at(""), input(&json!({"asks": true})))
        .await
        .ok();
    let tokens = books.signs_in(&app, &bob, &[]).await;
    let mine = bob.get("/api/me/systems").await.ok();
    assert_eq!(
        (&mine[0]["name"], &mine[0]["signed_in"]),
        (&json!("Books"), &json!(true))
    );
    let ann = app.sign_up("ann@example.com").await;
    let at = format!("/api/me/systems/{}", books.id);
    ann.delete(&at).await.refused(404, "not_found");
    bob.delete(&at).await.ok();
    assert_eq!(bob.get("/api/me/systems").await.ok(), json!([]));
    assert_eq!(who_is(&app, &tokens).await.status, 401);
    assert!(books.sends(&bob, &[]).await.contains("/let-in?"));
}

#[tokio::test]
async fn he_shows_anew_that_it_is_he_where_the_system_wants_that() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let books = books(&app, json!({})).await;
    app.away(SignedDuration::from_mins(20));
    books.code(&bob, &[("max_age", "3600")]).await;
    for more in [("prompt", "login"), ("max_age", "60")] {
        app.away(SignedDuration::from_mins(20));
        let sent = books.sends(&bob, &[more]).await;
        assert!(sent.starts_with("https://example.test/let-in?"), "{sent}");
        let mut page = json!(said(&sent));
        if let Some(age) = page["max_age"].as_str() {
            page["max_age"] = json!(age.parse::<i64>().unwrap());
        }
        page["asked_at"] = json!(page["asked_at"].as_str().unwrap().parse::<i64>().unwrap());
        let mut earlier = page.clone();
        earlier["asked_at"] = json!(0);
        bob.post("/api/oauth/authorize", earlier)
            .await
            .refused(422, "asked_too_long_ago");
        let mut without = page.clone();
        without.as_object_mut().unwrap().remove("signed");
        bob.post("/api/oauth/authorize", without)
            .await
            .refused(422, "asked_too_long_ago");
        bob.post("/api/oauth/authorize", page.clone())
            .await
            .refused(401, "confirmation_required");
        app.away(SignedDuration::from_secs(5));
        bob.post("/api/auth/confirm", json!({"password": PASSWORD}))
            .await
            .ok();
        let shown = app.now().as_second();
        let back = bob.post("/api/oauth/authorize", page).await.ok();
        let code = said(back["redirect"].as_str().unwrap())["code"].clone();
        let it = claims(&books.takes(&app, &code).await.ok());
        assert_eq!(it["auth_time"], json!(shown), "{more:?}");
    }
    let quiet = books
        .sends(&bob, &[("prompt", "none"), ("max_age", "0")])
        .await;
    app.away(SignedDuration::from_secs(1));
    let later = books
        .sends(&bob, &[("prompt", "none"), ("max_age", "0")])
        .await;
    assert_eq!(
        (said(&quiet).get("error"), said(&later)["error"].as_str()),
        (None, "login_required")
    );
}

#[tokio::test]
async fn what_it_is_given_does_nothing_here() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let books = books(&app, json!({})).await;
    let tokens = books
        .signs_in(&app, &bob, &[("scope", "openid offline_access")])
        .await;
    for token in ["access_token", "refresh_token", "id_token"] {
        let shown = format!("Bearer {}", tokens[token].as_str().unwrap());
        let other = app.anyone().with_header("authorization", &shown);
        other.get("/api/me").await.refused(401, "not_signed_in");
        other
            .get("/api/me/systems")
            .await
            .refused(401, "not_signed_in");
        other
            .get(&format!("/api/oauth/sign-in?{}", books.asks(&[])))
            .await
            .refused(401, "not_signed_in");
    }
    // Nor does his cookie do anything where tokens are given and people told of.
    assert_eq!(bob.get("/api/oauth/userinfo").await.status, 401);
    let twice = [("access_token", tokens["access_token"].as_str().unwrap())];
    let at = "/api/oauth/userinfo";
    form(&app.anyone(), at, &twice).await.ok();
    let both = app.anyone().with_header("authorization", "Bearer x");
    no(&form(&both, at, &twice).await, 400, "invalid_request");
    let in_the_address = app.anyone().get(&format!("{at}?{}", query(&twice))).await;
    assert_eq!(in_the_address.status, 401);
    // A program signs in nowhere, whoever's it is.
    let (program, _) = app.program("robot").await;
    let sent = books.sends(&program, &[("prompt", "none")]).await;
    assert_eq!(said(&sent)["error"], "login_required");
}

#[tokio::test]
async fn off_nobody_gets_in_and_what_was_given_is_over() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let books = books(&app, json!({})).await;
    let tokens = books
        .signs_in(&app, &bob, &[("scope", "openid offline_access")])
        .await;
    let code = books.code(&bob, &[]).await;
    let admin = app.admin().await;
    let off = admin.post(&books.at("/turn-off"), json!({})).await.ok();
    assert_eq!(
        (&off["active"], &off["signed_in"]),
        (&json!(false), &json!(0))
    );
    assert_eq!(who_is(&app, &tokens).await.status, 401);
    no(&books.renews(&app, &tokens).await, 400, "invalid_client");
    no(&books.takes(&app, &code).await, 400, "invalid_client");
    let sent = books.sends(&bob, &[]).await;
    assert_eq!(sent, "https://example.test/let-in?wrong=system_off");
    admin.post(&books.at("/turn-on"), json!({})).await.ok();
    no(&books.renews(&app, &tokens).await, 400, "invalid_grant");
    books.signs_in(&app, &bob, &[]).await;
    admin.delete(&books.at("")).await.ok();
    let sent = books.sends(&bob, &[]).await;
    assert_eq!(sent, "https://example.test/let-in?wrong=client_unknown");
    assert_eq!(app.anyone().get("/api/oauth/jwks").await.status, 404);
}

#[tokio::test]
async fn signed_out_there_he_is_signed_out_here_where_it_was_this_browser() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let books = books(&app, json!({})).await;
    let tokens = books.signs_in(&app, &bob, &[]).await;
    let hint = tokens["id_token"].as_str().unwrap();
    let bye = "https://books.example/bye";
    let leaves = |more: &[(&str, &str)]| {
        let all = [&[("state", "s2"), ("post_logout_redirect_uri", bye)], more].concat();
        format!("/api/oauth/sign-out?{}", query(&all))
    };
    // Without what shows that it was from here, he is asked; so is he where it is somebody else's.
    let sent = location(&bob.get(&leaves(&[("client_id", &books.id)])).await);
    assert!(
        sent.starts_with("https://example.test/let-out?client_id="),
        "{sent}"
    );
    let ann = app.sign_up("ann@example.com").await;
    let sent = location(&ann.get(&leaves(&[("id_token_hint", hint)])).await);
    assert!(sent.starts_with("https://example.test/let-out?"), "{sent}");
    let (head, rest) = hint.split_once('.').unwrap();
    let signature = rest.split_once('.').unwrap().1;
    let mut forged = claims(&tokens);
    forged["sub"] = json!(ann.account().await);
    let forged = BASE64_URL_SAFE_NO_PAD.encode(forged.to_string());
    let forged = format!("{head}.{forged}.{signature}");
    let sent = location(&bob.get(&leaves(&[("id_token_hint", &forged)])).await);
    assert!(sent.starts_with("https://example.test/let-out?"), "{sent}");
    bob.get("/api/me").await.ok();
    // Hours later it is still known what it was for.
    app.later(SignedDuration::from_hours(5));
    let gone = bob.get(&leaves(&[("id_token_hint", hint)])).await;
    assert_eq!(location(&gone), format!("{bye}?state=s2"));
    bob.get("/api/me").await.refused(401, "not_signed_in");
    // Somewhere the system did not say nobody is sent.
    let wrong = [
        ("id_token_hint", hint),
        ("post_logout_redirect_uri", "https://evil.example/"),
    ];
    let sent = location(
        &bob.get(&format!("/api/oauth/sign-out?{}", query(&wrong)))
            .await,
    );
    assert_eq!(sent, "https://example.test/let-out?done=1");
    // Asked, he says yes.
    let yes = json!({"client_id": books.id, "post_logout_redirect_uri": bye, "state": "s2"});
    let left = ann.post("/api/oauth/sign-out/yes", yes).await.ok();
    assert_eq!(left["redirect"], format!("{bye}?state=s2"));
    ann.get("/api/me").await.refused(401, "not_signed_in");
}

#[tokio::test]
async fn another_key_signs_after_a_time_and_whoever_kept_the_list_knows_it() {
    let app = start(&[]).await;
    let bob = app.sign_up("bob@example.com").await;
    let books = books(&app, json!({})).await;
    let list = async || {
        let all = app.anyone().get("/api/oauth/jwks").await.ok();
        let all = all["keys"].as_array().unwrap().iter();
        all.map(|key| key["kid"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let signs = async || {
        let tokens = books.signs_in(&app, &bob, &[]).await;
        let (head, _) = inside(tokens["id_token"].as_str().unwrap());
        head["kid"].as_str().unwrap().to_owned()
    };
    let first = signs().await;
    assert_eq!(list().await, [&*first]);
    let mut seen: std::collections::HashSet<String> = list().await.into_iter().collect();
    let mut signed = vec![first.clone()];
    app.later(SignedDuration::from_hours(88 * 24));
    for _ in 0..12 {
        app.later(SignedDuration::from_hours(12));
        app.round_until("provider.keys", || true).await;
        let now = signs().await;
        // Whoever fetched the list half a day ago knows it.
        assert!(seen.contains(&now), "{now}");
        seen = list().await.into_iter().collect();
        if signed.last() != Some(&now) {
            assert!(seen.contains(signed.last().unwrap()));
            signed.push(now);
        }
    }
    assert_eq!(signed.len(), 2, "{signed:?}");
    assert_eq!(list().await, [&*signed[1]]);
    let kept = "SELECT count(*) FROM roka_oauth.key WHERE secret IS NOT NULL";
    assert_eq!(app.sql::<i64>(kept, &[]).await, [1]);
    // Where one got out, nothing it signed is known from now on.
    let cx = app.context();
    let work = |tx| async move { roka::provider::renew_signing(&tx).await };
    cx.transaction(&Caller::system("test"), &Action::new("test"), work)
        .await
        .unwrap();
    let now = signs().await;
    assert_ne!(now, signed[1]);
    assert_eq!(list().await, [now]);
}

/// The one of ours that signs people in elsewhere takes what we give as it takes what others give.
#[tokio::test]
async fn our_own_client_signs_in_by_it() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ours = format!("http://{}", listener.local_addr().unwrap());
    let firm = start(&[("APP_PUBLIC_URL", &ours)]).await;
    let router = firm.router();
    tokio::spawn(async move { axum::serve(listener, router).await });
    let bob = firm.sign_up("bob@example.com").await;
    let id = bob.account().await;
    let back = "https://example.test/api/auth/with/firm/callback";
    let books = books(&firm, json!({"redirect_uris": [back]})).await;
    let settings = [
        ("APP_OIDC", "firm"),
        ("APP_OIDC_FIRM_ISSUER", &ours),
        ("APP_OIDC_FIRM_CLIENT_ID", &books.id),
        (
            "APP_OIDC_FIRM_CLIENT_SECRET",
            books.secret.as_deref().unwrap(),
        ),
        ("APP_OIDC_FIRM_TRUST_ADDRESS", "yes"),
        ("APP_REGISTRATION", "open"),
    ];
    let there = TestApp::start(shop::app(), &settings).await;
    let browser = there.anyone();
    let go = location(&browser.get("/api/auth/with/firm/start?next=/orders").await);
    let sent = location(&bob.get(go.strip_prefix(&ours).unwrap()).await);
    let end = location(
        &browser
            .get(sent.strip_prefix("https://example.test").unwrap())
            .await,
    );
    assert_eq!(end, "/orders");
    let logins = browser.get("/api/me/logins").await.ok();
    assert!(!logins[0]["since"].is_null(), "{logins}");
    let known: Vec<String> = there
        .sql("SELECT subject FROM roka_accounts.identity", &[])
        .await;
    assert_eq!(known, [id]);
}
