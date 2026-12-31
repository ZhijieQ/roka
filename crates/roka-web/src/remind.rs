use std::{collections::BTreeSet, sync::Arc};

use futures_util::future::BoxFuture;
use roka_core::{
    HangsOn, Id, Needs, Operation, Params, Reader, Resource, Result, Rule, Ruled, WayTo, nobody,
};
use roka_tasks::Length;
use serde_json::{Value, json};
use uuid::Uuid;

type Shows<T, V> = Arc<dyn Fn(&T) -> V + Send + Sync>;

/// Whoever may do something is reminded of each record of this kind of which `holds` holds, for as long as it does and he may.
/// [`crate::Module::reminder`] takes it; he has them all at `GET /api/me/reminders`.
/// It is worked out when he asks, by what he holds then: who took over sees it, who did it or may no more does not, and so nobody
/// sees one of a record he does not see. The administrator holds all there is, and is reminded only of what he was given a role for, and of
/// what nobody else holds: that is his to see to. `holds` may ask what time it is, and not who is calling.
/// ```ignore
/// Module::new("orders").reminder(
///     Reminder::new("shop.order_unpaid", Order::status.is(Status::Placed), paying())
///         .with(|order| json!({"order": order.id}))
///         .link(|order| format!("/orders/{}", order.id))
///         .again(Length::WorkingDays(1, None))
///         .after(Length::WorkingDays(3, None), may(MANAGE)),
/// )
/// ```
pub struct Reminder<T> {
    name: &'static str,
    holds: Rule<T>,
    who: Rule<T>,
    with: Shows<T, Value>,
    link: Option<Shows<T, String>>,
    again: Option<Length>,
    after: Option<(Length, Rule<T>)>,
}

impl<T: Resource> Reminder<T> {
    /// `name` is the key of its words, and the sort of notice by which he chooses where else he is told. `who`: an operation, that he
    /// could do it now, or a rule; it asks for a permission, or that the record or a row of it names him, or it would be for nobody in particular.
    pub fn new(name: &'static str, holds: Rule<T>, who: impl Into<Operation<T>>) -> Self {
        Self {
            name,
            holds,
            who: who.into().can(),
            with: Arc::new(|_| json!({})),
            link: None,
            again: None,
            after: None,
        }
    }
    /// What goes into its words, out of the record as whoever is reminded sees it.
    #[must_use]
    pub fn with(mut self, with: impl Fn(&T) -> Value + Send + Sync + 'static) -> Self {
        self.with = Arc::new(with);
        self
    }
    /// Where he does it: `/orders/1`.
    #[must_use]
    pub fn link(mut self, link: impl Fn(&T) -> String + Send + Sync + 'static) -> Self {
        self.link = Some(Arc::new(link));
        self
    }
    /// He is told outside of the system again each time so long has passed, and not only once. In his list it is all the while.
    #[must_use]
    pub fn again(mut self, every: Length) -> Self {
        self.again = Some(every);
        self
    }
    /// Where it has held for so long, these are reminded of it too. Days that whoever runs the system sets
    /// ([`Length::WorkingDaysSet`]) count for what begins to hold from then on.
    #[must_use]
    pub fn after(mut self, long: Length, who: impl Into<Operation<T>>) -> Self {
        self.after = Some((long, who.into().can()));
        self
    }
}

/// What is asked of a record for a reminder, in SQL over a row of its kind.
#[derive(Clone, Copy, Debug)]
pub enum Condition {
    /// It holds, whoever asks.
    Holds,
    /// It is for him from the first.
    Who,
    /// It is for him once it has held for so long.
    Later,
    /// He sees it.
    Seen,
    /// He sees all of its fields whole.
    Whole,
}

/// One he is reminded of, as he sees it.
pub struct ToSay {
    pub id: Uuid,
    pub with: Value,
    pub link: Option<String>,
}

type ConditionOf = dyn Fn(&Reader, Condition, &str, &mut Params) -> Result<Ruled> + Send + Sync;
type Says = dyn Fn(Reader, Vec<Uuid>) -> BoxFuture<'static, Result<Vec<ToSay>>> + Send + Sync;

/// One without its type.
#[derive(Clone)]
pub struct Reminding {
    pub name: &'static str,
    pub kind: &'static str,
    pub table: &'static str,
    pub again: Option<Length>,
    /// After how long it is for others too.
    pub after: Option<Length>,
    /// By which permissions it is for somebody.
    pub permissions: Vec<&'static str>,
    /// Of these, which are asked over the record itself; the others over another it goes through, or anywhere at all.
    pub over_it: Vec<&'static str>,
    pub elsewhere: Vec<&'static str>,
    /// It begins or ends to hold by the clock alone.
    pub is_timed: bool,
    /// The fields of the record that not all who are reminded of it see whole.
    pub covered: Vec<&'static str>,
    /// And SQL for the accounts that the records `$1`, or rows that belong to them, name as those it is for.
    pub named: Vec<String>,
    /// What it hangs on that somebody is reminded of a record: of one that hangs on its row alone it could be kept beside the record.
    pub hangs_on: HangsOn,
    /// How the rows of other tables are found from a record that say whom it is for, and whether he sees it;
    pub ways: Vec<WayTo>,
    /// and those that say whether it holds.
    pub holds_by: Vec<WayTo>,
    /// and those that say whether he sees each of its fields whole, and so what is said of it to him.
    pub whole_by: Vec<WayTo>,
    /// The settings that say after how many days.
    pub settings: Vec<&'static str>,
    /// What it wants an index for.
    pub needs: Vec<(&'static str, Needs)>,
    pub wrong: Option<String>,
    asks: Arc<ConditionOf>,
    says: Arc<Says>,
}

impl Reminding {
    /// One of its conditions, for whoever asks.
    pub fn asks(&self, db: &Reader, what: Condition, params: &mut Params) -> Result<Ruled> {
        (self.asks)(db, what, &format!("{}.", self.table), params)
    }
    /// What is said of these, as whoever asks sees each: of one he does not see, nothing.
    pub async fn says(&self, db: &Reader, ids: Vec<Uuid>) -> Result<Vec<ToSay>> {
        (self.says)(db.clone(), ids).await
    }
}

impl<T: Resource> From<Reminder<T>> for Reminding {
    fn from(one: Reminder<T>) -> Self {
        let Reminder {
            name,
            holds,
            who,
            with,
            link,
            again,
            after,
        } = one;
        let (long, up) = after.unzip();
        let whose: Vec<&Rule<T>> = std::iter::once(&who).chain(&up).collect();
        let all: Vec<&Rule<T>> = whose.iter().copied().chain([&holds]).collect();
        let broken = all.iter().find_map(|rule| rule.broken());
        let for_nobody = |rule: &&Rule<T>| {
            rule.permissions().is_empty() && rule.via().is_empty() && rule.named().is_empty()
        };
        let no_time = |long: &Length| match long {
            Length::Time(time) | Length::WorkingTime(time, _) => !time.is_positive(),
            Length::WorkingDays(days, _) => *days == 0,
            Length::WorkingDaysSet(days, _) => days.least.is_none_or(|least| least < 1),
            Length::Until(_) => true,
        };
        let in_places =
            |long: &Length| matches!(long, Length::WorkingDaysSet(days, _) if !days.for_all);
        let set = again.iter().chain(&long).filter_map(|long| {
            let &Length::WorkingDaysSet(days, _) = long else {
                return None;
            };
            Some(days.name)
        });
        let settings = set.collect();
        let wrong = if let Some(said) = broken {
            Some(said)
        } else if holds.asks_who() {
            Some(
                "its condition asks who is calling, or what he may: whom it is for is said beside it",
            )
        } else if whose.iter().any(for_nobody) {
            Some(
                "it is for whom a rule lets that asks for no permission and not that he is named: for nobody in particular",
            )
        } else if whose.iter().any(|rule| rule.is_by_right_and_name()) {
            Some(
                "it is for whoever holds a permission and is the one who is named besides: whether nobody else may, so that it falls to the administrator, cannot be told of the two together",
            )
        } else if again.iter().chain(&long).any(no_time) {
            Some(
                "it is said again, or to others, after no time or at one moment for all; days that are set are at least 1: Setting::least",
            )
        } else if again.iter().chain(&long).any(in_places) {
            Some(
                "the days after which it is said are one number for all, and set in a place they would count for nothing: Setting::for_all",
            )
        } else {
            None
        };
        let wrong = wrong.map(str::to_owned);
        let seen = T::visible();
        let fields = T::fields_seen();
        let whole_by = fields.iter().flat_map(|field| field.who().ways());
        let whole_by: BTreeSet<_> = whole_by.cloned().collect();
        let ways = whose.iter().copied().chain([&seen]);
        let ways: BTreeSet<_> = ways.flat_map(|rule| rule.ways().iter().cloned()).collect();
        let holds_by: BTreeSet<_> = holds.ways().iter().cloned().collect();
        let hangs_on = if all.iter().any(|rule| rule.looks_beyond()) {
            HangsOn::More
        } else {
            who.hangs_on()
        };
        let over_it = whose.iter().flat_map(|rule| rule.permissions());
        let over_it: BTreeSet<_> = over_it.map(|one| one.name).collect();
        let elsewhere = whose.iter().flat_map(|rule| rule.via());
        let elsewhere: BTreeSet<_> = elsewhere.map(|one| one.name).collect();
        let is_timed = holds.is_another_by_time();
        let covered = fields.iter().map(|field| field.name()).collect();
        let named: BTreeSet<_> = whose.iter().flat_map(|rule| rule.named()).collect();
        let what = format!("what {name} reminds of");
        let mut needs = vec![(T::TABLE, Needs::OneOf(what, holds.finds()))];
        let searched = all.iter().flat_map(|rule| rule.searched());
        needs.extend(searched.map(|(table, column)| (*table, Needs::Column((*column).to_owned()))));
        Self {
            name,
            kind: T::NAME,
            table: T::TABLE,
            again,
            after: long,
            permissions: over_it.union(&elsewhere).copied().collect(),
            over_it: over_it.into_iter().collect(),
            elsewhere: elsewhere.into_iter().collect(),
            is_timed,
            covered,
            named: named.into_iter().collect(),
            hangs_on,
            ways: ways.into_iter().collect(),
            holds_by: holds_by.into_iter().collect(),
            whole_by: whole_by.into_iter().collect(),
            settings,
            needs,
            wrong,
            asks: Arc::new(move |db, what, prefix, params| match (what, &up) {
                (Condition::Holds, _) => Ok(db.says(&holds, prefix, params)),
                (Condition::Who, _) => db.falls_to(&who, prefix, params),
                (Condition::Later, Some(up)) => db.falls_to(up, prefix, params),
                (Condition::Seen, _) => Ok(db.says(&seen, prefix, params)),
                (Condition::Whole, _) => {
                    let whole = fields
                        .iter()
                        .map(|field| db.says(field.who(), prefix, params));
                    Ok(Ruled::all(whole))
                }
                (Condition::Later, None) => Ok(db.says(&nobody::<T>(), prefix, params)),
            }),
            says: Arc::new(move |db, ids| {
                let (with, link) = (with.clone(), link.clone());
                Box::pin(async move {
                    let ids: Vec<Id<T>> = ids.into_iter().map(Id::new).collect();
                    let all = db.find_all(ids).await?;
                    let each = all.iter().filter_map(|it| {
                        Some(ToSay {
                            id: it.id()?,
                            with: with(it),
                            link: link.as_ref().map(|link| link(it)),
                        })
                    });
                    Ok(each.collect())
                })
            }),
        }
    }
}
