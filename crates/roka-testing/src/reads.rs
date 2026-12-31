use std::{
    collections::{BTreeMap, HashMap},
    fmt,
};

use futures_util::StreamExt as _;
use serde_json::{Value, json};

use crate::{Client, TestApp, strangers};

const AT_ONCE: usize = 8;
const RECORDS: usize = 3;
const ALL_THERE: &str = "does_all_there";

/// What came of asking every address that is read.
#[derive(Debug, Default)]
pub struct Reads {
    /// Those that broke, with who asked and why.
    pub broken: Vec<String>,
    /// Those of the system's own modules that told nobody anything, with what was said instead: something is to be given for them, or to be there.
    pub not_told: Vec<String>,
    /// Those of them no record is there for.
    pub no_record: Vec<String>,
    /// What was given for no address there is.
    pub for_nothing: Vec<String>,
}

impl Reads {
    pub fn is_empty(&self) -> bool {
        self.all().iter().all(|(_, these)| these.is_empty())
    }
    fn all(&self) -> [(&'static str, &[String]); 4] {
        [
            ("broke", &self.broken),
            ("told nobody anything", &self.not_told),
            ("no record is there for", &self.no_record),
            ("given for no address there is", &self.for_nothing),
        ]
    }
}

impl fmt::Display for Reads {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (what, these) in self.all() {
            if !these.is_empty() {
                writeln!(f, "{what}:\n  {}", these.join("\n  "))?;
            }
        }
        Ok(())
    }
}

struct Read<'a> {
    path: &'a str,
    asked: String,
    as_file: bool,
    own: bool,
    kinds: HashMap<&'a str, &'a str>,
}

#[derive(Default)]
struct Told {
    tried: Vec<String>,
    instead: Option<String>,
    is_over: bool,
}

type Lists = HashMap<String, Vec<(String, Vec<Value>)>>;

#[derive(Default)]
struct Records<'a> {
    his: Lists,
    before: Lists,
    list_of: HashMap<&'a str, &'a str>,
    in_tables: HashMap<&'a str, Vec<String>>,
}

impl Records<'_> {
    fn put_into(&self, at: &str, kinds: &HashMap<&str, &str>) -> Vec<String> {
        let Some((before, rest)) = at.rsplit_once('{') else {
            return vec![at.to_owned()];
        };
        let (name, after) = rest.split_once('}').unwrap_or((rest, ""));
        let list = before.trim_end_matches('/');
        let kind = kinds.get(name).copied().unwrap_or(name);
        let (mut all, mut these) = (Vec::new(), Vec::new());
        for lists in [&self.his, &self.before] {
            for (at, entries) in lists.get(list).into_iter().flatten() {
                all.extend(ids(entries, name).map(|id| format!("{at}/{id}{after}")));
            }
            let of_kind = self.list_of.get(kind).and_then(|list| lists.get(*list));
            for (_, entries) in of_kind.into_iter().flatten() {
                these.extend(ids(entries, "id"));
            }
        }
        if all.is_empty() {
            these.extend(self.in_tables.get(kind).into_iter().flatten().cloned());
            for before in self.put_into(before, kinds) {
                all.extend(these.iter().map(|id| format!("{before}{id}{after}")));
            }
        }
        all
    }
}

fn ids(entries: &[Value], name: &str) -> impl Iterator<Item = String> {
    entries.iter().filter_map(move |one| {
        let id = one.get(name).or_else(|| one.get("id"))?;
        Some(as_text(id))
    })
}

fn as_text(one: &Value) -> String {
    one.as_str().map_or_else(|| one.to_string(), str::to_owned)
}

impl TestApp {
    /// Asks every address that is read (`GET`) for all that is there: once as the administrator, once as `his`, who is given a role with every permission that can
    /// be held in `place` (`("store", &id)`), and that there alone: only of him the rules of the records are asked. So it is called when all is there that there
    /// is to be.
    /// What an address needs is taken from the description of the system: a record from the list the address is under, or of the kind it is for; a day and the like
    /// is made up. What cannot be found like that is `given`: the address with it, as often as one likes, `{order}` standing for a record of that kind:
    /// `"/api/sales?from=2027-01-01&store_id={store}"`.
    pub async fn reads(&self, his: &Client, place: (&str, &str), given: &[&str]) -> Reads {
        let server = &self.program.server;
        let described = server.describe(self.program.name, self.program.version);
        let paths = described["paths"].as_object();
        let paths: BTreeMap<&str, &Value> = paths
            .into_iter()
            .flatten()
            .filter_map(|(path, all)| Some((path.as_str(), all.get("get")?)))
            .collect();
        let mut found = Reads::default();
        let mut its: HashMap<&str, Vec<String>> = HashMap::new();
        for one in given {
            let written = one.split('?').next().unwrap_or_default();
            let as_is = paths.keys().find(|path| **path == written);
            let filled = || paths.keys().find(|path| is_at(path, written));
            match as_is.or_else(filled) {
                Some(path) => its.entry(path).or_default().push((*one).to_owned()),
                None => found.for_nothing.push((*one).to_owned()),
            }
        }

        let (mut reads, mut records) = (Vec::new(), Records::default());
        for (path, operation) in &paths {
            let kinds = kinds_of(path, operation);
            if let Some((list, name)) = path.strip_suffix('}').and_then(|p| p.split_once("/{"))
                && let (Some(kind), true) = (kinds.get(name), paths.contains_key(list))
            {
                records.list_of.insert(kind, list);
            }
            let own = operation["tags"][0].as_str();
            let own = own.is_some_and(|module| server.own().contains(&module));
            let asked = its
                .remove(path)
                .unwrap_or_else(|| vec![with_what_it_needs(path, operation, &described)]);
            let is_file = &operation["responses"]["200"]["content"]["text/csv"];
            for asked in asked {
                for as_file in [false, true] {
                    if !as_file || is_file.is_object() {
                        reads.push(Read {
                            path,
                            asked: asked.clone(),
                            as_file,
                            own,
                            kinds: kinds.clone(),
                        });
                    }
                }
            }
        }
        for kind in self.program.cx.kinds.all() {
            let sql = format!(
                "SELECT id::text FROM {} ORDER BY id LIMIT {RECORDS}",
                kind.table
            );
            records
                .in_tables
                .insert(kind.name, self.sql(&sql, &[]).await);
        }

        let admin = self.admin().await;
        let to_admin = asked_by("the administrator", admin, &reads, &mut records, &mut found).await;
        records.before = std::mem::take(&mut records.his);
        self.may_do_all_there(his, place).await;
        let who = format!("who may do all in one {}", place.0);
        let to_him = asked_by(&who, his, &reads, &mut records, &mut found).await;
        for ((read, admins), his) in reads.iter().zip(to_admin).zip(to_him) {
            if !read.own || admins.is_over || his.is_over {
                continue;
            }
            match admins.instead.or(his.instead) {
                Some(instead) => found.not_told.push(instead),
                None => found.no_record.push(format!("GET {}", read.asked)),
            }
        }
        found
    }

    async fn may_do_all_there(&self, his: &Client, place: (&str, &str)) {
        let admin = self.admin().await;
        let all = admin.get("/api/permissions").await.ok();
        let there = all.as_array().into_iter().flatten().filter(|one| {
            let mut places = one["places"].as_array().into_iter().flatten();
            places.any(|kind| *kind == place.0)
        });
        let there: Vec<_> = there.map(|one| &one["name"]).collect();
        let role = json!({"name": ALL_THERE, "title": "Does all there", "permissions": there});
        admin.post("/api/roles", role).await.ok();
        self.grant(&his.account().await, ALL_THERE, Some(place))
            .await;
    }
}

async fn asked_by(
    called: &str,
    who: &Client,
    reads: &[Read<'_>],
    records: &mut Records<'_>,
    found: &mut Reads,
) -> Vec<Told> {
    let mut told: Vec<Told> = reads.iter().map(|_| Told::default()).collect();
    let as_file = who.clone().with_header("accept", "text/csv");
    let mut knows_lists = false;
    loop {
        let mut next = Vec::new();
        for (n, (read, told)) in reads.iter().zip(&told).enumerate() {
            let waits = !knows_lists && read.asked.contains('{');
            if waits || told.is_over || told.tried.len() == RECORDS {
                continue;
            }
            let all = records.put_into(&read.asked, &read.kinds);
            let new = all.into_iter().find(|at| !told.tried.contains(at));
            next.extend(new.map(|at| (n, at)));
        }
        if next.is_empty() && knows_lists {
            return told;
        }
        knows_lists = true;
        let mut answers = futures_util::stream::iter(next)
            .map(async |(n, at)| {
                let who = if reads[n].as_file { &as_file } else { who };
                (n, who.get(&at).await, at)
            })
            .buffered(AT_ONCE);
        while let Some((n, answer, at)) = answers.next().await {
            let (read, told) = (&reads[n], &mut told[n]);
            let kind = if read.as_file { " as a file" } else { "" };
            let said = |why: &Value| format!("GET {at}{kind}, {called}: {} {why}", answer.status);
            match answer.status {
                200..400 if read.as_file => told.is_over = true,
                200..400 => {
                    told.is_over = true;
                    let entries = answer.body.get("data").unwrap_or(&answer.body);
                    if let Some(entries) = entries.as_array() {
                        let at = at.split('?').next().unwrap_or_default().to_owned();
                        let lists = records.his.entry(read.path.to_owned()).or_default();
                        lists.push((at, entries.clone()));
                    }
                }
                500 => {
                    told.is_over = true;
                    let why = answer.body.get("cause").unwrap_or(&answer.body);
                    found.broken.push(said(why));
                }
                _ => told.instead = Some(said(&answer.body)),
            }
            told.tried.push(at);
        }
    }
}

fn is_at(path: &str, given: &str) -> bool {
    let (mut parts, mut has) = (path.split('/').peekable(), given.split('/'));
    while let Some(part) = parts.next() {
        let is_part = has
            .next()
            .is_some_and(|one| one == part || part.starts_with('{'));
        if !is_part {
            return false;
        }
        if parts.peek().is_none() && part.starts_with('{') {
            return true;
        }
    }
    has.next().is_none()
}

fn kinds_of<'a>(path: &'a str, operation: &'a Value) -> HashMap<&'a str, &'a str> {
    let kinds = strangers::parts_of(path, &operation["parameters"]);
    let names = strangers::names_in(path);
    names
        .zip(kinds)
        .filter_map(|(name, kind)| Some((name, kind?)))
        .collect()
}

fn with_what_it_needs(path: &str, operation: &Value, described: &Value) -> String {
    let all = operation["parameters"].as_array().into_iter().flatten();
    let needs = all.filter(|one| one["in"] == "query" && one["required"] == true);
    let needs = needs.filter_map(|one| {
        let (name, schema) = (one["name"].as_str()?, &one["schema"]);
        let value = match schema["x-of"].as_str() {
            Some(kind) => format!("{{{kind}}}"),
            None => as_text(&strangers::made(described, schema)?),
        };
        Some(format!("{name}={value}"))
    });
    let needs: Vec<_> = needs.collect();
    if needs.is_empty() {
        return path.to_owned();
    }
    format!("{path}?{}", needs.join("&"))
}
