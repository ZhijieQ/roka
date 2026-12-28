//! The sign of life: an address outside is asked once a minute. Whoever keeps it tells when nothing comes any more, for a program that is
//! gone tells nobody.

use std::{sync::Arc, time::Duration};

use jiff::{SignedDuration, Timestamp};
use roka_calls::{Outgoing, Refused, Request};
use roka_core::{
    AtWork, Context, Due, Reader, Record, Result,
    outside::{self, Answers, Way},
};
use roka_web::{Found, Said, Trouble};
use roka_words::Text;
use serde_json::json;

use super::SIGN_TO;

pub(crate) const SERVICE: &str = "sign_of_life";
const WITHIN: Duration = Duration::from_secs(10);
/// Of what is answered nothing is wanted.
const MOST: usize = 64 << 10;
/// None has got through for so long.
const LONG: SignedDuration = SignedDuration::from_mins(5);

#[derive(Record)]
pub(super) struct Sign {
    pub went: Option<Timestamp>,
    pub failing: Option<Timestamp>,
    pub why: Option<String>,
    pub simulated: bool,
}

pub(super) async fn is_simulated(db: &Reader) -> Result<bool> {
    let all = db.shared::<outside::Outside>()?.all_in(db).await?;
    let mut its = all.iter().filter(|one| one.name == SERVICE);
    Ok(its.any(|one| one.simulated.is_some()))
}

pub(super) async fn last(db: &Reader) -> Result<Option<Sign>> {
    let sql = "SELECT went, failing, why, simulated FROM roka.sign_of_life WHERE simulated = $1";
    db.maybe(sql, &[&is_simulated(db).await?]).await
}

fn host_of(to: &str) -> Option<String> {
    let to = url::Url::parse(to).ok()?;
    to.host_str().map(str::to_owned)
}

pub(crate) async fn goes_to(db: &Reader) -> Result<Option<String>> {
    let to = db.setting(&SIGN_TO, None).await?;
    Ok(to.and_then(|to| host_of(&to)))
}

async fn simulated(cx: &Context, to: &str, answers: Answers) -> Result<Option<String>> {
    let host = host_of(to).unwrap_or_default();
    let said = json!({"method": "GET"});
    outside::sent(cx, SERVICE, &host, &said, answers).await?;
    let answered = tokio::time::timeout(WITHIN, answers.delays(WITHIN)).await;
    Ok(match (answered, answers) {
        (Err(_), _) => Some(Refused::TooLong.to_string()),
        (Ok(()), Answers::Refuses) => Some("the simulated side refuses".to_owned()),
        (Ok(()), _) => None,
    })
}

/// Only at the end of a round that went well: one that does not is no sign that all is well.
pub(super) async fn give(due: &Due) -> Result<()> {
    let cx = due.context();
    let to = due.read().await?.setting(&SIGN_TO, None).await?;
    let Some(to) = to else {
        let db = cx.write.get().await?;
        db.execute("DELETE FROM roka.sign_of_life", &[]).await?;
        return Ok(());
    };
    let way = outside::way(cx, SERVICE).await?;
    let why = match way {
        Way::Simulated { answers, .. } => simulated(cx, &to, answers).await?,
        Way::Real => {
            let out: Arc<Outgoing> = due.shared()?;
            let asked = Request::get(to).within(WITHIN).most(MOST);
            match out.send(asked).await {
                Ok(answer) if (200..300).contains(&answer.status) => None,
                Ok(answer) => Some(format!("it answered {}", answer.status)),
                // The address itself may be what nobody else is to know.
                Err(Refused::Address(_)) => Some("this address may not be asked".to_owned()),
                Err(refused) => Some(refused.to_string()),
            }
        }
    };
    if let Some(why) = &why {
        tracing::warn!(why, "the sign of life did not get through");
    }
    let sql = "INSERT INTO roka.sign_of_life AS s (at, went, failing, why, simulated) VALUES ($1, CASE WHEN $2::text IS NULL THEN $1::timestamptz END, CASE WHEN $2::text IS NOT NULL THEN $1::timestamptz END, $2, $3)
      ON CONFLICT (one) DO UPDATE SET at = $1, went = coalesce(excluded.went, CASE WHEN s.simulated = $3 THEN s.went END), failing = CASE WHEN $2::text IS NOT NULL THEN coalesce(CASE WHEN s.simulated = $3 THEN s.failing END, $1) END, why = $2, simulated = $3";
    cx.write
        .get()
        .await?
        .execute(sql, &[&cx.now(), &why, &(way != Way::Real)])
        .await?;
    Ok(())
}

/// Whether those before got through.
pub(super) async fn look(at: AtWork) -> Result<Found> {
    let db = at.read().await?;
    if db.setting(&SIGN_TO, None).await?.is_none() {
        return Ok(Found::Nothing(Said::new("roka.watch.sign.off", json!({}))));
    }
    let simulated = is_simulated(&db).await?;
    let Some(last) = last(&db).await? else {
        return Ok(Found::Well(None));
    };
    let long = last
        .failing
        .filter(|since| db.now().duration_since(*since) >= LONG);
    let trouble = long.map(|since| {
        let trouble = Trouble::new("roka.watch.sign.lost").since(since);
        let trouble = trouble.simulated(simulated);
        trouble.why(last.why.unwrap_or_default())
    });
    let went = last
        .went
        .map(|went| Said::new("roka.watch.sign.now", json!({"at": Text::moment(went)})));
    let nobody = simulated.then(|| Said::new("roka.watch.sign.simulated", json!({})));
    Ok(Found::of(trouble.into_iter().collect(), nobody.or(went)))
}
