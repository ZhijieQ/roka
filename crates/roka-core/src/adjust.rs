use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use anyhow::anyhow;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value as Json;
use uuid::Uuid;

use crate::{Fault, Memory, Permission, PlaceAt, Reader, Result, Schema, Shape, memory::InMemory};
use roka_schema::{InRange, in_place, limit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingGroup {
    pub name: &'static str,
    pub title: &'static str,
    /// Those in it are changed also while the system may only be looked at.
    pub always: bool,
}

impl SettingGroup {
    pub const fn new(name: &'static str, title: &'static str) -> Self {
        Self {
            name,
            title,
            always: false,
        }
    }
    /// Those in it are changed also while the system as a whole may only be looked at ([`crate::Bounds`]), for the reason given.
    #[must_use]
    pub const fn always(self, _why: &'static str) -> Self {
        Self {
            always: true,
            ..self
        }
    }
}

pub const OLD_DATA: SettingGroup = SettingGroup::new("old_data", "Old data");

/// One of them: `const MOST: Setting<i32> = Setting::new("orders.most_items", "Most items in one order", || 50).least(1);`
pub struct Setting<T: 'static> {
    /// `orders.most_items`: what it is for, and what it is.
    pub name: &'static str,
    pub title: &'static str,
    /// What it is where nobody has set it.
    pub usual: fn() -> T,
    /// What it may be set to, beside what its type says.
    pub fits: fn(&T) -> bool,
    /// Of a number, or of the amount of money: no less, and no more. A page says so before it is sent.
    pub least: Option<i64>,
    pub most: Option<i64>,
    /// It is one for everything: no place has its own.
    pub for_all: bool,
    pub group: Option<SettingGroup>,
    /// What lets somebody change it; none: what its module says of all of its own, else `settings.manage`.
    pub changed_by: Option<Permission>,
}

impl<T> PartialEq for Setting<T> {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}
impl<T> Eq for Setting<T> {}
impl<T> std::fmt::Debug for Setting<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Setting({})", self.name)
    }
}

impl<T> Setting<T> {
    pub const fn new(name: &'static str, title: &'static str, usual: fn() -> T) -> Self {
        Self {
            name,
            title,
            usual,
            fits: |_| true,
            least: None,
            most: None,
            for_all: false,
            group: None,
            changed_by: None,
        }
    }
    /// It is changed by whoever holds this, where he holds it, and by nobody else: one that is another's to say than the rest of its module.
    #[must_use]
    pub const fn changed_by(self, permission: Permission) -> Self {
        Self {
            changed_by: Some(permission),
            ..self
        }
    }
    #[must_use]
    pub const fn in_group(self, group: SettingGroup) -> Self {
        Self {
            group: Some(group),
            ..self
        }
    }
    /// One for everything, and none of its own for a place: what is reckoned for the whole firm at once. A page offers no place for it.
    #[must_use]
    pub const fn for_all(self) -> Self {
        Self {
            for_all: true,
            ..self
        }
    }
    /// A number that is no less than this, or money of no less an amount; one that may be left out may still be.
    #[must_use]
    pub const fn least(self, least: i64) -> Self
    where
        T: InRange,
    {
        Self {
            least: Some(least),
            ..self
        }
    }
    /// A number that is no more than this.
    #[must_use]
    pub const fn most(self, most: i64) -> Self
    where
        T: InRange,
    {
        Self {
            most: Some(most),
            ..self
        }
    }
    /// What no bound says: what it is has to stand in the system's words for the setting, for a refusal of it says no more.
    #[must_use]
    pub const fn fits(self, fits: fn(&T) -> bool) -> Self {
        Self { fits, ..self }
    }
    fn is_within(&self, value: &Json) -> bool {
        let number = value.get("amount").unwrap_or(value);
        let least = |by: i64| match number.as_i64() {
            Some(n) => n >= by,
            None => number.as_f64().is_none_or(|n| n >= by as f64),
        };
        let most = |by: i64| match number.as_i64() {
            Some(n) => n <= by,
            None => number.as_f64().is_none_or(|n| n <= by as f64),
        };
        self.least.is_none_or(least) && self.most.is_none_or(most)
    }

    fn bounded(&self) -> Json
    where
        T: Schema,
    {
        let mut schema = T::schema();
        for (name, bound) in [("minimum", self.least), ("maximum", self.most)] {
            if let Some(bound) = bound {
                limit(&mut schema, name, bound.into());
            }
        }
        schema
    }
}

/// A setting, whatever it is of.
pub trait AnySetting: Send + Sync {
    fn name(&self) -> &'static str;
    fn title(&self) -> &'static str;
    /// Whether a place may have its own.
    fn in_places(&self) -> bool;
    fn group(&self) -> Option<SettingGroup>;
    /// What lets somebody change it, where it says so by itself.
    fn changed_by(&self) -> Option<Permission>;
    fn usual(&self) -> Json;
    /// What may be there, as JSON Schema says it.
    fn schema(&self) -> Json;
    /// What is wrong with it, each with where in it (nothing: the whole of it) and by its code; nothing where it may be set so.
    fn faults(&self, value: &Json) -> Vec<Fault>;
}

impl<T: Schema + Serialize + DeserializeOwned + Send + Sync + 'static> AnySetting for Setting<T> {
    fn name(&self) -> &'static str {
        self.name
    }
    fn title(&self) -> &'static str {
        self.title
    }
    fn in_places(&self) -> bool {
        !self.for_all
    }
    fn group(&self) -> Option<SettingGroup> {
        self.group
    }
    fn changed_by(&self) -> Option<Permission> {
        self.changed_by
    }
    fn usual(&self) -> Json {
        serde_json::to_value((self.usual)()).unwrap_or_default()
    }
    fn schema(&self) -> Json {
        let mut schema = self.bounded();
        in_place(&mut schema);
        schema
    }
    fn faults(&self, value: &Json) -> Vec<Fault> {
        let whole = |code: &str| vec![Fault::new("", code)];
        let faults = match Shape::new(&self.bounded()) {
            Ok(shape) => shape.check(value),
            Err(_) => whole("invalid"),
        };
        if !faults.is_empty() {
            return faults;
        }
        match serde_json::from_value::<T>(value.clone()) {
            Ok(value) if (self.fits)(&value) => Vec::new(),
            Ok(_) => whole("setting_does_not_fit"),
            Err(_) => whole("invalid"),
        }
    }
}

/// What some settings are where nobody set them, as the system says instead of what they are of themselves (`App::usual`): a
/// setting of Roka's that this system wants otherwise from the start.
#[derive(Default)]
pub struct Usual(pub HashMap<&'static str, Json>);

impl Usual {
    /// What a setting is where nobody set it, in this system.
    pub fn of(&self, setting: &dyn AnySetting) -> Json {
        self.0
            .get(setting.name())
            .cloned()
            .unwrap_or_else(|| setting.usual())
    }
}

/// Where it is told that a setting was changed.
pub const SETTINGS_CHANGED: &str = "roka.settings";

/// What is set, by name: for everything, and for some places. Kept in memory, and read anew when something was changed.
pub struct Values {
    kept: InMemory<Set>,
    known: HashSet<&'static str>,
}

#[derive(Default)]
struct Set(HashMap<String, Vec<(Option<(String, Uuid)>, Json)>>);

impl Values {
    /// Of the settings of these names, which are all there are.
    pub fn of(known: impl IntoIterator<Item = &'static str>) -> Self {
        Self {
            kept: InMemory::default(),
            known: known.into_iter().collect(),
        }
    }

    async fn now(&self, db: &Reader) -> Result<Arc<Set>> {
        db.in_memory(Memory::Settings, &self.kept, Self::read).await
    }
    async fn read(db: &Reader) -> Result<Set> {
        let rows: Vec<Row> = db
            .all(
                "SELECT name, place_kind, place_id, value FROM roka.setting",
                &[],
            )
            .await?;
        let mut set = Set::default();
        for row in rows {
            let at = row.place_kind.zip(row.place_id);
            set.0.entry(row.name).or_default().push((at, row.value));
        }
        Ok(set)
    }
}

impl Set {
    fn get(&self, name: &str, at: Option<PlaceAt>, above: &[Uuid]) -> Option<Json> {
        let all = self.0.get(name)?;
        let in_place = |id: Uuid, kind: &str| {
            all.iter()
                .find(|(place, _)| place.as_ref().is_some_and(|(k, i)| k == kind && *i == id))
        };
        let here = at.and_then(|at| {
            std::iter::once(at.id)
                .chain(above.iter().copied())
                .find_map(|id| in_place(id, at.place.name))
        });
        here.or_else(|| all.iter().find(|(place, _)| place.is_none()))
            .map(|(_, value)| value.clone())
    }
}

#[derive(crate::Record)]
struct Row {
    name: String,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    value: Json,
}

impl Reader {
    /// A setting as it is now: in this place, where it has its own, else in the nearest place it is within that has, else for
    /// everything, else as nobody set it. What was set when the
    /// program took something else counts as not set, and that is in the log.
    pub async fn setting<T: DeserializeOwned>(
        &self,
        setting: &Setting<T>,
        at: Option<PlaceAt>,
    ) -> Result<T> {
        let usual = || {
            let ours = self.context().shared::<Usual>().ok();
            let said = ours.and_then(|u| u.0.get(setting.name).cloned());
            said.and_then(|said| serde_json::from_value(said).ok())
                .unwrap_or_else(setting.usual)
        };
        let Some(set) = self.set_for(setting.name, !setting.for_all, at).await? else {
            return Ok(usual());
        };
        let within = setting.is_within(&set);
        match serde_json::from_value::<T>(set) {
            Ok(value) if within && (setting.fits)(&value) => Ok(value),
            Ok(_) | Err(_) => {
                tracing::error!(
                    setting = setting.name,
                    "what is set does not fit any more: the usual one counts"
                );
                Ok(usual())
            }
        }
    }

    /// The same of one that is known by its name alone, as JSON.
    #[doc(hidden)]
    pub async fn setting_as_json(
        &self,
        setting: &dyn AnySetting,
        at: Option<PlaceAt>,
    ) -> Result<Json> {
        let set = self.set_for(setting.name(), setting.in_places(), at);
        let set = set.await?;
        if let Some(set) = set.filter(|set| setting.faults(set).is_empty()) {
            return Ok(set);
        }
        Ok(match self.context().shared::<Usual>() {
            Ok(ours) => ours.of(setting),
            Err(_) => setting.usual(),
        })
    }

    async fn set_for(
        &self,
        name: &str,
        in_places: bool,
        at: Option<PlaceAt>,
    ) -> Result<Option<Json>> {
        let values: Arc<Values> = self.context().shared()?;
        if !values.known.contains(name) {
            return Err(anyhow!("the setting {name} is not registered: Module::setting").into());
        }
        let values = values.now(self).await?;
        let at = at.filter(|_| in_places);
        let above = match at {
            Some(at) => self.trees().await?.above(at),
            None => Vec::new(),
        };
        Ok(values.get(name, at, &above))
    }

    /// A setting of money with a value for each currency, in the currency of `money`: what has none there is refused
    /// (`currency_not_configured`), never changed into another or taken as none.
    pub async fn setting_in(
        &self,
        setting: &Setting<roka_values::Each>,
        at: Option<PlaceAt>,
        money: &roka_values::Money,
    ) -> Result<roka_values::Money> {
        let each = self.setting(setting, at).await?;
        match each.of(&money.currency) {
            Some(value) => Ok(value.clone()),
            None => Err(crate::refuse(roka_values::NOT_CONFIGURED)),
        }
    }
}
