use std::{collections::BTreeMap, sync::Arc};

use futures_util::future::BoxFuture;
use roka_core::{Action, Caller, Context, Reader, Record, Result, Tx};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    schemas::{ENTERPRISE, same},
    value::{Said, first_of},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Listed {
    pub key: String,
    pub name: String,
    pub is_here: bool,
    pub number: Option<String>,
    pub mail: Option<String>,
    pub username: Option<String>,
    pub mobile: Option<String>,
    pub units: Vec<String>,
    pub boss: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct List {
    pub people: Vec<Listed>,
    pub is_whole: bool,
}

pub trait Directory: Send + Sync {
    fn name(&self) -> &'static str;
    fn title(&self) -> &str;
    fn absent_has_left(&self) -> bool {
        true
    }
    fn is_simulated(&self) -> bool {
        false
    }
    fn list<'a>(&'a self, cx: &'a Context) -> BoxFuture<'a, Result<List>>;
}

pub struct Directories(Vec<Arc<dyn Directory>>);

impl Directories {
    pub fn of(others: Vec<Arc<dyn Directory>>) -> std::result::Result<Self, String> {
        let mut all: Vec<Arc<dyn Directory>> = vec![Arc::new(Scim)];
        for one in others {
            if all.iter().any(|there| there.name() == one.name()) {
                return Err(format!("two directories are called {}", one.name()));
            }
            all.push(one);
        }
        Ok(Self(all))
    }
    pub fn get(&self, name: &str) -> Option<&Arc<dyn Directory>> {
        self.0.iter().find(|one| one.name() == name)
    }
    pub fn all(&self) -> &[Arc<dyn Directory>] {
        &self.0
    }
}

pub const SCIM: &str = "scim";

struct Scim;

#[derive(Record)]
struct Row {
    id: Uuid,
    said: Value,
    is_gone: bool,
}

#[derive(Record)]
struct In {
    member_id: Uuid,
    name: Option<String>,
}

impl Directory for Scim {
    fn name(&self) -> &'static str {
        SCIM
    }
    fn title(&self) -> &'static str {
        "SCIM"
    }
    fn absent_has_left(&self) -> bool {
        false
    }
    fn list<'a>(&'a self, cx: &'a Context) -> BoxFuture<'a, Result<List>> {
        Box::pin(async move {
            let caller = Caller::system("directory");
            let reader = Reader::begin(cx, caller, Action::new("directory.list")).await?;
            let rows: Vec<Row> = reader
                .all(
                    "SELECT id, said, gone_at IS NOT NULL AS is_gone FROM roka_directory.person ORDER BY id",
                    &[],
                )
                .await?;
            let within: Vec<In> = reader
                .all(
                    "SELECT m.member_id, t.said->>'displayName' AS name FROM roka_directory.member m JOIN roka_directory.team t ON t.id = m.team_id ORDER BY t.name",
                    &[],
                )
                .await?;
            let mut teams: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
            for one in within {
                teams.entry(one.member_id).or_default().extend(one.name);
            }
            let people = rows
                .into_iter()
                .filter_map(|row| match row.said {
                    Value::Object(said) => {
                        let teams = teams.remove(&row.id).unwrap_or_default();
                        Some(listed(row.id, &said, teams, row.is_gone))
                    }
                    _ => None,
                })
                .collect();
            Ok(List {
                people,
                is_whole: true,
            })
        })
    }
}

fn at_the_firm<'a>(said: &'a Said, name: &str) -> Option<&'a Value> {
    said.get(ENTERPRISE)?.get(name)
}

fn trimmed(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn name_of(said: &Said) -> Option<String> {
    let parts = said.get("name");
    let part = |name: &str| trimmed(parts.and_then(|its| its.get(name)));
    let joined = || {
        let (family, given) = (part("familyName"), part("givenName"));
        match (family, given) {
            (Some(family), Some(given)) if family.is_ascii() && given.is_ascii() => {
                Some(format!("{given} {family}"))
            }
            (Some(family), Some(given)) => Some(format!("{family}{given}")),
            (family, given) => family.or(given),
        }
    };
    trimmed(said.get("displayName"))
        .or_else(|| part("formatted"))
        .or_else(joined)
        .or_else(|| trimmed(said.get("userName")))
}

fn mail_of(said: &Said) -> Option<String> {
    let mail = first_of(said, "emails", "work").map(str::trim);
    let username = || said.get("userName").and_then(Value::as_str).map(str::trim);
    mail.filter(|mail| !mail.is_empty())
        .or_else(|| username().filter(|name| name.contains('@')))
        .map(str::to_lowercase)
}

fn mobile_of(said: &Said) -> Option<String> {
    let all = said.get("phoneNumbers")?.as_array()?;
    let mobile = all.iter().find(|one| {
        let its = one.get("type").and_then(Value::as_str);
        its.is_some_and(|its| same(its, "mobile"))
    })?;
    trimmed(mobile.get("value"))
}

fn listed(id: Uuid, said: &Said, teams: Vec<String>, is_gone: bool) -> Listed {
    let place = trimmed(at_the_firm(said, "department"));
    Listed {
        key: id.to_string(),
        name: name_of(said).unwrap_or_default(),
        is_here: !is_gone && said.get("active") != Some(&Value::Bool(false)),
        number: trimmed(at_the_firm(said, "employeeNumber")),
        mail: mail_of(said),
        username: trimmed(said.get("userName")),
        mobile: mobile_of(said),
        units: place.map_or(teams, |one| vec![one]),
        boss: trimmed(at_the_firm(said, "manager").and_then(|its| its.get("value"))),
    }
}

pub(crate) fn who(said: Said) -> Said {
    let mail = mail_of(&said);
    let number = at_the_firm(&said, "employeeNumber").cloned();
    let mut kept: Said = said
        .into_iter()
        .filter(|(name, _)| name == "userName")
        .collect();
    if let Some(mail) = mail {
        kept.insert("emails".to_owned(), serde_json::json!([{ "value": mail }]));
    }
    if let Some(number) = number {
        kept.insert(
            ENTERPRISE.to_owned(),
            serde_json::json!({ "employeeNumber": number }),
        );
    }
    kept
}

pub async fn forget(tx: &Tx, key: &str) -> Result<()> {
    if let Ok(id) = key.parse::<Uuid>() {
        let sql = "DELETE FROM roka_directory.person WHERE id = $1 AND gone_at IS NOT NULL";
        tx.execute(sql, &[&id]).await?;
    }
    Ok(())
}
