//! A token another system gives for a while, which all instances use: kept in the database, sealed, and asked for anew by one of
//! them shortly before it ends, while the others go on with the one there is. Some systems end the token they gave before as they
//! give another, so no two may ask at once.

use std::{future::Future, time::Duration};

use anyhow::anyhow;
use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Context, Result,
    outside::{self, Outside, Way},
};
use roka_guard::{Place, Purpose};
use uuid::Uuid;

use crate::partners::Asks;

pub(crate) const SEALED: Place = Place {
    purpose: Purpose::Field,
    table: "roka.token",
    id: "id",
    column: "sealed",
    marked: false,
};

/// How long one instance has to get another, before the next may try.
const GETS_WITHIN: SignedDuration = SignedDuration::from_secs(30);
/// How often it is looked whether another instance has got it.
const LOOKS: Duration = Duration::from_millis(200);

/// What another system gave.
#[derive(Clone)]
pub struct Given {
    pub token: String,
    /// How long it holds, as that system said.
    pub lasts: Duration,
}

impl std::fmt::Debug for Given {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Given")
            .field("lasts", &self.lasts)
            .finish_non_exhaustive()
    }
}

/// The token kept under this name, which `get` asks the other system for where there is none or it ends soon. Asked from a task or a
/// request that holds no connection ([`Asks`]), for the asking takes as long as the other system does.
///
/// It is got anew once four fifths of its time are over, by one instance; the others go on with the old one meanwhile, and so does
/// that one where it cannot be got. Only where none holds is there an error. What `get` gives is kept as it says, whatever came of
/// what it is used for: where the other system says that a token is none any more, [`not_any_more`].
pub async fn token<F, Fut>(from: &impl Asks, name: &'static str, get: F) -> Result<String>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<Given>>,
{
    let cx = from.context();
    let name = &kept_under(cx, name).await?;
    let begun = tokio::time::Instant::now();
    loop {
        let kept = Kept::read(cx, name).await?;
        let now = cx.now();
        let holds = kept
            .as_ref()
            .filter(|kept| now < kept.until)
            .map(|kept| kept.open(cx, name))
            .transpose()?;
        if let (Some(token), Some(kept)) = (&holds, &kept)
            && now < kept.renew_at
        {
            return Ok(token.clone());
        }
        if mine(cx, name, kept.as_ref()).await? {
            let got = get().await;
            let failed = match got {
                Ok(given) => return keep(cx, name, given).await,
                Err(error) => error,
            };
            // Another may try at once.
            write(
                cx,
                "UPDATE roka.token SET getting_until = NULL WHERE id = $1",
                &[&id_of(name)],
            )
            .await?;
            let Some(token) = holds else {
                return Err(failed);
            };
            tracing::warn!(token = name, error = %failed, "not got anew yet: the one there is still holds");
            return Ok(token);
        }
        if let Some(token) = holds {
            return Ok(token);
        }
        // Another instance is at it, and there is none to go on with.
        if begun.elapsed() > GETS_WITHIN.unsigned_abs() {
            return Err(
                anyhow!("the token {name} is not got by the instance that asks for it").into(),
            );
        }
        tokio::time::sleep(LOOKS).await;
    }
}

/// The other system says that this token is none any more, before its time was over: the next to want it gets another. Where another was
/// got meanwhile, that one stays.
pub async fn not_any_more(from: &impl Asks, name: &'static str, token: &str) -> Result<()> {
    let cx = from.context();
    let name = &kept_under(cx, name).await?;
    let Some(kept) = Kept::read(cx, name).await? else {
        return Ok(());
    };
    if kept.open(cx, name)? == token {
        let sql = "UPDATE roka.token SET until = $3, renew_at = $3 WHERE id = $1 AND sealed = $2";
        write(cx, sql, &[&id_of(name), &kept.sealed, &cx.now()]).await?;
    }
    Ok(())
}

async fn kept_under(cx: &Context, name: &str) -> Result<String> {
    let outside = cx.shared::<Outside>()?;
    let simulated =
        outside.names().any(|one| one == name) && outside::way(cx, name).await? != Way::Real;
    Ok(if simulated {
        format!("{name}, simulated")
    } else {
        name.to_owned()
    })
}

struct Kept {
    sealed: Vec<u8>,
    renew_at: Timestamp,
    until: Timestamp,
}

impl Kept {
    async fn read(cx: &Context, name: &str) -> Result<Option<Self>> {
        let sql =
            "SELECT sealed, renew_at, until FROM roka.token WHERE id = $1 AND sealed IS NOT NULL";
        let db = cx.write.get().await?;
        let rows = roka_database::rows(&db, sql, &[&id_of(name)]).await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        Ok(Some(Self {
            sealed: row.try_get(0)?,
            renew_at: row.try_get(1)?,
            until: row.try_get(2)?,
        }))
    }

    fn open(&self, cx: &Context, name: &str) -> Result<String> {
        Ok(String::from_utf8(cx.keys.open(
            &SEALED,
            id_of(name),
            &self.sealed,
        )?)?)
    }
}

/// Whether it is for this instance to get another than the one it found, or than none: for so long, or until it says how that went.
/// Where another was got since it looked, it is not.
async fn mine(cx: &Context, name: &str, found: Option<&Kept>) -> Result<bool> {
    let now = cx.now();
    let sql = "INSERT INTO roka.token AS t (id, name, getting_until) VALUES ($1, $2, $3)
        ON CONFLICT (id) DO UPDATE SET getting_until = excluded.getting_until WHERE (t.getting_until IS NULL OR t.getting_until < $4) AND t.sealed IS NOT DISTINCT FROM $5";
    let until = now + GETS_WITHIN;
    let found = found.map(|kept| &kept.sealed);
    Ok(write(cx, sql, &[&id_of(name), &name, &until, &now, &found]).await? == 1)
}

async fn keep(cx: &Context, name: &str, given: Given) -> Result<String> {
    let now = cx.now();
    let lasts = SignedDuration::try_from(given.lasts)?;
    let sealed = cx.keys.seal(&SEALED, id_of(name), given.token.as_bytes())?;
    let (renew_at, until) = (now + lasts * 4 / 5, now + lasts);
    let sql = "UPDATE roka.token SET sealed = $2, renew_at = $3, until = $4, getting_until = NULL WHERE id = $1";
    write(cx, sql, &[&id_of(name), &sealed, &renew_at, &until]).await?;
    Ok(given.token)
}

async fn write(
    cx: &Context,
    sql: &str,
    with: &[&(dyn tokio_postgres::types::ToSql + Sync)],
) -> Result<u64> {
    let db = cx.write.get().await?;
    Ok(db.execute(sql, with).await?)
}

/// What is sealed is bound to an id: this one is worked out of the name.
fn id_of(name: &str) -> Uuid {
    roka_guard::id_of_name("token", name)
}
