//! What the shop knows of its customers beside their accounts: where to send things.

use std::sync::Arc;

use roka::{
    hooks::{Inbound, Received, Verify},
    prelude::*,
};

#[derive(Clone, Debug, Serialize, Schema, Record)]
pub struct Customer {
    pub id: Id<Account>,
    pub name: String,
    pub address: String,
}

pub fn module() -> Module {
    Module::new("customers")
        .with_app(|app| app.inbound(mail_reports()))
        .hears(forget)
        .personal(
            "customer",
            "Your name, and where things are sent to you",
            exported,
        )
        .routes([
            get("/api/me/customer", SIGNED_IN, read),
            put("/api/me/customer", SIGNED_IN, write),
        ])
}

#[derive(Deserialize, Schema)]
struct CustomerInput {
    #[check(length = 1..=100)]
    name: String,
    #[check(length = 1..=500)]
    address: String,
}

async fn read(db: Reader) -> Result<Json<Customer>> {
    db.one(
        "SELECT * FROM shop.customers WHERE id = $1",
        &[&db.account()?],
    )
    .await
    .map(Json)
}

async fn write(tx: Tx, Json(input): Json<CustomerInput>) -> Result<Json<Customer>> {
    tx.one(
        "INSERT INTO shop.customers (id, name, address) VALUES ($1, $2, $3)
         ON CONFLICT (id) DO UPDATE SET name = $2, address = $3 RETURNING *",
        &[&tx.account()?, &input.name, &input.address],
    )
    .await
    .map(Json)
}

/// Who closes his account is forgotten here too. His orders stay with the stores, as the law has them keep what was sold; where
/// they went and how to call him go, for they are personal fields of his.
pub(crate) async fn forget(tx: Tx, left: Arc<Leaves>) -> Result<()> {
    if left.how == Departure::Closed {
        tx.execute("DELETE FROM shop.customers WHERE id = $1", &[&left.account])
            .await?;
    }
    Ok(())
}

async fn exported(db: Reader, account: Id<Account>) -> Result<Value> {
    let customer: Option<Customer> = db
        .maybe("SELECT * FROM shop.customers WHERE id = $1", &[&account])
        .await?;
    Ok(json!(customer))
}

/// What the mail provider reports of mail that came back: no more goes to that address, and whose it is is told.
fn mail_reports() -> Inbound {
    Inbound::new(
        "mail_reports",
        Verify::Token {
            header: "x-report-token",
            id: "/id",
        },
        bounced,
    )
}

#[derive(Deserialize)]
struct Report {
    address: String,
}

async fn bounced(tx: Tx, got: Received) -> Result<()> {
    let report: Report = got.json()?;
    roka::address_bounced(&tx, &report.address).await
}
