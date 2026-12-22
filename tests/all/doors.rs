//! Who is let in is decided in one place: a route and a plain axum router say the same to whoever comes, and the tool of an
//! assistant asks what they do.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use axum::{Router, routing::get as axum_get};
use roka::prelude::*;
use roka_testing::{Body, Client, Method, PASSWORD, TestApp, json};

const DO: Permission = Permission::new("doors.do", "Do it");

async fn looks(db: Reader) -> Result<Json<bool>> {
    Ok(Json(db.caller().account.is_some()))
}
async fn does(tx: Tx) -> Result<Json<bool>> {
    Ok(Json(tx.caller().account.is_some()))
}
async fn plain(visit: Visit) -> axum::Json<bool> {
    axum::Json(visit.caller().account.is_some())
}

fn doors() -> App {
    let router = |path: &str| Router::new().route(path, axum_get(plain).post(plain));
    let mut module = Module::new("doors")
        .axum(PUBLIC, router("/plain/public"))
        .axum(SIGNED_IN, router("/plain/signed"))
        .axum(DO, router("/plain/needs"));
    for (path, access) in [
        ("/route/public", PUBLIC),
        ("/route/signed", SIGNED_IN),
        ("/route/needs", DO.into()),
    ] {
        module = module.routes([
            get(path, access, looks).for_assistants("Looks."),
            post(path, access, does).repeatable("nothing is done"),
        ]);
    }
    App::new("doors", "0.1.0").module(module)
}

/// What somebody is told at an address: the status and the code, or whether he was taken for somebody.
async fn told(who: &Client, method: Method, path: &str) -> String {
    let (answer, _) = who.raw(method, path, Body::empty(), "").await;
    match answer.status {
        200 if answer.body == json!(true) => "in".to_owned(),
        200 => "in, as nobody".to_owned(),
        status => format!("{status} {}", answer.code()),
    }
}

#[tokio::test]
async fn a_route_and_a_router_say_the_same_to_whoever_comes() {
    let settings = [
        ("APP_REGISTRATION", "open"),
        ("APP_SECOND_FACTOR", "required"),
    ];
    let app = TestApp::start(doors(), &settings).await;
    let half = app.sign_up("half@example.com").await;
    let over = app.sign_up("over@example.com").await;
    let shown = over.copied();
    let laptop = roka_testing::Device::new("https://example.test");
    // Another session with its second factor ends all others: what this one shows is over.
    let whole = app.anyone().signed_in("over@example.com", PASSWORD).await;
    crate::shop::passkey(&whole, &laptop, "laptop").await;
    let elsewhere = whole.copied().with_header("sec-fetch-site", "cross-site");
    let (tokens, _, _) = crate::shop::let_in(&app, &whole, json!([])).await;
    let bearer = |token: &str| {
        app.anyone()
            .with_header("authorization", &format!("Bearer {token}"))
    };
    let assistant = bearer(tokens["access_token"].as_str().unwrap());
    let made_up = bearer("nothing");
    let nobody = app.anyone();
    let (get, post) = (Method::GET, Method::POST);
    let missing = "403 second_factor_missing";
    let tools = "403 not_allowed";
    let away = "401 not_signed_in";
    // who, how: at what is for all, for whoever is signed in, for whoever holds the permission
    let table = [
        ("nobody", &nobody, &get, ["in, as nobody", away, away]),
        ("nobody", &nobody, &post, ["in, as nobody", away, away]),
        (
            "a session that is over",
            &shown,
            &get,
            ["in, as nobody", away, away],
        ),
        ("a token of nobody's", &made_up, &get, [away, away, away]),
        (
            "no second factor",
            &half,
            &get,
            [missing, missing, "403 not_allowed"],
        ),
        ("signed in", &whole, &get, ["in", "in", "403 not_allowed"]),
        ("signed in", &whole, &post, ["in", "in", "403 not_allowed"]),
        (
            "another site's page",
            &elsewhere,
            &get,
            ["in", "in", "403 not_allowed"],
        ),
        (
            "another site's page",
            &elsewhere,
            &post,
            ["403 cross_site"; 3],
        ),
        ("an assistant", &assistant, &get, [tools; 3]),
    ];
    for (name, who, method, expected) in table {
        for (at, expected) in ["public", "signed", "needs"].into_iter().zip(expected) {
            for sort in ["route", "plain"] {
                let path = format!("/{sort}/{at}");
                let got = told(who, method.clone(), &path).await;
                assert_eq!(got, expected, "{name}: {method} {path}");
            }
        }
    }
}
