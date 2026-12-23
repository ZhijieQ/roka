//! Somebody else who vouches for people, the login of a company or Google's, as far as a test needs it: it says of whoever comes
//! what the test has it say, signed by a key of its own.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use axum::{
    Json, Router,
    extract::State,
    routing::{get, post},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};

use crate::Client;

/// What it is called by the system: its client.
pub const CLIENT: &str = "test-system";

pub struct Company {
    /// What it is called in the settings and in addresses.
    pub name: &'static str,
    /// Its address, which is what it calls itself.
    pub at: String,
    key: EncodingKey,
    says: Mutex<Value>,
    /// It says the address is seen to be his.
    verifies: AtomicBool,
    /// It says when he last showed who he is, and says that it does.
    times: AtomicBool,
}

impl Company {
    /// The only one there is, `firm`.
    pub async fn start() -> Arc<Self> {
        Self::called("firm").await
    }

    /// Listens at an address of its own on this machine.
    pub async fn called(name: &'static str) -> Arc<Self> {
        let pair = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap();
        let der = pair.to_pkcs8v1().unwrap();
        let public = pair.public_key().as_ref().to_vec();
        let part = |b: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(b);
        let jwk = json!({"kty": "EC", "crv": "P-256", "alg": "ES256", "x": part(&public[1..33]), "y": part(&public[33..])});
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let company = Arc::new(Self {
            name,
            at: at.clone(),
            key: EncodingKey::from_ec_der(der.as_ref()),
            says: Mutex::default(),
            verifies: AtomicBool::new(true),
            times: AtomicBool::new(true),
        });
        let said = json!({"issuer": at, "authorization_endpoint": format!("{at}/go"), "token_endpoint": format!("{at}/token"), "jwks_uri": format!("{at}/keys")});
        let said = async move |State(c): State<Arc<Self>>| {
            let mut said = said;
            if !c.times.load(Ordering::Relaxed) {
                said["claims_supported"] = json!(["sub", "email"]);
            }
            Json(said)
        };
        let keys = json!({"keys": [jwk]});
        let token = async |State(c): State<Arc<Self>>| {
            let says = c
                .says
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let token = encode(&Header::new(Algorithm::ES256), &says, &c.key).unwrap();
            Json(json!({"id_token": token}))
        };
        let app = Router::new()
            .route("/.well-known/openid-configuration", get(said))
            .route("/keys", get(async move || Json(keys)))
            .route("/token", post(token))
            .with_state(company.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        company
    }

    /// Whether it says, from now on, that it has seen to it that the address is his; where not, it says nothing of it.
    pub fn verifies(&self, yes: bool) {
        self.verifies.store(yes, Ordering::Relaxed);
    }

    /// From now on it does not say when he last showed who he is, nor do its own words about itself: as Google's do not.
    pub fn tells_no_times(&self) {
        self.times.store(false, Ordering::Relaxed);
    }

    /// The settings of a system that these vouch for people to, with more for each of them: `("TRUST_ADDRESS", "yes")`.
    pub fn settings(all: &[(&Self, &[(&str, &str)])]) -> Vec<(String, String)> {
        let names: Vec<&str> = all.iter().map(|(one, _)| one.name).collect();
        let mut settings = vec![("APP_OIDC".to_owned(), names.join(","))];
        for (one, more) in all {
            let usual = [
                ("ISSUER", one.at.as_str()),
                ("CLIENT_ID", CLIENT),
                ("CLIENT_SECRET", "secret"),
            ];
            let its = usual.iter().chain(*more);
            settings.extend(its.map(|(what, value)| {
                let name = format!("APP_OIDC_{}_{what}", one.name.to_uppercase());
                (name, (*value).to_owned())
            }));
        }
        settings
    }

    /// Takes somebody there and back as the one with this number and address; gives where he is sent at the end.
    pub async fn sign_in(&self, who: &Client, subject: &str, address: &str, start: &str) -> String {
        let there = format!("/api/auth/with/{}/start{start}", self.name);
        self.take(who, subject, address, &there).await
    }

    /// The same from the address he was told to go to for it, as when he ties himself.
    pub async fn take(&self, who: &Client, subject: &str, address: &str, start: &str) -> String {
        let gone = who.get(start).await;
        assert_eq!(gone.status, 303, "{}", gone.body);
        let to = gone
            .headers
            .get("location")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let asked = |name: &str| {
            let from = to.split_once(&format!("{name}=")).unwrap().1;
            from.split('&').next().unwrap().to_owned()
        };
        #[allow(
            clippy::disallowed_methods,
            reason = "what the company says is by the clock on the wall, whatever the system's is turned to"
        )]
        let now = jiff::Timestamp::now().as_second();
        let mut says = json!({"iss": self.at, "aud": CLIENT, "sub": subject, "email": address, "nonce": asked("nonce"), "exp": now + 60, "iat": now, "auth_time": now});
        if self.verifies.load(Ordering::Relaxed) {
            says["email_verified"] = json!(true);
        }
        *self.says.lock().unwrap_or_else(PoisonError::into_inner) = says;
        let back = who
            .get(&format!(
                "/api/auth/with/{}/callback?code=c&state={}",
                self.name,
                asked("state")
            ))
            .await;
        assert_eq!(back.status, 303, "{}", back.body);
        back.headers
            .get("location")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    }
}
