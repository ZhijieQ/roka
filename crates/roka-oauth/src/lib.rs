//! Whom a person lets in by his account here, by the one way of OAuth 2.1 with PKCE: the program of an AI assistant, to do things for
//! him by the tools he gave it, and another system he signs in to (OpenID Connect), which is told who he is and can do nothing here.
//! What they hold is a row of the sessions ([`roka_accounts::let_in_system`], [`roka_accounts::let_in_assistant`]): what ends his
//! sessions ends these.
//!
//! The protocol is written here: of the standards it is the smallest part that is safe (code with PKCE, exact addresses, tokens that
//! are looked up), on the accounts, sessions, second factors and audit that are here anyway.

extern crate roka_core as roka;

mod asking;
mod clients;
mod ends;
mod keys;
mod meta;
mod mine;
mod systems;
mod token;
mod who;

use std::{sync::Arc, time::Duration};

use axum::{
    Router,
    routing::{get as axum_get, post as axum_post},
};
use jiff::SignedDuration;
use roka_core::{Leaves, Permission, Round, Tx, WhoTheyAre};
use roka_web::{Module, PUBLIC, SIGNED_IN, delete, get, post, put};

pub use clients::Client;
pub use ends::SERVICE;
pub use keys::{SEALED, renew_signing};

/// To say which systems people sign in to by their account here.
pub const MANAGE: Permission = Permission::new(
    "provider.manage",
    "Say which other systems people sign in to by their account here, and who may",
);

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Set = roka_core::migrations!("migrations", "oauth");

/// Whom a system lets be let in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Serves {
    Assistants,
    Systems,
    Both,
}

const TOKEN: &[&str] = &[
    "grant_type",
    "client_id",
    "client_secret",
    "code",
    "code_verifier",
    "redirect_uri",
    "refresh_token",
    "scope",
];
const SIGN_IN: &[&str] = &[
    "client_id",
    "redirect_uri",
    "response_type",
    "scope",
    "state",
    "nonce",
    "code_challenge",
    "code_challenge_method",
    "prompt",
    "max_age",
];
const SIGN_OUT: &[&str] = &[
    "id_token_hint",
    "client_id",
    "post_logout_redirect_uri",
    "state",
];
/// What is wrong with what a program asks for.
const ASKING: [&str; 5] = [
    "asked_too_long_ago",
    "challenge_method_unknown",
    "client_unknown",
    "redirect_unknown",
    "system_off",
];

/// What both have in common, and what each has of its own.
pub fn modules(serves: Serves) -> Vec<Module> {
    let common = common(serves);
    let mut all = vec![match serves {
        Serves::Systems => common,
        Serves::Assistants | Serves::Both => with_assistants(common),
    }];
    if serves != Serves::Assistants {
        all.push(systems());
    }
    all
}

fn common(serves: Serves) -> Module {
    let (known, token) = match serves {
        Serves::Systems => (
            axum_get(meta::configuration),
            axum_post(token::token_of_systems),
        ),
        Serves::Assistants | Serves::Both => {
            (axum_get(meta::with_assistants), axum_post(token::token))
        }
    };
    Module::new("oauth")
        .standard(
            Router::new()
                .route("/.well-known/oauth-authorization-server", known)
                .route("/api/oauth/token", token),
        )
        .opened_by_browsers(Router::new().route("/api/oauth/sign-in", axum_get(asking::sign_in)))
        .describes(
            "GET /.well-known/oauth-authorization-server",
            meta::described(
                "oauth.server",
                "Where one asks to be let in (RFC 8414).",
                &[],
            ),
        )
        .describes(
            "POST /api/oauth/token",
            meta::described(
                "oauth.token",
                "A code, or a token to renew by, for tokens (OAuth 2.1).",
                TOKEN,
            ),
        )
        .describes(
            "GET /api/oauth/sign-in",
            meta::described_as_a_way(
                "oauth.sign_in",
                "Where a program has a person's browser come, to be let in by him.",
                SIGN_IN,
            ),
        )
        .round(Round::every(
            Duration::from_mins(10),
            "oauth.forget_codes",
            asking::forget_codes,
        ))
        .routes([
            get("/api/oauth/authorize", SIGNED_IN, asking::asked)
                .as_himself()
                .refuses(&ASKING)
                .named("asked"),
            post("/api/oauth/authorize", SIGNED_IN, asking::yes)
                .as_himself()
                .always("it lets somebody in")
                .refuses(&ASKING)
                .refuses(&["not_let_in"])
                .named("yes")
                .repeatable("a code more, good once, does no harm"),
            post("/api/oauth/authorize/no", SIGNED_IN, asking::no)
                .as_himself()
                .refuses(&ASKING)
                .always("nothing is done")
                .named("no")
                .repeatable("nothing is done"),
        ])
}

fn with_assistants(common: Module) -> Module {
    common
        .round(Round::every(
            Duration::from_hours(1),
            "assistants.forget_clients",
            clients::forget_clients,
        ))
        .routes([post("/api/oauth/register", PUBLIC, clients::register)
            .always("it lets somebody in")
            .named("register")
            .at_most(20, SignedDuration::from_hours(1))
            .repeatable("it is known twice, and what nobody lets in is let go of")])
}

fn systems() -> Module {
    let standard = Router::new()
        .route(
            "/.well-known/openid-configuration",
            axum_get(meta::configuration),
        )
        .route("/api/oauth/jwks", axum_get(meta::jwks))
        .route(
            "/api/oauth/userinfo",
            axum_get(token::who_he_is).post(token::who_he_is),
        );
    let forms = Router::new()
        .route("/api/oauth/sign-in", axum_post(asking::sign_in_by_form))
        .route("/api/oauth/sign-out", axum_post(ends::sign_out_by_form));
    let described = |name: &str, about: &str| meta::described(name, about, &[]);
    let twice = "the same is written twice";
    Module::new("provider")
        .permissions(&[MANAGE])
        .asks_maybe::<WhoTheyAre>()
        .standard(standard)
        .sent_by_browsers(forms)
        .opened_by_browsers(Router::new().route("/api/oauth/sign-out", axum_get(ends::sign_out)))
        .describes(
            "GET /.well-known/openid-configuration",
            described(
                "provider.configuration",
                "Where everything is for a system people sign in to by their account here (OpenID Connect Discovery).",
            ),
        )
        .describes(
            "GET /api/oauth/jwks",
            described("provider.jwks", "The keys to know a signature by (RFC 7517)."),
        )
        .describes(
            "GET /api/oauth/userinfo",
            described("provider.userinfo", "Who he is, for the token in `Authorization`."),
        )
        .describes(
            "POST /api/oauth/userinfo",
            meta::described("provider.userinfo_by_form", "The same by a form.", &["access_token"]),
        )
        .describes(
            "POST /api/oauth/sign-in",
            meta::described_as_a_form("provider.sign_in_by_form"),
        )
        .describes(
            "GET /api/oauth/sign-out",
            meta::described_as_a_way(
                "provider.sign_out",
                "Where another system has a person's browser come, for he signed out there.",
                SIGN_OUT,
            ),
        )
        .describes(
            "POST /api/oauth/sign-out",
            meta::described_as_a_form("provider.sign_out_by_form"),
        )
        .hears(|tx: Tx, left: Arc<Leaves>| async move { mine::leaves(&tx, &left).await })
        .personal(
            "provider.signed_in",
            "Which other systems he signed in to by his account here, and what they were told",
            mine::known,
        )
        .task::<ends::SignedOut>()
        .round(
            Round::every(Duration::from_secs(5), "provider.tell", ends::tell)
                .at_least_every(Duration::from_mins(5)),
        )
        .round(
            Round::every(Duration::from_mins(5), "provider.judge", who::judge_all)
                .at_least_every(Duration::from_mins(15)),
        )
        .round(
            Round::every(Duration::from_hours(1), "provider.keys", keys::change)
                .at_least_every(Duration::from_hours(12)),
        )
        .routes([
            get("/api/oauth/systems", MANAGE, systems::all).named("systems"),
            post("/api/oauth/systems", MANAGE, systems::add)
                .confirmed()
                .shown_once()
                .named("add"),
            put("/api/oauth/systems/{id}", MANAGE, systems::change)
                .confirmed()
                .repeatable(twice)
                .named("change"),
            delete("/api/oauth/systems/{id}", MANAGE, systems::remove)
                .confirmed()
                .named("remove"),
            post("/api/oauth/systems/{id}/secret", MANAGE, systems::another_secret)
                .confirmed()
                .shown_once()
                .refuses(&["no_secret"])
                .named("secret"),
            post("/api/oauth/systems/{id}/turn-off", MANAGE, systems::turn_off)
                .confirmed()
                .always("what lets people in is shut at once")
                .repeatable("off is off")
                .named("turn_off"),
            post("/api/oauth/systems/{id}/turn-on", MANAGE, systems::turn_on)
                .confirmed()
                .repeatable("on is on")
                .named("turn_on"),
            post("/api/oauth/sign-out/yes", SIGNED_IN, ends::yes)
                .as_himself()
                .always("it lets somebody out")
                .before_second_factor()
                .repeatable("who is signed out is signed out already")
                .named("sign_out_yes"),
            get("/api/me/systems", SIGNED_IN, mine::all).named("mine"),
            delete("/api/me/systems/{id}", SIGNED_IN, mine::take_back)
                .always("what he gave he takes back")
                .named("take_back"),
        ])
}
