//! What the people who run a system may set for themselves while it runs: a limit, a number of days. The program knows each by its
//! name, with what it is where nobody has set it; one place can have its own.

use std::{collections::HashMap, sync::Arc};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value as Json;
use uuid::Uuid;

use crate::{Fault, PlaceAt, Reader, Result, Schema, Shape, memory::InMemory};
use roka_schema::in_place;

/// One of them: `const MOST: Setting<i32> = Setting::new("orders.most_items", "Most items in one order", || 50).least(1);`
pub struct Setting<T: 'static> {
    /// `orders.most_items`: what it is for, and what it is.
    pub name: &'static str,
    pub title: &'static str,
    /// What it is where nobody has set it.
    pub usual: fn() -> T,
    /// What it may be set to, beside what its type says.
    pub fits: fn(&T) -> bool,
    /// Of a number: no less, and no more. A page says so before it is sent.
    pub least: Option<i64>,
    pub most: Option<i64>,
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
        }
    }
    /// A number that is no less than this; one that may be left out may still be.
    #[must_use]
    pub const fn least(self, least: i64) -> Self {
        Self {
            least: Some(least),
            ..self
        }
    }
    /// A number that is no more than this.
    #[must_use]
    pub const fn most(self, most: i64) -> Self {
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
    /// How a number is out of its bounds; what is none is within them.
    fn out_of_bounds(&self, value: &Json) -> Option<&'static str> {
        let n = value.as_i64()?;
        if self.least.is_some_and(|least| n < least) {
            Some("too_small")
        } else if self.most.is_some_and(|most| n > most) {
            Some("too_large")
        } else {
            None
        }
    }
}

/// The bounds of a number, said of each number a schema may be.
fn bounded(schema: &mut Json, least: Option<i64>, most: Option<i64>) {
    if let Some(parts) = schema.get_mut("anyOf").and_then(Json::as_array_mut) {
        for part in parts {
            bounded(part, least, most);
        }
        return;
    }
    let is_number = |t: &Json| matches!(t.as_str(), Some("integer" | "number"));
    let number = schema
        .get("type")
        .is_some_and(|t| is_number(t) || t.as_array().is_some_and(|all| all.iter().any(is_number)));
    let Some(schema) = schema.as_object_mut().filter(|_| number) else {
        return;
    };
    for (name, bound) in [("minimum", least), ("maximum", most)] {
        if let Some(bound) = bound {
            schema.insert(name.to_owned(), bound.into());
        }
    }
}

/// A setting, whatever it is of.
pub trait AnySetting: Send + Sync {
    fn name(&self) -> &'static str;
    fn title(&self) -> &'static str;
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
    fn usual(&self) -> Json {
        serde_json::to_value((self.usual)()).unwrap_or_default()
    }
    fn schema(&self) -> Json {
        let mut schema = T::schema();
        bounded(&mut schema, self.least, self.most);
        in_place(&mut schema);
        schema
    }
    fn faults(&self, value: &Json) -> Vec<Fault> {
        let whole = |code: &str| vec![Fault::new("", code)];
        let faults = match Shape::new(&T::schema()) {
            Ok(shape) => shape.check(value),
            Err(_) => whole("invalid"),
        };
        if !faults.is_empty() {
            return faults;
        }
        if let Some(code) = self.out_of_bounds(value) {
            return whole(code);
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

/// What is set, by name: for everything, and for some places. Read from the database when something was changed.
#[derive(Default)]
pub struct Values(InMemory<Set>);

#[derive(Default)]
struct Set(HashMap<String, Vec<(Option<(String, Uuid)>, Json)>>);

impl Values {
    /// Something was changed: read anew before it is asked next.
    pub fn changed(&self) {
        self.0.changed();
    }

    async fn now(&self, db: &Reader) -> Result<Arc<Set>> {
        if let Some(kept) = self.0.get() {
            return Ok(kept);
        }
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
        Ok(self.0.keep_of(db, set))
    }
}

impl Set {
    /// Where it is set: in the place itself, else in the nearest it is within (`above`), else for everything.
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
        let values: Arc<Values> = self.context().shared()?;
        let values = values.now(self).await?;
        let above = match at {
            Some(at) => self.context().places.above_in(self, at).await?,
            None => Vec::new(),
        };
        let usual = || {
            let ours = self.context().shared::<Usual>().ok();
            let said = ours.and_then(|u| u.0.get(setting.name).cloned());
            said.and_then(|said| serde_json::from_value(said).ok())
                .unwrap_or_else(setting.usual)
        };
        let Some(set) = values.get(setting.name, at, &above) else {
            return Ok(usual());
        };
        let within = setting.out_of_bounds(&set).is_none();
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
