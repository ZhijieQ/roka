//! Another system that sends to this one: a payment provider, a carrier, a shop.

use axum::{body::Body, http::Method};
use roka::{core::Context, hooks::signature};
use serde_json::{Value, json};

use crate::{Answer, Client, TestApp};

/// One source of [`roka::hooks::Inbound`], set up with a secret and an account of its own; it signs as Standard Webhooks has it.
#[derive(Clone)]
pub struct Source {
    from: Client,
    cx: Context,
    name: String,
    pub account: roka::core::Id<roka::core::Account>,
}

const SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";

impl TestApp {
    /// What sends to `/api/inbound/<name>`, done as an account that holds these roles everywhere ([`TestApp::grant`] gives it one in a
    /// place): for a source with `Verify::StandardWebhooks`.
    pub async fn source(&self, name: &str, roles: &[&str]) -> Source {
        let (_, account) = self.program(&format!("{name}-source")).await;
        for role in roles {
            self.grant(&account.to_string(), role, None).await;
        }
        let set = json!({"account_id": account, "secret": SECRET});
        let at = format!("/api/inbound/sources/{name}");
        self.admin().await.put(&at, set).await.ok();
        Source {
            from: self.anyone(),
            cx: self.context().clone(),
            name: name.to_owned(),
            account,
        }
    }
}

impl Source {
    /// Sends a message with this id: 204 where it is kept. [`TestApp::work`] does it then.
    pub async fn says(&self, id: &str, body: Value) -> Answer {
        let (at, body) = (self.cx.now().as_second(), body.to_string());
        let signed = signature(&[SECRET], id, at, body.as_bytes());
        let from = self.from.clone().with_header("webhook-id", id);
        let from = from.with_header("webhook-timestamp", &at.to_string());
        let from = from.with_header("webhook-signature", &signed);
        let to = format!("/api/inbound/{}", self.name);
        let sent = from.raw(Method::POST, &to, Body::from(body), "application/json");
        sent.await.0
    }
}
