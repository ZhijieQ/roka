//! Each service outside that reaches people or costs money, simulated or real: how it stands, and switching it.

use jiff::Timestamp;
use roka_core::{
    Account, Cut, Id, PartAsked, Reader, Record, Refusal, Result, RowsOf, Schema, System, Topic,
    Tx, check,
    outside::{OUTSIDE_CHANGED, Outside, Stands},
};
use roka_web::{Json, Module, Path, Query, get, put};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{EnvSetting, MANAGE_SETTINGS, Settings};
pub use roka_core::outside::{Answers, Way, Why, in_words, sent, turn, way};
#[derive(Clone, Copy, Debug)]
pub struct Own {
    pub name: &'static str,
    pub address: EnvSetting,
    pub key: Option<EnvSetting>,
    pub before_sign_in: bool,
}

impl Own {
    pub const fn new(name: &'static str, address: EnvSetting) -> Self {
        Self {
            name,
            address,
            key: None,
            before_sign_in: false,
        }
    }
    #[must_use]
    pub const fn key(self, key: EnvSetting) -> Self {
        Self {
            key: Some(key),
            ..self
        }
    }
    #[must_use]
    pub const fn before_sign_in(self) -> Self {
        Self {
            before_sign_in: true,
            ..self
        }
    }
}

pub(crate) fn of(
    partners: &[crate::partners::Partner],
    own: &[Own],
    services: Vec<roka_core::outside::Service>,
    settings: &Settings,
) -> anyhow::Result<Outside> {
    use crate::partners::{service, service_at};
    let mut all: Vec<_> = partners.iter().map(|one| service(one, settings)).collect();
    all.extend(own.iter().map(|one| {
        let address = [one.address].into_iter();
        service_at(one.name, one.before_sign_in, address, one.key, settings)
    }));
    all.extend(services);
    #[cfg(feature = "mail")]
    all.push(roka_core::outside::Service {
        name: roka_mail::SERVICE,
        before_sign_in: true,
        leads: settings
            .mail
            .as_ref()
            .map_or(roka_core::outside::Leads::Nowhere, |(url, _)| {
                let host = url::Url::parse(url).ok();
                let host = host.as_ref().and_then(url::Url::host_str);
                roka_core::outside::Leads::To(vec![host.unwrap_or_default().to_owned()])
            }),
        known_by: settings.mail.iter().map(|(url, _)| url.clone()).collect(),
    });
    #[cfg(feature = "hooks")]
    all.push(roka_core::outside::Service {
        name: roka_hooks::SERVICE,
        before_sign_in: false,
        leads: roka_core::outside::Leads::ByEach,
        known_by: Vec::new(),
    });
    #[cfg(feature = "provider")]
    all.push(roka_core::outside::Service {
        name: roka_oauth::SERVICE,
        before_sign_in: false,
        leads: roka_core::outside::Leads::ByEach,
        known_by: Vec::new(),
    });
    #[cfg(feature = "streams")]
    all.push(roka_core::outside::Service {
        name: roka_streams::SERVICE,
        before_sign_in: false,
        leads: settings
            .streams
            .as_ref()
            .map_or(roka_core::outside::Leads::Nowhere, |url| {
                roka_core::outside::Leads::To(roka_streams::Streams::hosts(url))
            }),
        known_by: settings.streams.iter().cloned().collect(),
    });
    all.push(roka_core::outside::Service {
        name: crate::watch::SIGN,
        before_sign_in: false,
        leads: roka_core::outside::Leads::OnlyInMain,
        known_by: Vec::new(),
    });
    Outside::of(
        settings.system,
        all,
        &settings.simulated,
        &settings.test_accounts,
    )
    .map_err(|wrong| anyhow::anyhow!(wrong))
}

pub(crate) fn module(system: System) -> Module {
    let module = Module::new("outside").topics(&[OUTSIDE_CHANGED]).routes([
        get("/api/outside", MANAGE_SETTINGS, all).live(),
        put("/api/outside/{name}", MANAGE_SETTINGS, switch)
            .named("switch")
            .always("what goes out whatever may be done here goes where it is meant to")
            .confirmed()
            .refuses(&["not_switchable"]),
    ]);
    match system {
        System::Main => module,
        System::Develop => module.routes([
            get("/api/outside/{name}/sent", MANAGE_SETTINGS, kept),
            put("/api/outside/{name}/answers", MANAGE_SETTINGS, answers).named("answers"),
        ]),
    }
}

#[derive(Serialize, Schema)]
#[schema(name = "OutsideSeen")]
struct Seen {
    name: String,
    simulated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<Why>,
    hosts: Vec<String>,
    may_switch: bool,
    answers: Answers,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_by: Option<Id<Account>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_at: Option<Timestamp>,
}

impl Seen {
    fn of(one: Stands) -> Self {
        Self {
            name: one.name.to_owned(),
            simulated: one.simulated.is_some(),
            why: one.simulated,
            hosts: one.hosts(),
            may_switch: one.may_switch,
            answers: one.answers,
            changed_by: one.changed_by,
            changed_at: one.changed_at,
        }
    }
}

async fn all(db: Reader) -> Result<Json<Vec<Seen>>> {
    db.require_everywhere(MANAGE_SETTINGS)?;
    db.watch(Topic::new(OUTSIDE_CHANGED));
    let all = db.shared::<Outside>()?.all_in(&db).await?;
    let mut all: Vec<_> = all.into_iter().map(Seen::of).collect();
    if let Some(sign) = all.iter_mut().find(|one| one.name == crate::watch::SIGN) {
        sign.hosts = crate::watch::sign_goes_to(&db).await?.into_iter().collect();
    }
    Ok(Json(all))
}

#[derive(Deserialize, Schema)]
#[schema(name = "OutsideSwitch")]
struct Switch {
    simulated: bool,
}

async fn stands(db: &Reader, name: &str) -> Result<Stands> {
    let all = db.shared::<Outside>()?.all_in(db).await?;
    let one = all.into_iter().find(|one| one.name == name);
    one.ok_or_else(|| Refusal::not_found().into())
}

async fn switch(tx: Tx, Path(name): Path<String>, Json(to): Json<Switch>) -> Result<()> {
    tx.caller().is_here_himself()?;
    tx.require_everywhere(MANAGE_SETTINGS)?;
    tx.execute("LOCK TABLE roka.outside IN SHARE ROW EXCLUSIVE MODE", &[])
        .await?;
    let now = stands(&tx, &name).await?;
    if now.simulated.is_some() == to.simulated {
        return Ok(());
    }
    check(now.may_switch, "not_switchable")?;
    let (by, at) = (tx.caller().account, tx.now());
    if to.simulated {
        let sql = "UPDATE roka.outside SET simulated = true, changed_by = $2, changed_at = $3 WHERE name = $1";
        tx.execute(sql, &[&name, &by, &at]).await?;
    } else {
        let stamp = tx.shared::<Outside>()?.stamp(&tx.context().keys, &name)?;
        let sql = "INSERT INTO roka.outside (name, simulated, turn, stamp, changed_by, changed_at) VALUES ($1, false, roka.outside_turn() + 1, $4, $2, $3)
            ON CONFLICT (name) DO UPDATE SET simulated = false, turn = excluded.turn, stamp = excluded.stamp, changed_by = excluded.changed_by, changed_at = excluded.changed_at";
        tx.execute(sql, &[&name, &by, &at, &stamp]).await?;
        crate::watch::told_anew(&tx, &name).await?;
    }
    #[cfg(feature = "hooks")]
    if name == roka_hooks::SERVICE {
        roka_hooks::begin_anew(&tx).await?;
    }
    tx.note(
        "outside",
        json!({"name": name, "was": now.simulated.is_some(), "became": to.simulated}),
    );
    tx.changed(Topic::new(OUTSIDE_CHANGED));
    Ok(())
}

#[derive(Deserialize, Schema)]
#[schema(name = "OutsideAnswers")]
struct How {
    answers: Answers,
}

async fn answers(tx: Tx, Path(name): Path<String>, Json(how): Json<How>) -> Result<()> {
    tx.caller().is_here_himself()?;
    tx.require_everywhere(MANAGE_SETTINGS)?;
    stands(&tx, &name).await?;
    let sql = "INSERT INTO roka.outside (name, simulated, answers) VALUES ($1, true, $2) ON CONFLICT (name) DO UPDATE SET answers = excluded.answers";
    tx.execute(sql, &[&name, &how.answers]).await?;
    tx.note("outside", json!({"name": name, "answers": how.answers}));
    tx.changed(Topic::new(OUTSIDE_CHANGED));
    Ok(())
}

#[derive(Serialize, Schema, Record)]
#[schema(name = "OutsideSent")]
struct Kept {
    id: Uuid,
    at: Timestamp,
    goes_to: String,
    said: Value,
    answers: Answers,
}

async fn kept(
    db: Reader,
    Path(name): Path<String>,
    Query(part): Query<PartAsked>,
) -> Result<Json<Cut<Kept>>> {
    db.require_everywhere(MANAGE_SETTINGS)?;
    stands(&db, &name).await?;
    let rows = RowsOf {
        list: &format!("sent to the simulated {name}"),
        kind: "outside_sent",
        of: None,
        sql: "SELECT id, at, goes_to, said, answers FROM roka.outside_sent WHERE name = $1",
        with: &[&name],
    };
    db.part_of(rows, &part, |one: &Kept| one.id).await.map(Json)
}
