//! Logging in where somebody else knows who he is: the one login of a company, as OpenID Connect has it, by the way of a code
//! with a proof (PKCE) and no other. What comes back is believed only when it is signed by a key of that one, meant for us, not
//! over, and the answer to what was asked.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header,
    jwk::{Jwk, JwkSet},
};
use roka_calls::{Failed, No, Side, on_the_way};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value as Json};
use sha2::{Digest, Sha256};
use url::{Url, form_urlencoded};

/// Those with a pair of keys: a signature by a secret that both have is worth nothing here.
const SIGNED_BY: [Algorithm; 6] = [
    Algorithm::RS256,
    Algorithm::PS256,
    Algorithm::ES256,
    Algorithm::ES384,
    Algorithm::EdDSA,
    Algorithm::RS512,
];
/// What is known of the other side is asked anew after so long, while everybody goes on by what it said before; and when a key turns
/// up that is not known, though no more often than that.
const KNOWN_FOR: Duration = Duration::from_hours(1);
const NOT_AGAIN_FOR: Duration = Duration::from_secs(10);
/// What it said so long ago is not gone by any more, though it does not answer.
const GOOD_FOR: Duration = Duration::from_hours(24);
/// Where it did not answer, whoever comes within so long is told so at once: they do not wait for it one after the other.
const AWAY_FOR: Duration = Duration::from_secs(5);
/// Two clocks are never the same.
const APART: u64 = 60;

/// How to reach the one who vouches.
#[derive(Clone)]
pub struct Settings {
    /// As it calls itself, such as `https://login.example.com/realms/firm`.
    pub issuer: String,
    pub client: String,
    pub secret: String,
    /// Which of what it says is the login here: `email`, `preferred_username`.
    pub login: String,
}

pub struct Oidc {
    set: Settings,
    known: Arc<Known>,
}

/// What is known of the other side, and how it is asked.
struct Known {
    issuer: String,
    http: reqwest::Client,
    side: Side,
    /// Whoever asks it what it is: one at a time.
    asking: Arc<tokio::sync::Mutex<()>>,
    said: Mutex<(Option<(Instant, Arc<Other>)>, Option<(Instant, String)>)>,
}

/// What the other side says of itself.
struct Other {
    said: Said,
    keys: JwkSet,
}

#[derive(Deserialize)]
struct Said {
    issuer: String,
    authorization_endpoint: Url,
    token_endpoint: Url,
    jwks_uri: Url,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Vec<String>,
    claims_supported: Option<Vec<String>>,
}

/// What is asked, kept by us until he comes back.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Asked {
    /// The address of ours he is sent back to.
    back: String,
    nonce: String,
    proof: String,
    /// He is to show anew who he is, though he is logged in there; since when, in seconds.
    anew: Option<u64>,
}

/// Who he is, as he who vouches for him says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    /// Never given to another.
    pub subject: String,
    /// What he is called there, for his login here.
    pub login: String,
    /// It says it has seen to it that the login is his: of an address, `email_verified` is true. Nothing else is.
    pub verified: bool,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    nonce: Option<String>,
    azp: Option<String>,
    aud: Json,
    auth_time: Option<u64>,
    #[serde(flatten)]
    more: Map<String, Json>,
}

impl Oidc {
    pub fn new(set: Settings) -> Result<Self> {
        let issuer = Url::parse(&set.issuer).context("the issuer is no address")?;
        let near = matches!(issuer.host_str(), Some("127.0.0.1" | "localhost"));
        ensure!(
            issuer.scheme() == "https" || near,
            "the issuer is asked over https only"
        );
        let http = reqwest::Client::builder()
            .http1_only()
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let known = Arc::new(Known {
            issuer: set.issuer.clone(),
            http,
            side: Side::new("oidc", Duration::from_secs(10)),
            asking: Arc::default(),
            said: Mutex::default(),
        });
        Ok(Self { set, known })
    }

    /// Who vouches: what the one it says it is of is bound to.
    pub fn issuer(&self) -> &str {
        &self.set.issuer
    }

    /// Whether it can say that he showed anew who he is: it gives the time he did, unless what it says of itself leaves that out.
    pub async fn shows_anew(&self) -> bool {
        // Where it does not answer that is told to whoever goes there.
        self.known.other().await.map_or(true, |other| {
            let claims = other.said.claims_supported.as_ref();
            claims.is_none_or(|all| all.iter().any(|claim| claim == "auth_time"))
        })
    }

    /// Where to send him, and what to keep until he is back, at `back` with this `state`: whoever takes him in there sees to it that
    /// it is the one he left with. `anew`: he has to show who he is there once more.
    pub async fn way(&self, back: &str, state: &str, anew: bool) -> Result<(Url, Asked)> {
        let other = self.known.other().await?;
        let asked = Asked {
            back: back.to_owned(),
            nonce: random(),
            proof: random(),
            anew: anew.then(now),
        };
        let mut to = other.said.authorization_endpoint.clone();
        let proof = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(asked.proof.as_bytes()));
        to.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.set.client)
            .append_pair("redirect_uri", back)
            .append_pair("scope", "openid email profile")
            .append_pair("state", state)
            .append_pair("nonce", &asked.nonce)
            .append_pair("code_challenge", &proof)
            .append_pair("code_challenge_method", "S256");
        if anew {
            to.query_pairs_mut()
                .append_pair("prompt", "login")
                .append_pair("max_age", "0");
        }
        Ok((to, asked))
    }

    /// Who he is who came back with this code. An error says what did not fit; he need not know.
    pub async fn who(&self, asked: &Asked, code: &str) -> Result<Who> {
        let other = self.known.other().await?;
        let token = self.token(&other.said, asked, code).await?;
        let kid = decode_header(&token).context("the token")?.kid;
        let claims = match key(&other.keys, kid.as_deref()) {
            Some(key) => self.read(&token, key)?,
            None => {
                let other = self.known.anew(NOT_AGAIN_FOR).await?;
                let key = key(&other.keys, kid.as_deref());
                self.read(
                    &token,
                    key.context("the token is signed by a key nobody knows")?,
                )?
            }
        };
        ensure!(
            claims.nonce.as_ref() == Some(&asked.nonce),
            "the token was not made for this login"
        );
        let several = claims.aud.as_array().is_some_and(|all| all.len() > 1);
        let ours = claims
            .azp
            .as_ref()
            .map_or(!several, |azp| *azp == self.set.client);
        ensure!(ours, "the token was made for another");
        if let Some(since) = asked.anew {
            let shown = claims
                .auth_time
                .context("the token does not say when he showed who he is")?;
            ensure!(shown + APART >= since, "he did not show anew who he is");
        }
        ensure!(!claims.sub.is_empty(), "the token is of nobody");
        let claim = self.set.login.as_str();
        let login = claims
            .more
            .get(claim)
            .and_then(Json::as_str)
            .unwrap_or_default();
        ensure!(!login.is_empty(), "the token has no {claim}");
        // Where it says nothing of it, nobody has seen to it.
        let verified =
            claim == "email" && claims.more.get("email_verified") == Some(&Json::Bool(true));
        Ok(Who {
            subject: claims.sub,
            login: login.to_owned(),
            verified,
        })
    }

    fn read(&self, token: &str, key: &Jwk) -> Result<Claims> {
        let by = decode_header(token).context("the token")?.alg;
        ensure!(SIGNED_BY.contains(&by), "the token is signed by {by:?}");
        // Of a key that says what it is for nothing else is taken.
        let for_it = key
            .common
            .key_algorithm
            .is_none_or(|a| a.to_string() == format!("{by:?}"));
        ensure!(
            for_it,
            "the token is signed in another way than its key is for"
        );
        let mut fits = Validation::new(by);
        fits.leeway = APART;
        fits.set_issuer(&[&self.set.issuer]);
        fits.set_audience(&[&self.set.client]);
        fits.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        fits.validate_nbf = true;
        let key = DecodingKey::from_jwk(key).context("its key")?;
        Ok(decode::<Claims>(token, &key, &fits)
            .context("the token")?
            .claims)
    }

    async fn token(&self, said: &Said, asked: &Asked, code: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct Given {
            id_token: String,
        }
        let ways = &said.token_endpoint_auth_methods_supported;
        let basic = ways.is_empty() || ways.iter().any(|w| w == "client_secret_basic");
        let form = {
            let mut form = form_urlencoded::Serializer::new(String::new());
            form.append_pair("grant_type", "authorization_code")
                .append_pair("code", code)
                .append_pair("redirect_uri", &asked.back)
                .append_pair("code_verifier", &asked.proof);
            if !basic {
                form.append_pair("client_id", &self.set.client)
                    .append_pair("client_secret", &self.set.secret);
            }
            form.finish()
        };
        // Once: a code is good for one time only.
        let known = &self.known;
        let given: Given = known
            .ask(1, || {
                let ask = known.http.post(said.token_endpoint.clone());
                let ask = ask.header("content-type", "application/x-www-form-urlencoded");
                let ask = ask.body(form.clone());
                if basic {
                    let plain =
                        |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
                    ask.basic_auth(plain(&self.set.client), Some(plain(&self.set.secret)))
                } else {
                    ask
                }
            })
            .await
            .context("the token")?;
        Ok(given.id_token)
    }
}

impl Known {
    fn said(&self) -> MutexGuard<'_, (Option<(Instant, Arc<Other>)>, Option<(Instant, String)>)> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What it said, if that is younger than so.
    fn younger(&self, than: Duration) -> Option<Arc<Other>> {
        let said = self.said();
        let (at, other) = said.0.as_ref()?;
        (at.elapsed() < than).then(|| other.clone())
    }

    /// What it says of itself. Only who comes before it was ever asked waits for it.
    async fn other(self: &Arc<Self>) -> Result<Arc<Other>> {
        if let Some(other) = self.younger(KNOWN_FOR) {
            return Ok(other);
        }
        let Some(other) = self.younger(GOOD_FOR) else {
            return self.anew(KNOWN_FOR).await;
        };
        let turn = self.asking.clone().try_lock_owned();
        if let (Ok(turn), None) = (turn, self.away()) {
            let this = self.clone();
            tokio::spawn(async move {
                let _turn = turn;
                if let Err(error) = this.look().await {
                    tracing::warn!(
                        issuer = this.issuer,
                        error = format!("{error:#}"),
                        "who vouches for people does not say what it is; gone by what it said before"
                    );
                }
            });
        }
        Ok(other)
    }

    /// Why it did not answer just now.
    fn away(&self) -> Option<String> {
        let said = self.said();
        let (at, why) = said.1.as_ref()?;
        (at.elapsed() < AWAY_FOR).then(|| why.clone())
    }

    /// What it says now, unless it was asked within so long.
    async fn anew(&self, within: Duration) -> Result<Arc<Other>> {
        let _turn = self.asking.lock().await;
        if let Some(other) = self.younger(within) {
            return Ok(other);
        }
        if let Some(why) = self.away() {
            bail!(why);
        }
        self.look().await
    }

    async fn look(&self) -> Result<Arc<Other>> {
        let looked = self.asks().await.map(Arc::new);
        let mut said = self.said();
        match &looked {
            Ok(other) => *said = (Some((Instant::now(), other.clone())), None),
            Err(error) => said.1 = Some((Instant::now(), format!("{error:#}"))),
        }
        looked
    }

    async fn asks(&self) -> Result<Other> {
        let at = format!(
            "{}/.well-known/openid-configuration",
            self.issuer.trim_end_matches('/')
        );
        let at = Url::parse(&at)?;
        let said: Said = self
            .ask(2, || self.http.get(at.clone()))
            .await
            .context("who it is")?;
        ensure!(
            said.issuer == self.issuer,
            "it calls itself {}, not {}",
            said.issuer,
            self.issuer
        );
        let keys: JwkSet = self
            .ask(2, || self.http.get(said.jwks_uri.clone()))
            .await
            .context("its keys")?;
        Ok(Other { said, keys })
    }

    async fn ask<O: DeserializeOwned>(
        &self,
        tries: u32,
        ask: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<O> {
        let made = || {
            let asked = ask();
            async {
                let got = asked.send().await.map_err(on_the_way)?;
                let status = got.status();
                let all = got.bytes().await.map_err(on_the_way)?;
                if status.is_success() {
                    Ok(all)
                } else if status.is_server_error() {
                    Err(No::Unknown(status.to_string()))
                } else {
                    // Its code for why, without what else it says.
                    let said: Json = serde_json::from_slice(&all).unwrap_or_default();
                    let why = said["error"].as_str().unwrap_or_default().chars().take(60);
                    Err(No::Refused(format!("{status} {}", why.collect::<String>())))
                }
            }
        };
        let again = |failed: &Failed<String>| !matches!(failed, Failed::Refused(_));
        match self.side.retry(None, tries, again, made).await {
            Ok(all) => serde_json::from_slice(&all).context("what it answers is something else"),
            Err(failed) => bail!("{failed}"),
        }
    }
}

/// The key a token says it is signed by; where it does not say, the only one there is.
fn key<'a>(keys: &'a JwkSet, kid: Option<&str>) -> Option<&'a Jwk> {
    match kid {
        Some(kid) => keys.find(kid),
        None => keys.keys.first().filter(|_| keys.keys.len() == 1),
    }
}

fn random() -> String {
    BASE64_URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

#[allow(
    clippy::disallowed_methods,
    reason = "what the other side says is by the clock on the wall, whatever ours is turned to"
)]
fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex as Held, atomic::Ordering::Relaxed};

    use super::*;
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
    use axum::{
        Json as Body, Router,
        extract::State,
        routing::{get, post},
    };
    use jsonwebtoken::{EncodingKey, Header, encode};
    use serde_json::json;

    const BACK: &str = "https://us.example/back";

    /// One who vouches, whose answers a test can change.
    struct Stand {
        /// It answers nothing but that it cannot, and how often it was asked what it is.
        broken: std::sync::atomic::AtomicBool,
        looked: std::sync::atomic::AtomicU32,
        claims_supported: Held<Json>,
        at: String,
        pair: Vec<u8>,
        claims: Held<Json>,
        header: Held<Header>,
        asked: Held<Vec<String>>,
        keys: Held<Json>,
    }

    fn pair() -> (Vec<u8>, Json) {
        let pair = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap();
        let key = pair.public_key().as_ref();
        let part = |b: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(b);
        let jwk = json!({"kty": "EC", "crv": "P-256", "alg": "ES256", "kid": "one", "use": "sig", "x": part(&key[1..33]), "y": part(&key[33..])});
        (pair.to_pkcs8v1().unwrap().as_ref().to_vec(), jwk)
    }

    async fn stand() -> (Arc<Stand>, Oidc) {
        let (pair, jwk) = pair();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some("one".to_owned());
        let stand = Arc::new(Stand {
            broken: false.into(),
            looked: 0.into(),
            claims_supported: Held::default(),
            at: at.clone(),
            pair,
            claims: Held::default(),
            header: Held::new(header),
            asked: Held::default(),
            keys: Held::new(json!({"keys": [jwk]})),
        });
        type S = State<Arc<Stand>>;
        let app = Router::new()
            .route("/.well-known/openid-configuration", get(async |State(s): S| {
                let at = &s.at;
                s.looked.fetch_add(1, Relaxed);
                tokio::time::sleep(Duration::from_millis(20)).await;
                if s.broken.load(Relaxed) {
                    return Err(axum::http::StatusCode::BAD_GATEWAY);
                }
                let claims = s.claims_supported.lock().unwrap().clone();
                Ok(Body(json!({"issuer": at, "authorization_endpoint": format!("{at}/go?x=1"), "token_endpoint": format!("{at}/token"), "jwks_uri": format!("{at}/keys"), "claims_supported": claims})))
            }))
            .route("/keys", get(async |State(s): S| Body(s.keys.lock().unwrap().clone())))
            .route("/token", post(async |State(s): S, body: String| {
                s.asked.lock().unwrap().push(body);
                let key = EncodingKey::from_ec_der(&s.pair);
                let token = encode(&s.header.lock().unwrap(), &*s.claims.lock().unwrap(), &key).unwrap();
                Body(json!({"id_token": token}))
            }))
            .with_state(stand.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        let oidc = Oidc::new(Settings {
            issuer: at,
            client: "us".to_owned(),
            secret: "s:3".to_owned(),
            login: "email".to_owned(),
        });
        (stand, oidc.unwrap())
    }

    fn good(s: &Stand, asked: &Asked) -> Json {
        json!({"iss": s.at, "aud": "us", "sub": "77", "exp": now() + 300, "nonce": asked.nonce, "email": "ann@firm.example", "email_verified": true})
    }

    #[tokio::test]
    async fn who_comes_back_is_who_he_is_said_to_be() {
        let (s, oidc) = stand().await;
        let (to, asked) = oidc.way(BACK, "s1", false).await.unwrap();
        let has = |name: &str| {
            to.query_pairs()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.into_owned())
        };
        assert_eq!(
            (has("x").unwrap(), has("state").unwrap()),
            ("1".to_owned(), "s1".to_owned())
        );
        assert_eq!(has("code_challenge_method").unwrap(), "S256");
        assert!(has("prompt").is_none());
        *s.claims.lock().unwrap() = good(&s, &asked);
        let who = oidc.who(&asked, "c0de").await.unwrap();
        assert_eq!(
            (who.subject.as_str(), who.login.as_str()),
            ("77", "ann@firm.example")
        );
        let sent = s.asked.lock().unwrap().pop().unwrap();
        assert!(
            sent.contains("code=c0de") && sent.contains(&format!("code_verifier={}", asked.proof))
        );
    }

    /// Each thing that is looked at, wrong by itself.
    #[tokio::test]
    async fn nothing_that_does_not_fit_is_believed() {
        let (s, oidc) = stand().await;
        let (_, asked) = oidc.way(BACK, "s1", false).await.unwrap();
        for (claim, wrong, why) in [
            ("iss", json!("https://other.example"), "InvalidIssuer"),
            ("aud", json!("them"), "InvalidAudience"),
            ("aud", json!(["us", "them"]), "made for another"),
            ("azp", json!("them"), "made for another"),
            ("exp", json!(now() - 120), "ExpiredSignature"),
            ("exp", Json::Null, ""),
            ("nbf", json!(now() + 600), "ImmatureSignature"),
            ("nonce", json!("of before"), "not made for this login"),
            ("nonce", Json::Null, "not made for this login"),
            ("sub", json!(""), "of nobody"),
            ("email", Json::Null, "has no email"),
        ] {
            let mut claims = good(&s, &asked);
            if wrong.is_null() {
                claims.as_object_mut().unwrap().remove(claim);
            } else {
                claims[claim] = wrong.clone();
            }
            *s.claims.lock().unwrap() = claims;
            let said = format!("{:#}", oidc.who(&asked, "c").await.unwrap_err());
            assert!(said.contains(why), "{claim} {wrong}: {said}");
        }
        // An address is seen to only where it says so; false or nothing is not.
        for (said, verified) in [
            (json!(true), true),
            (json!(false), false),
            (Json::Null, false),
        ] {
            let mut claims = good(&s, &asked);
            if said.is_null() {
                claims.as_object_mut().unwrap().remove("email_verified");
            } else {
                claims["email_verified"] = said.clone();
            }
            *s.claims.lock().unwrap() = claims;
            let who = oidc.who(&asked, "c").await.unwrap();
            assert_eq!(who.verified, verified, "email_verified {said}");
        }
        // Signed by another key of the same name, by one nobody knows, by a secret, or by nothing.
        *s.claims.lock().unwrap() = good(&s, &asked);
        let known = std::mem::replace(&mut *s.keys.lock().unwrap(), json!({"keys": [pair().1]}));
        oidc.known.said().0.take();
        let said = oidc.who(&asked, "c").await.unwrap_err();
        assert!(format!("{said:#}").contains("InvalidSignature"), "{said:#}");
        *s.keys.lock().unwrap() = known;
        s.header.lock().unwrap().kid = Some("two".to_owned());
        oidc.known.said().0.take();
        let said = oidc.who(&asked, "c").await.unwrap_err();
        assert!(format!("{said:#}").contains("nobody knows"), "{said:#}");
        let by_secret = encode(
            &Header::new(Algorithm::HS256),
            &good(&s, &asked),
            &EncodingKey::from_secret(b"s:3").unwrap(),
        )
        .unwrap();
        let keys: JwkSet = serde_json::from_value(s.keys.lock().unwrap().clone()).unwrap();
        let said = oidc.read(&by_secret, &keys.keys[0]).err().unwrap();
        assert!(format!("{said:#}").contains("HS256"), "{said:#}");
        let part = |v: Json| BASE64_URL_SAFE_NO_PAD.encode(v.to_string());
        let by_nothing = format!(
            "{}.{}.",
            part(json!({"alg": "none"})),
            part(good(&s, &asked))
        );
        assert!(oidc.read(&by_nothing, &keys.keys[0]).is_err());
    }

    #[tokio::test]
    async fn who_is_to_show_it_anew_has_to() {
        let (s, oidc) = stand().await;
        let (to, asked) = oidc.way(BACK, "s1", true).await.unwrap();
        assert!(to.query().unwrap().contains("prompt=login&max_age=0"));
        for (at, fits) in [
            (Some(now()), true),
            (Some(now() - 600), false),
            (None, false),
        ] {
            let mut claims = good(&s, &asked);
            if let Some(at) = at {
                claims["auth_time"] = json!(at);
            }
            *s.claims.lock().unwrap() = claims;
            assert_eq!(oidc.who(&asked, "c").await.is_ok(), fits, "{at:?}");
        }
        let far = Settings {
            issuer: "http://login.example".to_owned(),
            ..oidc.set.clone()
        };
        assert!(Oidc::new(far).is_err(), "in the open");
    }

    /// That it does not answer for a while is nobody's matter who comes in meanwhile, and once it does it is asked once.
    #[tokio::test]
    async fn what_it_said_before_does_while_it_does_not_answer() {
        let (s, oidc) = stand().await;
        s.broken.store(true, Relaxed);
        let all = || futures_util::future::join_all((0..20).map(|_| oidc.way(BACK, "s1", false)));
        assert!(all().await.iter().all(Result::is_err));
        // Each try of a call counts: no more than those of one who asks.
        assert!(s.looked.swap(0, Relaxed) <= 2);
        s.broken.store(false, Relaxed);
        oidc.known.said().1.take();
        assert!(all().await.iter().all(Result::is_ok));
        assert_eq!(s.looked.swap(0, Relaxed), 1);
        // An hour later: they go by what it said, and it is asked behind them.
        let turn = |back: Duration| {
            let mut said = oidc.known.said();
            said.0.as_mut().unwrap().0 = Instant::now().checked_sub(back).unwrap();
            said.1 = None;
        };
        for broken in [true, false] {
            s.broken.store(broken, Relaxed);
            turn(KNOWN_FOR);
            assert!(all().await.iter().all(Result::is_ok), "broken {broken}");
            let _done = oidc.known.asking.lock().await;
            assert!(s.looked.swap(0, Relaxed) > 0);
            assert_eq!(oidc.known.younger(KNOWN_FOR).is_none(), broken);
        }
    }

    /// Google does not say when somebody showed who he is: nobody is sent there for it.
    #[tokio::test]
    async fn whether_it_can_say_he_showed_it_anew_it_says_itself() {
        for (claims, can) in [
            (Json::Null, true),
            (json!(["sub", "email", "auth_time"]), true),
            (json!(["sub", "email"]), false),
        ] {
            let (s, oidc) = stand().await;
            *s.claims_supported.lock().unwrap() = claims;
            assert_eq!(oidc.shows_anew().await, can);
        }
    }
}
