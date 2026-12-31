use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use jiff::Timestamp;
use roka_core::{
    Account, AnySetting, Choice, Cut, Fault, Happening, Id, PartAsked, Permission, PlaceAt, Reader,
    Record, Refusal, Result, RowsOf, SETTINGS_CHANGED, Schema, Setting, Topic, Tx, Usual, refuse,
};
use roka_web::{Json, Module, Path, Query, SIGNED_IN, delete, get, put};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

use crate::at::At;

/// To change the settings of the modules that name no permission of their own for it (`Module::settings_by`), where it is held.
pub const MANAGE_SETTINGS: Permission =
    Permission::new("settings.manage", "Change the settings").in_any_place();

/// A setting is another than before, told in the transaction in which somebody changes it or has it be as usual again. Not told where the
/// same counts as before, nor when a new version of the program has another usual value. A place that goes to lie within another one has
/// it told by whoever moves it ([`SettingsThere`]).
#[derive(Clone, Debug)]
pub struct SettingChanged {
    pub name: &'static str,
    /// The place it was changed for, which goes for those within it too, but for one that has its own; none: for everything.
    pub at: Option<PlaceAt>,
    was: Value,
    became: Value,
}

impl SettingChanged {
    /// What counted there before, and what does now; none where it is another setting.
    pub fn of<T: DeserializeOwned>(&self, setting: &Setting<T>) -> Result<Option<(T, T)>> {
        if self.name != setting.name {
            return Ok(None);
        }
        let read = |value: &Value| serde_json::from_value(value.clone());
        Ok(Some((read(&self.was)?, read(&self.became)?)))
    }
}

impl Happening for SettingChanged {
    const NAME: &'static str = "settings.changed";
}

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
        .tells::<SettingChanged>()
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

fn within(of: &str, field: &str) -> String {
    if field.is_empty() {
        of.to_owned()
    } else {
        format!("{of}.{field}")
    }
}

/// What counts at a place, taken down before it goes to lie within another one: what it has from above may be another there. Once it
/// lies there, in the same transaction, [`SettingsThere::told`] tells of each that is ([`SettingChanged`]), as if somebody had changed it.
#[must_use = "whoever goes by a setting hears of it only once it is told"]
pub struct SettingsThere(Vec<Changing>);

impl SettingsThere {
    pub async fn before(tx: &Tx, at: PlaceAt) -> Result<Self> {
        let known: Arc<Known> = tx.shared()?;
        let all = known.0.iter().map(|one| one.setting);
        let mut all: Vec<_> = all.filter(|setting| setting.in_places()).collect();
        all.sort_unstable_by_key(|setting| setting.name());
        let names: Vec<_> = all.iter().map(|setting| setting.name()).collect();
        hold(tx, &names).await?;
        let mut there = Vec::with_capacity(all.len());
        for setting in all {
            let was = tx.setting_as_json(setting, Some(at)).await?;
            let at = Some(at);
            there.push(Changing { setting, at, was });
        }
        Ok(Self(there))
    }
    pub async fn told(self, tx: &Tx) -> Result<()> {
        for one in self.0 {
            one.done(tx).await?;
        }
        Ok(())
    }
}

async fn hold(tx: &Tx, names: &[&str]) -> Result<()> {
    let sql = "SELECT pg_advisory_xact_lock(hashtextextended('roka.setting ' || name, 0)) FROM unnest($1::text[]) WITH ORDINALITY n (name, nth) ORDER BY nth";
    tx.execute(sql, &[&names]).await?;
    Ok(())
}

struct Changing {
    setting: &'static dyn AnySetting,
    at: Option<PlaceAt>,
    was: Value,
}

impl Changing {
    async fn begin(tx: &Tx, setting: &'static dyn AnySetting, at: &At) -> Result<Self> {
        hold(tx, &[setting.name()]).await?;
        tx.changed(Topic::new(SETTINGS_CHANGED));
        let at = at.place(tx)?;
        let was = tx.setting_as_json(setting, at).await?;
        Ok(Self { setting, at, was })
    }
    async fn done(self, tx: &Tx) -> Result<()> {
        let Self { setting, at, was } = self;
        let became = tx.setting_as_json(setting, at).await?;
        if was == became {
            return Ok(());
        }
        let name = setting.name();
        tx.tell(SettingChanged {
            name,
            at,
            was,
            became,
        })
        .await
    }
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
    let changing = Changing::begin(&tx, setting, &at).await?;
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
    changing.done(&tx).await
}

#[derive(Record)]
struct Taken {
    value: Value,
}

async fn take_back(tx: Tx, Path(name): Path<String>, Query(at): Query<At>) -> Result<()> {
    let one = known(&tx, &name)?;
    at.require(&tx, one.by)?;
    one.may_change(&tx).await?;
    let changing = Changing::begin(&tx, one.setting, &at).await?;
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
    changing.done(&tx).await
}
