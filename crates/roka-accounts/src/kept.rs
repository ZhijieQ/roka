//! What the pages remember for somebody wherever he sits: how it all looks, which way he has a list drawn. What is in it only the
//! pages know; here it is kept and given back.

use std::collections::BTreeMap;

use roka_core::{Account, Caller, Fault, Id, Reader, Record, Refusal, Result, Schema, Tx, check};
use roka_web::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How long a name may be, how large one of them, how many there are and how large all together, in bytes.
const NAME: usize = 100;
const ONE: usize = 16 << 10;
const MANY: i64 = 200;
const ALL: i64 = 256 << 10;

/// He himself, whomever he looks as.
fn himself(caller: &Caller) -> Result<Id<Account>> {
    let account = caller.acting.or(caller.account);
    account.ok_or_else(|| Refusal::not_signed_in().into())
}

#[derive(Serialize, Schema)]
#[schema(name = "KeptForHim")]
pub(crate) struct Kept {
    /// Whose it is: he himself, whomever he looks as.
    of: Id<Account>,
    /// By the names the pages gave them.
    values: BTreeMap<String, Value>,
}

#[derive(Record)]
struct One {
    name: String,
    value: Value,
}

pub(crate) async fn all(db: Reader) -> Result<Json<Kept>> {
    let of = himself(db.caller())?;
    let sql = "SELECT name, value FROM roka_accounts.kept WHERE account_id = $1";
    let all: Vec<One> = db.all(sql, &[&of]).await?;
    let values = all.into_iter().map(|one| (one.name, one.value)).collect();
    Ok(Json(Kept { of, values }))
}

#[derive(Deserialize, Schema)]
pub(crate) struct Keep {
    /// Whose they are: he himself, as the answer said. In one browser another may have come in since.
    of: Id<Account>,
    /// Those that are another now, by their names; `null`: it goes. What is not named stays.
    values: BTreeMap<String, Value>,
}

pub(crate) async fn keep(tx: Tx, Json(input): Json<Keep>) -> Result<()> {
    let of = himself(tx.caller())?;
    if input.of != of {
        return Err(Refusal::conflict("kept_of_another").into());
    }
    let (gone, now): (Vec<_>, Vec<_>) = input.values.iter().partition(|(_, one)| one.is_null());
    let names = |all: Vec<(&String, &Value)>| -> Vec<String> {
        all.into_iter().map(|(name, _)| name.clone()).collect()
    };
    let too_long = |name: &str| name.is_empty() || name.len() > NAME;
    if input.values.keys().any(|name| too_long(name)) {
        return Err(Refusal::invalid(vec![Fault::new("values", "invalid")]).into());
    }
    let texts: Vec<String> = now.iter().map(|(_, one)| one.to_string()).collect();
    check(texts.iter().all(|one| one.len() <= ONE), "kept_too_large")?;
    let gone = names(gone);
    let sql = "DELETE FROM roka_accounts.kept WHERE account_id = $1 AND name = ANY ($2)";
    tx.execute(sql, &[&of, &gone]).await?;
    let sql = "INSERT INTO roka_accounts.kept (account_id, name, value, at) SELECT $1, one.name, one.value::jsonb, $4 FROM unnest($2::text[], $3::text[]) one (name, value)
         ON CONFLICT (account_id, name) DO UPDATE SET value = excluded.value, at = excluded.at";
    tx.execute(sql, &[&of, &names(now), &texts, &tx.now()])
        .await?;
    let sql = "SELECT count(*) <= $2 AND coalesce(sum(octet_length(value::text)), 0) <= $3 FROM roka_accounts.kept WHERE account_id = $1";
    check(tx.scalar(sql, &[&of, &MANY, &ALL]).await?, "kept_too_large")?;
    Ok(())
}
