//! The routes by which the people who run a system change its settings while it runs.

use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use jiff::Timestamp;
use roka_core::{
    Account, AnySetting, Choice, Cut, Fault, Id, PartAsked, Permission, Reader, Record, Refusal,
    Result, RowsOf, SETTINGS_CHANGED, Schema, Topic, Tx, Usual, refuse,
};
use roka_web::{Json, Module, Path, Query, SIGNED_IN, delete, get, put};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::at::At;

/// To change the settings of the modules that name no permission of their own for it (`Module::settings_by`), where it is held.
pub const MANAGE_SETTINGS: Permission =
    Permission::new("settings.manage", "Change the settings").in_any_place();

#[derive(Clone, Copy)]
pub(crate) struct Registered {
    pub setting: &'static dyn AnySetting,
    pub module: &'static str,
    pub by: Permission,
}

impl Registered {
    fn always(&self) -> bool {
        self.setting.group().is_some_and(|group| group.always)
    }
    /// While the system may only be looked at, a setting is not changed but where it says so.
    async fn may_change(&self, tx: &Tx) -> Result<()> {
        let within = tx.within().await?;
        within.lets(self.module, self.always())
    }
    pub(crate) fn told(&self, ours: &Usual) -> Seen {
        let Self {
            setting,
            module,
            by,
        } = self;
        Seen {
            name: setting.name().to_owned(),
            title: setting.title().to_owned(),
            module: (*module).to_owned(),
            permission: by.name.to_owned(),
            group: setting.group().map(|group| Group {
                name: group.name.to_owned(),
                title: group.title.to_owned(),
            }),
            in_places: setting.in_places(),
            always: self.always(),
            schema: setting.schema(),
            usual: ours.of(*setting),
            set: Vec::new(),
        }
    }
}

pub(crate) struct Known(pub Vec<Registered>);

pub(crate) fn module() -> Module {
    Module::new("settings")
        .permissions(&[MANAGE_SETTINGS])
        .routes([
            get("/api/settings", SIGNED_IN, settings),
            get("/api/settings/{name}/changes", SIGNED_IN, changes),
            put("/api/settings/{name}", SIGNED_IN, change)
                .refuses(&[
                    "place_missing",
                    "place_unknown",
                    "setting_does_not_fit",
                    "setting_is_for_all",
                ])
                .always("what is watched of the system goes on; each other is refused by itself")
                .confirmed(),
            delete("/api/settings/{name}", SIGNED_IN, take_back)
                .refuses(&["place_missing", "place_unknown"])
                .always("what is watched of the system goes on; each other is refused by itself")
                .confirmed(),
        ])
}

#[derive(Serialize, Schema)]
#[schema(name = "SettingSeen")]
pub(crate) struct Seen {
    name: String,
    title: String,
    module: String,
    /// Who holds it may change this one, where he holds it.
    permission: String,
    group: Option<Group>,
    /// Whether a place may have its own; else it is one for everything.
    in_places: bool,
    /// It may be changed also while the system may only be looked at.
    always: bool,
    /// What may be set, as JSON Schema says it.
    schema: Value,
    /// Where nobody has set it.
    usual: Value,
    /// What is set, for everything or for a place: where the caller may change it, and what counts there where nothing is set.
    set: Vec<Set>,
}

#[derive(Serialize, Schema)]
#[schema(name = "SettingGroup")]
struct Group {
    name: String,
    title: String,
}

#[derive(Serialize, Schema, Record)]
#[schema(name = "SettingSet")]
struct Set {
    name: String,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    value: Value,
    /// Who set it, and when.
    changed_by: Option<Id<Account>>,
    changed_at: Timestamp,
}

/// The places he may change a setting for, and those they are within, whose settings count there too.
struct Reached {
    everything: bool,
    places: HashMap<String, BTreeSet<Uuid>>,
}

impl Reached {
    async fn of(db: &Reader, permission: Permission) -> Result<Self> {
        let reach = db.reach(permission);
        let trees = db.trees().await?;
        let mut places = HashMap::new();
        for (kind, ids) in &reach.places {
            let mut all: BTreeSet<Uuid> = ids.iter().copied().collect();
            if let Some(place) = db.context().places.named(kind) {
                for id in ids {
                    all.extend(trees.above(place.at(*id)));
                }
            }
            places.insert(kind.clone(), all);
        }
        Ok(Self {
            everything: reach.everything,
            places,
        })
    }
    fn has(&self, kind: Option<&str>, id: Option<Uuid>) -> bool {
        match (kind, id) {
            (Some(kind), Some(id)) => {
                self.everything || self.places.get(kind).is_some_and(|ids| ids.contains(&id))
            }
            _ => true,
        }
    }
}

async fn settings(db: Reader) -> Result<Json<Vec<Seen>>> {
    let known: Arc<Known> = db.shared()?;
    let mine = |one: &&Registered| db.require_anywhere(one.by).is_ok();
    let mine: Vec<_> = known.0.iter().filter(mine).collect();
    if mine.is_empty() {
        db.require_anywhere(MANAGE_SETTINGS)?;
    }
    let ours: Arc<Usual> = db.shared()?;
    let mut set: HashMap<String, Vec<Set>> = HashMap::new();
    let all: Vec<Set> = db
        .all(
            "SELECT name, place_kind, place_id, value, changed_by, changed_at FROM roka.setting ORDER BY name",
            &[],
        )
        .await?;
    for one in all {
        set.entry(one.name.clone()).or_default().push(one);
    }
    let mut reached: HashMap<&str, Reached> = HashMap::new();
    let mut seen = Vec::new();
    for one in mine {
        if !reached.contains_key(one.by.name) {
            reached.insert(one.by.name, Reached::of(&db, one.by).await?);
        }
        let reached = &reached[one.by.name];
        let mut set = set.remove(one.setting.name()).unwrap_or_default();
        set.retain(|set| reached.has(set.place_kind.as_deref(), set.place_id));
        seen.push(Seen {
            set,
            ..one.told(&ours)
        });
    }
    Ok(Json(seen))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum Way {
    Person,
    Program,
    Assistant,
    System,
}

#[derive(Serialize, Schema, Record)]
#[schema(name = "SettingChange")]
struct Changed {
    id: Uuid,
    at: Timestamp,
    /// By whose right.
    account_id: Option<Id<Account>>,
    /// Who did it, where that is somebody else.
    acting_id: Option<Id<Account>>,
    way: Way,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    /// Each side as a list of one; empty where nothing was set there.
    was: Value,
    became: Value,
}

async fn changes(
    db: Reader,
    Path(name): Path<String>,
    Query(part): Query<PartAsked>,
) -> Result<Json<Cut<Changed>>> {
    let by = known(&db, &name)?.by;
    db.require_anywhere(by)?;
    let reached = Reached::of(&db, by).await?;
    let (kinds, ids): (Vec<&str>, Vec<Uuid>) = reached
        .places
        .iter()
        .flat_map(|(kind, ids)| ids.iter().map(move |id| (kind.as_str(), *id)))
        .unzip();
    let actions = [
        "settings.put_settings_name",
        "settings.delete_settings_name",
    ];
    let rows = RowsOf {
        list: &format!("changes of {name}"),
        kind: "audit",
        of: None,
        sql: "SELECT * FROM (SELECT h.id, h.at, h.account_id, h.acting_id, h.way, h.detail #>> '{setting,place_kind}' AS place_kind, (h.detail #>> '{setting,place_id}')::uuid AS place_id,
           h.detail #> '{setting,was}' AS was, h.detail #> '{setting,became}' AS became
         FROM roka.audit h WHERE h.action = ANY ($1) AND h.outcome = 'done' AND h.detail #>> '{setting,name}' = $2) h
         WHERE $3 OR place_id IS NULL OR (place_kind, place_id) IN (SELECT * FROM unnest($4::text[], $5::uuid[]))",
        with: &[
            &actions.as_slice(),
            &name,
            &reached.everything,
            &kinds,
            &ids,
        ],
    };
    db.part_of(rows, &part, |one: &Changed| one.id)
        .await
        .map(Json)
}

#[derive(Deserialize, Schema)]
#[schema(name = "SettingValue")]
struct Change {
    value: Value,
}

fn known(db: &Reader, name: &str) -> Result<Registered> {
    let known: Arc<Known> = db.shared()?;
    known
        .0
        .iter()
        .find(|one| one.setting.name() == name)
        .copied()
        .ok_or_else(|| Refusal::not_found().into())
}

/// A field within another; the whole of it where no field is said.
fn within(of: &str, field: &str) -> String {
    if field.is_empty() {
        of.to_owned()
    } else {
        format!("{of}.{field}")
    }
}

/// Counts from the next request on, in every instance.
fn told(tx: &Tx) {
    tx.changed(Topic::new(SETTINGS_CHANGED));
}

async fn change(
    tx: Tx,
    Path(name): Path<String>,
    Query(at): Query<At>,
    Json(input): Json<Change>,
) -> Result<()> {
    let one = known(&tx, &name)?;
    let Registered { setting, by, .. } = one;
    at.require(&tx, by)?;
    one.may_change(&tx).await?;
    if at.place_kind.is_some() && !setting.in_places() {
        return Err(refuse("setting_is_for_all"));
    }
    let faults = setting.faults(&input.value);
    if !faults.is_empty() {
        let mut no = Refusal::new(422, "setting_does_not_fit");
        no.faults = faults
            .into_iter()
            .map(|fault| Fault::new(within("value", &fault.field), fault.code))
            .collect();
        return Err(no.into());
    }
    let before: Option<Value> = tx
        .scalar(
            "SELECT (SELECT value FROM roka.setting WHERE name = $1 AND place_kind IS NOT DISTINCT FROM $2 AND place_id IS NOT DISTINCT FROM $3 FOR UPDATE)",
            &[&name, &at.place_kind, &at.place_id],
        )
        .await?;
    tx.execute(
        "INSERT INTO roka.setting (name, place_kind, place_id, value, changed_by, changed_at) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (name, place_kind, place_id) DO UPDATE SET value = excluded.value, changed_by = excluded.changed_by, changed_at = excluded.changed_at",
        &[&name, &at.place_kind, &at.place_id, &input.value, &tx.caller().account, &tx.now()],
    )
    .await?;
    let was: Vec<Value> = before.into_iter().collect();
    tx.note("setting", serde_json::json!({"name": name, "place_kind": at.place_kind, "place_id": at.place_id, "was": was, "became": [input.value]}));
    told(&tx);
    Ok(())
}

/// What was set where nothing is any more.
#[derive(Record)]
struct Taken {
    value: Value,
}

async fn take_back(tx: Tx, Path(name): Path<String>, Query(at): Query<At>) -> Result<()> {
    let one = known(&tx, &name)?;
    at.require(&tx, one.by)?;
    one.may_change(&tx).await?;
    // `one`: none set there is 404.
    let before: Taken = tx
        .one(
            "DELETE FROM roka.setting WHERE name = $1 AND place_kind IS NOT DISTINCT FROM $2 AND place_id IS NOT DISTINCT FROM $3 RETURNING value",
            &[&name, &at.place_kind, &at.place_id],
        )
        .await?;
    tx.note(
        "setting",
        serde_json::json!({"name": name, "place_kind": at.place_kind, "place_id": at.place_id, "was": [before.value], "became": []}),
    );
    told(&tx);
    Ok(())
}
