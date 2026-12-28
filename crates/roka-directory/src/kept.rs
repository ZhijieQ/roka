use std::collections::{BTreeSet, HashMap};

use jiff::Timestamp;
use roka_core::{Reader, Record, Refusal, Result, Tx};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    Changed,
    path::{Attribute, Filter, Op, Test, get},
    schemas::{Of, same},
    value::{Asked, Does, Operation, Said, apply, operations, whole},
    wrong::{Kind, Read, wrong},
};

pub(crate) const MOST: i64 = 200;
const USUAL: i64 = 100;
const LONGEST_EXTERNAL: usize = 500;

#[derive(Record)]
struct Row {
    id: Uuid,
    said: Value,
    created_at: Timestamp,
    changed_at: Timestamp,
}

#[derive(Record)]
struct Beside {
    of: Uuid,
    other: Uuid,
    is_team: bool,
    name: Option<String>,
}

fn rows_of(of: Of) -> &'static str {
    match of {
        Of::Person => {
            "SELECT id, said, created_at, changed_at FROM roka_directory.person WHERE gone_at IS NULL"
        }
        Of::Team => "SELECT id, said, created_at, changed_at FROM roka_directory.team WHERE true",
    }
}

fn beside_name(of: Of) -> &'static str {
    match of {
        Of::Person => "groups",
        Of::Team => "members",
    }
}

async fn beside(of: Of, reader: &Reader, ids: &[Uuid]) -> Result<HashMap<Uuid, Vec<Beside>>> {
    let sql = match of {
        Of::Person => {
            "SELECT m.member_id AS of, t.id AS other, true AS is_team, t.said->>'displayName' AS name
             FROM roka_directory.member m JOIN roka_directory.team t ON t.id = m.team_id WHERE m.member_id = ANY ($1) ORDER BY t.id"
        }
        Of::Team => {
            "SELECT m.team_id AS of, m.member_id AS other, t.id IS NOT NULL AS is_team, coalesce(p.said->>'displayName', p.said->>'userName', t.said->>'displayName') AS name
             FROM roka_directory.member m LEFT JOIN roka_directory.person p ON p.id = m.member_id LEFT JOIN roka_directory.team t ON t.id = m.member_id
             WHERE m.team_id = ANY ($1) ORDER BY m.member_id"
        }
    };
    let mut all: HashMap<Uuid, Vec<Beside>> = HashMap::new();
    for one in reader.all::<Beside>(sql, &[&ids]).await? {
        all.entry(one.of).or_default().push(one);
    }
    Ok(all)
}

fn resource(of: Of, at: &str, row: Row, others: Option<Vec<Beside>>) -> Said {
    let mut it = match row.said {
        Value::Object(said) => said,
        _ => Said::new(),
    };
    let mut schemas = vec![of.core().to_owned()];
    schemas.extend(it.keys().filter(|name| name.contains(':')).cloned());
    it.insert("schemas".to_owned(), json!(schemas));
    it.insert("id".to_owned(), json!(row.id));
    if let Some(others) = others {
        let all: Vec<_> = others
            .into_iter()
            .map(|one| {
                let its = if one.is_team { Of::Team } else { Of::Person };
                let mut said = Said::from_iter([
                    ("value".to_owned(), json!(one.other)),
                    (
                        "$ref".to_owned(),
                        json!(format!("{at}/{}/{}", its.place(), one.other)),
                    ),
                ]);
                if let Some(name) = one.name {
                    said.insert("display".to_owned(), json!(name));
                }
                if of == Of::Team {
                    said.insert("type".to_owned(), json!(its.type_name()));
                }
                Value::Object(said)
            })
            .collect();
        if of == Of::Team || !all.is_empty() {
            it.insert(beside_name(of).to_owned(), Value::Array(all));
        }
    }
    it.insert(
        "meta".to_owned(),
        json!({
            "resourceType": of.type_name(),
            "created": row.created_at,
            "lastModified": row.changed_at,
            "location": format!("{at}/{}/{}", of.place(), row.id),
        }),
    );
    it
}

async fn resources(
    of: Of,
    at: &str,
    reader: &Reader,
    rows: Vec<Row>,
    with_others: bool,
) -> Result<Vec<Said>> {
    let mut others = if with_others {
        let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
        Some(beside(of, reader, &ids).await?)
    } else {
        None
    };
    Ok(rows
        .into_iter()
        .map(|row| {
            let its = others
                .as_mut()
                .map(|all| all.remove(&row.id).unwrap_or_default());
            resource(of, at, row, its)
        })
        .collect())
}

#[derive(Default)]
pub(crate) struct Search {
    pub filter: Option<Filter>,
    pub from: i64,
    pub count: Option<i64>,
}

fn key(text: &str) -> String {
    text.trim().to_lowercase()
}

async fn narrowed(of: Of, reader: &Reader, filter: &Filter) -> Result<Option<Vec<Row>>> {
    let sql = rows_of(of);
    let named = match of {
        Of::Person => ("userName", "username"),
        Of::Team => ("displayName", "name"),
    };
    if let Some(name) = filter.is_just(named.0) {
        let sql = format!("{sql} AND {} = $1", named.1);
        return Ok(Some(reader.all(&sql, &[&key(name)]).await?));
    }
    if let Some(external) = filter.is_just("externalId") {
        let sql = format!("{sql} AND external = $1 ORDER BY id");
        return Ok(Some(reader.all(&sql, &[&external]).await?));
    }
    if let Some(id) = filter.is_just("id") {
        let Ok(id) = id.parse::<Uuid>() else {
            return Ok(Some(Vec::new()));
        };
        return Ok(Some(
            reader.all(&format!("{sql} AND id = $1"), &[&id]).await?,
        ));
    }
    Ok(None)
}

pub(crate) async fn search(
    of: Of,
    at: &str,
    reader: &Reader,
    search: Search,
    asked: &Asked,
) -> Result<Value> {
    let from = search.from.max(1);
    let count = search.count.unwrap_or(USUAL).clamp(0, MOST);
    let with_others = asked.wants(beside_name(of));
    let skipped = from - 1;
    let (total, found) = match search.filter {
        None => {
            let sql = rows_of(of);
            let total: i64 = reader
                .scalar(&format!("SELECT count(*) FROM ({sql}) AS every"), &[])
                .await?;
            let page = format!("{sql} ORDER BY id LIMIT $1 OFFSET $2");
            let rows = reader.all::<Row>(&page, &[&count, &skipped]).await?;
            (total, resources(of, at, reader, rows, with_others).await?)
        }
        Some(filter) => {
            let (skip, take) = (usize::try_from(skipped)?, usize::try_from(count)?);
            if let Some(rows) = narrowed(of, reader, &filter).await? {
                let total = i64::try_from(rows.len())?;
                let rows = rows.into_iter().skip(skip).take(take).collect();
                (total, resources(of, at, reader, rows, with_others).await?)
            } else {
                let rows = reader
                    .all::<Row>(&format!("{} ORDER BY id", rows_of(of)), &[])
                    .await?;
                let needs = filter.names(beside_name(of));
                let every = resources(of, at, reader, rows, needs || with_others).await?;
                let fit: Vec<_> = every.into_iter().filter(|one| filter.holds(one)).collect();
                let total = i64::try_from(fit.len())?;
                (total, fit.into_iter().skip(skip).take(take).collect())
            }
        }
    };
    let found: Vec<_> = found.into_iter().map(|one| asked.of_it(one)).collect();
    Ok(json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:ListResponse"],
        "totalResults": total,
        "startIndex": from,
        "itemsPerPage": found.len(),
        "Resources": found,
    }))
}

fn id_of(id: &str) -> Result<Uuid> {
    Ok(id.parse().map_err(|_| Refusal::not_found())?)
}

pub(crate) async fn one(
    of: Of,
    at: &str,
    reader: &Reader,
    id: &str,
    asked: &Asked,
) -> Result<Value> {
    let sql = format!("{} AND id = $1", rows_of(of));
    let row: Option<Row> = reader.maybe(&sql, &[&id_of(id)?]).await?;
    let row = row.ok_or_else(Refusal::not_found)?;
    let with_others = asked.wants(beside_name(of));
    let mut all = resources(of, at, reader, vec![row], with_others).await?;
    let it = all.pop().ok_or_else(Refusal::not_found)?;
    Ok(Value::Object(asked.of_it(it)))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Members {
    anew: bool,
    added: BTreeSet<Uuid>,
    gone: BTreeSet<Uuid>,
}

fn said_ids(value: &Value) -> Vec<Option<Uuid>> {
    let all = match value {
        Value::Null => &[],
        Value::Array(all) => all.as_slice(),
        one => std::slice::from_ref(one),
    };
    all.iter()
        .map(|one| match one {
            Value::Object(its) => get(its, "value").and_then(Value::as_str),
            one => one.as_str(),
        })
        .map(|text| text.and_then(|text| text.trim().parse().ok()))
        .collect()
}

fn known_ids(value: &Value) -> Read<BTreeSet<Uuid>> {
    said_ids(value)
        .into_iter()
        .map(|id| id.ok_or_else(|| wrong(Kind::Value, "a member is named by his id")))
        .collect()
}

fn ids_in(filter: &Filter) -> Option<Vec<Uuid>> {
    match filter {
        Filter::Any(all) => {
            let each: Option<Vec<_>> = all.iter().map(ids_in).collect();
            each.map(|all| all.into_iter().flatten().collect())
        }
        Filter::One {
            at: Attribute {
                name, sub: None, ..
            },
            within: None,
            test: Test::Is(Op::Eq, Value::String(id)),
        } if same(name, "value") => Some(id.trim().parse().ok().into_iter().collect()),
        _ => None,
    }
}

impl Members {
    fn whole(sent: &Value) -> Read<Self> {
        let sent = sent.as_object().and_then(|its| get(its, "members"));
        Ok(Self {
            anew: true,
            added: known_ids(sent.unwrap_or(&Value::Null))?,
            gone: BTreeSet::new(),
        })
    }
    fn then(&mut self, it: &Operation) -> Read<()> {
        let path = it.path.as_ref();
        let within = path.and_then(|path| path.within.as_ref());
        let has_sub = path.is_some_and(|path| path.at.sub.is_some());
        match (it.does, within, &it.value) {
            _ if has_sub => {
                return Err(wrong(Kind::Path, "a member is put in or taken out"));
            }
            (Does::Add, None, value) => {
                let ids = known_ids(value)?;
                self.gone.retain(|id| !ids.contains(id));
                self.added.extend(ids);
            }
            (Does::Replace, None, value) => {
                *self = Self {
                    anew: true,
                    added: known_ids(value)?,
                    gone: BTreeSet::new(),
                };
            }
            (Does::Remove, None, Value::Null) => {
                *self = Self {
                    anew: true,
                    ..Self::default()
                };
            }
            (Does::Remove, None, value) => {
                self.leave(said_ids(value).into_iter().flatten().collect());
            }
            (Does::Remove, Some(within), _) => {
                let ids = ids_in(within)
                    .ok_or_else(|| wrong(Kind::Filter, "a member is found by his value"))?;
                self.leave(ids);
            }
            (Does::Add | Does::Replace, Some(_), _) => {
                return Err(wrong(Kind::Path, "a member is put in or taken out"));
            }
        }
        Ok(())
    }
    fn leave(&mut self, ids: Vec<Uuid>) {
        for id in ids {
            self.added.remove(&id);
            self.gone.insert(id);
        }
    }
    async fn put(&self, tx: &Tx, team: Uuid) -> Result<bool> {
        let added: Vec<_> = self.added.iter().copied().collect();
        let gone: Vec<_> = self.gone.iter().copied().collect();
        let mut altered = 0;
        if self.anew {
            let sql =
                "DELETE FROM roka_directory.member WHERE team_id = $1 AND member_id <> ALL ($2)";
            altered += tx.execute(sql, &[&team, &added]).await?;
        } else if !gone.is_empty() {
            let sql =
                "DELETE FROM roka_directory.member WHERE team_id = $1 AND member_id = ANY ($2)";
            altered += tx.execute(sql, &[&team, &gone]).await?;
        }
        if !added.is_empty() {
            let unknown: i64 = tx
                .scalar(
                    "SELECT count(*) FROM unnest($1::uuid[]) AS id WHERE NOT EXISTS (SELECT 1 FROM roka_directory.person p WHERE p.id = id.id AND p.gone_at IS NULL)
                     AND NOT EXISTS (SELECT 1 FROM roka_directory.team t WHERE t.id = id.id)",
                    &[&added],
                )
                .await?;
            if unknown > 0 {
                return Err(wrong(Kind::Value, "a member is not known here").into());
            }
            let sql = "INSERT INTO roka_directory.member (team_id, member_id) SELECT $1, unnest($2::uuid[]) ON CONFLICT DO NOTHING";
            altered += tx.execute(sql, &[&team, &added]).await?;
        }
        Ok(altered > 0)
    }
}

fn text<'a>(said: &'a Said, name: &str) -> Option<&'a str> {
    said.get(name).and_then(Value::as_str)
}

fn external(said: &Said) -> Read<Option<&str>> {
    let external = text(said, "externalId");
    if external.is_some_and(|it| it.chars().count() > LONGEST_EXTERNAL) {
        return Err(wrong(
            Kind::Value,
            format!("externalId has at most {LONGEST_EXTERNAL} characters"),
        ));
    }
    Ok(external)
}

fn taken(of: Of) -> impl Fn(roka_core::Error) -> roka_core::Error {
    move |error| {
        if error
            .sql_state()
            .is_some_and(|state| state.code() == "23505")
        {
            let what = match of {
                Of::Person => "somebody has this userName already",
                Of::Team => "a group has this displayName already",
            };
            wrong(Kind::Uniqueness, what).into()
        } else {
            error
        }
    }
}

fn read(of: Of, sent: Value) -> Read<Said> {
    let mut said = whole(of, sent)?;
    match of {
        Of::Person => {
            said.entry("active").or_insert(Value::Bool(true));
        }
        Of::Team => {
            said.remove("members");
        }
    }
    external(&said)?;
    Ok(said)
}

async fn told(tx: &Tx, of: Of, id: Uuid) -> Result<()> {
    let kind = match of {
        Of::Person => "directory.person",
        Of::Team => "directory.team",
    };
    tx.about(kind, id);
    tx.tell(Changed).await
}

pub(crate) async fn create(tx: &Tx, of: Of, sent: Value) -> Result<Uuid> {
    let members = match of {
        Of::Person => None,
        Of::Team => Some(Members::whole(&sent)?),
    };
    let said = read(of, sent)?;
    let id = tx.new_id::<Uuid>().uuid();
    let (name, sql) = match of {
        Of::Person => (
            "userName",
            "INSERT INTO roka_directory.person (id, username, external, said, created_at, changed_at) VALUES ($1, $2, $3, $4, $5, $5)",
        ),
        Of::Team => (
            "displayName",
            "INSERT INTO roka_directory.team (id, name, external, said, created_at, changed_at) VALUES ($1, $2, $3, $4, $5, $5)",
        ),
    };
    let name = key(text(&said, name).unwrap_or_default());
    let external = external(&said)?.map(str::to_owned);
    tx.execute(
        sql,
        &[&id, &name, &external, &Value::Object(said), &tx.now()],
    )
    .await
    .map_err(taken(of))?;
    if let Some(members) = members {
        members.put(tx, id).await?;
    }
    told(tx, of, id).await?;
    Ok(id)
}

async fn locked(tx: &Tx, of: Of, id: Uuid) -> Result<Said> {
    let sql = format!("{} AND id = $1 FOR UPDATE", rows_of(of));
    let row: Option<Row> = tx.maybe(&sql, &[&id]).await?;
    match row.ok_or_else(Refusal::not_found)?.said {
        Value::Object(said) => Ok(said),
        _ => Ok(Said::new()),
    }
}

async fn save(
    tx: &Tx,
    of: Of,
    id: Uuid,
    (was, said): (Said, Said),
    members: Option<Members>,
) -> Result<()> {
    let moved = match members {
        Some(members) => members.put(tx, id).await?,
        None => false,
    };
    if was == said && !moved {
        return Ok(());
    }
    let (name, sql) = match of {
        Of::Person => (
            "userName",
            "UPDATE roka_directory.person SET username = $2, external = $3, said = $4, changed_at = $5 WHERE id = $1",
        ),
        Of::Team => (
            "displayName",
            "UPDATE roka_directory.team SET name = $2, external = $3, said = $4, changed_at = $5 WHERE id = $1",
        ),
    };
    let name = key(text(&said, name).unwrap_or_default());
    let external = external(&said)?.map(str::to_owned);
    tx.execute(
        sql,
        &[&id, &name, &external, &Value::Object(said), &tx.now()],
    )
    .await
    .map_err(taken(of))?;
    told(tx, of, id).await
}

pub(crate) async fn replace(tx: &Tx, of: Of, id: &str, sent: Value) -> Result<()> {
    let id = id_of(id)?;
    let was = locked(tx, of, id).await?;
    let members = match of {
        Of::Person => None,
        Of::Team => Some(Members::whole(&sent)?),
    };
    let said = read(of, sent)?;
    save(tx, of, id, (was, said), members).await
}

pub(crate) async fn change(tx: &Tx, of: Of, id: &str, sent: Value) -> Result<()> {
    let id = id_of(id)?;
    let was = locked(tx, of, id).await?;
    let mut said = was.clone();
    let mut members = Members::default();
    for one in operations(of, sent)? {
        let about_members = one
            .path
            .as_ref()
            .is_some_and(|path| of == Of::Team && same(&path.at.name, "members"));
        if about_members {
            members.then(&one)?;
        } else {
            apply(of, &mut said, one)?;
        }
    }
    let said = read(of, Value::Object(said))?;
    let members = (members != Members::default()).then_some(members);
    save(tx, of, id, (was, said), members).await
}

pub(crate) async fn delete(tx: &Tx, of: Of, id: &str) -> Result<()> {
    let id = id_of(id)?;
    let was = locked(tx, of, id).await?;
    tx.execute(
        "DELETE FROM roka_directory.member WHERE member_id = $1",
        &[&id],
    )
    .await?;
    match of {
        Of::Person => {
            let kept = crate::listed::who(was);
            tx.execute(
                "UPDATE roka_directory.person SET said = $2, external = NULL, gone_at = $3, changed_at = $3 WHERE id = $1",
                &[&id, &Value::Object(kept), &tx.now()],
            )
            .await?;
        }
        Of::Team => {
            tx.execute("DELETE FROM roka_directory.team WHERE id = $1", &[&id])
                .await?;
        }
    }
    told(tx, of, id).await
}
