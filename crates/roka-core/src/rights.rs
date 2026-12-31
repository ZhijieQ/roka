use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

use jiff::Timestamp;
use serde::{Serialize, Serializer};
use tokio_postgres::types::{IsNull, Json, ToSql, Type, private::BytesMut};
use uuid::Uuid;

use crate::{
    Account, CallersOf, Grant, Held, Id, Memory, PLACES_CHANGED, Reader, Result, Scope, StandsFor,
    Topic,
    crowd::{Seats, Where},
};

/// Every person who holds anything, with what he holds.
#[derive(Debug, Default)]
pub struct Rights {
    since: Option<Timestamp>,
    until: Option<Timestamp>,
    people: Vec<(Id<Account>, Held)>,
    places: Option<Uuid>,
    first: Vec<i32>,
    seats: Mutex<HashMap<(&'static str, bool), Arc<Seats>>>,
    sitting: Mutex<HashMap<&'static str, Arc<Sitting>>>,
    alike: Mutex<HashMap<Vec<(usize, Vec<Uuid>)>, Arc<Sitting>>>,
    spreads: Mutex<HashMap<Vec<Scope>, Arc<Spread>>>,
}

#[derive(Debug)]
struct Spread {
    everything: bool,
    own: bool,
    places: Vec<(String, Arc<[Uuid]>)>,
}

#[derive(Debug, Default)]
struct Sitting {
    everywhere: BTreeSet<Uuid>,
    own: BTreeSet<Uuid>,
    places: HashMap<String, BTreeMap<Uuid, Arc<[Uuid]>>>,
}

impl Rights {
    /// Of people whose accounts are active, as it was at a moment between these two, at which something of it last began or ended by the
    /// clock and next does.
    pub fn new(
        people: Vec<(Id<Account>, Held)>,
        (since, until): (Option<Timestamp>, Option<Timestamp>),
    ) -> Self {
        let mut next = 0;
        let first = people.iter().map(|(_, held)| {
            let first = next;
            next += 1 + i32::try_from(held.stands_for().len()).unwrap_or(i32::MAX);
            first
        });
        Self {
            since,
            until,
            first: first.collect(),
            people,
            ..Self::default()
        }
    }

    fn is_of(&self, places: Uuid, now: Timestamp) -> bool {
        self.places == Some(places)
            && self.since.is_none_or(|since| since <= now)
            && self.until.is_none_or(|until| now < until)
    }

    /// Who holds a grant like this as far as that, or stands in for one who does.
    pub fn who_holds(
        &self,
        gives: impl Fn(&Grant) -> bool,
        over: &Scope,
        around: &[Uuid],
    ) -> Vec<Id<Account>> {
        let goes = |grant: &Grant| match (&grant.scope, over) {
            (Scope::Everything, _) | (Scope::Own, Scope::Own) => true,
            (
                Scope::Place { kind, id, below },
                Scope::Place {
                    kind: there,
                    id: at,
                    ..
                },
            ) => kind == there && (id == at || *below && around.contains(id)),
            (_, _) => false,
        };
        let has = |held: &Held| held.grants.iter().any(|one| gives(one) && goes(one));
        let holds = |held: &Held| has(held) || held.stands_for().iter().any(|one| has(&one.held));
        let all = self.people.iter().filter(|(_, held)| holds(held));
        all.map(|(who, _)| *who).collect()
    }

    fn at(&self, who: Id<Account>) -> Option<usize> {
        self.people.binary_search_by_key(&who, |(id, _)| *id).ok()
    }
    pub(crate) fn turns(&self, those: &[Id<Account>]) -> usize {
        let each = those.iter().filter_map(|who| self.at(*who));
        let others = each.map(|at| self.people[at].1.stands_for().len());
        1 + others.max().unwrap_or(0)
    }
    pub(crate) fn seat_of(&self, who: Id<Account>) -> Option<(i32, &[StandsFor])> {
        let at = self.at(who)?;
        Some((self.first[at], self.people[at].1.stands_for()))
    }
    fn spread(&self, held: &Held, permission: &str, by_name: bool) -> Option<Arc<Spread>> {
        let scopes: Vec<_> = held.scopes(permission, by_name).cloned().collect();
        if scopes.is_empty() {
            return None;
        }
        let mut known = self.spreads.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(spread) = known.get(&scopes) {
            return Some(spread.clone());
        }
        let reach = held.goes(&scopes);
        let places = reach.places.into_iter();
        let spread = Arc::new(Spread {
            everything: reach.everything,
            own: reach.own,
            places: places.map(|(kind, ids)| (kind, ids.into())).collect(),
        });
        known.insert(scopes, spread.clone());
        Some(spread)
    }
    pub(crate) fn seats(&self, permission: &'static str, by_name: bool) -> Arc<Seats> {
        let mut known = self.seats.lock().unwrap_or_else(PoisonError::into_inner);
        let seats = known.entry((permission, by_name)).or_insert_with(|| {
            let mut all = Seats::default();
            let mut places: BTreeMap<&str, Where> = BTreeMap::new();
            let each = self.people.iter().flat_map(|(_, held)| {
                std::iter::once(held).chain(held.stands_for().iter().map(|one| &one.held))
            });
            let each = (0..).zip(each);
            let each = each
                .filter_map(|(seat, held)| Some((seat, self.spread(held, permission, by_name)?)));
            let each: Vec<(i32, _)> = each.collect();
            for (seat, spread) in &each {
                all.anywhere.push(*seat);
                if spread.everything {
                    all.everywhere.push(*seat);
                }
                if spread.own {
                    all.own.push(*seat);
                }
                for (kind, ids) in &spread.places {
                    let there = &mut places.entry(kind).or_default().0;
                    there.insert(*seat, ids.clone());
                }
            }
            let places = places.into_iter();
            all.places = places
                .map(|(kind, all)| (kind.to_owned(), Arc::new(all)))
                .collect();
            Arc::new(all)
        });
        seats.clone()
    }

    fn sitting(&self, permission: &'static str) -> Arc<Sitting> {
        let mut known = self.sitting.lock().unwrap_or_else(PoisonError::into_inner);
        let sitting = known.entry(permission).or_insert_with(|| {
            let (mut spreads, mut nths) = (Vec::new(), HashMap::new());
            for (who, held) in &self.people {
                if let Some(spread) = self.spread(held, permission, true) {
                    let nth = nths.entry(Arc::as_ptr(&spread)).or_insert_with(|| {
                        spreads.push((spread, Vec::new()));
                        spreads.len() - 1
                    });
                    spreads[*nth].1.push(who.uuid());
                }
            }
            let which = spreads.iter();
            let which = which.map(|(spread, who)| (Arc::as_ptr(spread).addr(), who.clone()));
            let mut alike = self.alike.lock().unwrap_or_else(PoisonError::into_inner);
            let sitting = alike
                .entry(which.collect())
                .or_insert_with(|| Arc::new(Sitting::of(&spreads)));
            sitting.clone()
        });
        sitting.clone()
    }
}

impl Sitting {
    fn of(spreads: &[(Arc<Spread>, Vec<Uuid>)]) -> Self {
        let mut all = Self::default();
        let mut there: HashMap<&String, BTreeMap<Uuid, Vec<usize>>> = HashMap::new();
        for (nth, (spread, who)) in spreads.iter().enumerate() {
            if spread.everything {
                all.everywhere.extend(who);
            }
            if spread.own {
                all.own.extend(who);
            }
            for (kind, ids) in &spread.places {
                let there = there.entry(kind).or_default();
                ids.iter()
                    .for_each(|id| there.entry(*id).or_default().push(nth));
            }
        }
        let mut lists: HashMap<Vec<usize>, Arc<[Uuid]>> = HashMap::new();
        let mut list = |by: Vec<usize>| {
            let list = lists.entry(by).or_insert_with_key(|by| {
                let who = by.iter().flat_map(|nth| &spreads[*nth].1);
                let who: BTreeSet<_> = who.copied().collect();
                who.into_iter().collect()
            });
            list.clone()
        };
        for (kind, places) in there {
            let places = places.into_iter().map(|(at, by)| (at, list(by)));
            all.places.insert(kind.clone(), places.collect());
        }
        all
    }
}

#[derive(Debug, Default)]
pub(crate) struct Lists(Vec<Arc<[Uuid]>>);

impl Lists {
    pub(crate) fn of<'a, K: Ord>(
        all: impl Iterator<Item = (K, &'a Arc<[Uuid]>)>,
    ) -> (BTreeMap<K, usize>, Self) {
        let (mut lists, mut known) = (Vec::new(), HashMap::new());
        let which = all.map(|(of, list)| {
            let nth = known.entry(Arc::as_ptr(list)).or_insert_with(|| {
                lists.push(list.clone());
                lists.len() - 1
            });
            (of, *nth)
        });
        (which.collect(), Self(lists))
    }
}
impl Serialize for Lists {
    fn serialize<S: Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        to.collect_seq(self.0.iter().map(|list| &**list))
    }
}

/// What a statement is told of who holds a permission. Who holds all counts for nobody, and who stands in for another not beside him.
#[derive(Clone, Copy, Debug)]
pub enum Sits {
    /// Those who hold it over everything, no more than so many: `["…"]`.
    Everywhere(Option<usize>),
    /// Those who hold it over anything at all, no more than so many: `["…"]`.
    Anywhere(Option<usize>),
    /// Those who hold it over what is their own: `uuid[]`.
    Own,
    /// The places of a kind where so many hold it at least: `uuid[]`.
    Places(&'static str, usize),
    /// Who holds it in the places of a kind where fewer do than so many, or in every one: `[["…"]]`, each list once,
    Few(&'static str, Option<usize>),
    /// and which of them is that of each place: `{"place": 0}`.
    WhichFew(&'static str, Option<usize>),
}

#[derive(Debug, Default)]
pub(crate) struct Known {
    asked: AtomicUsize,
    lately: AtomicBool,
    now: Mutex<Option<Arc<Rights>>>,
    turn: tokio::sync::Mutex<()>,
}

impl Known {
    fn now(&self) -> Option<Arc<Rights>> {
        let now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        now.clone()
    }
    pub(crate) fn told(
        self: &Arc<Self>,
        permission: &'static str,
        sits: Sits,
    ) -> impl ToSql + Sync + Send + use<> {
        self.asked.fetch_add(1, Ordering::AcqRel);
        self.lately.store(true, Ordering::Release);
        ToldAsSent {
            known: self.clone(),
            permission,
            sits,
        }
    }
    pub(crate) fn is_asked(&self) -> bool {
        self.asked.load(Ordering::Acquire) > 0
    }
    pub(crate) fn was_asked(&self) -> bool {
        self.lately.swap(false, Ordering::AcqRel)
    }
    pub(crate) fn is_over(&self) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

struct ToldAsSent {
    known: Arc<Known>,
    permission: &'static str,
    sits: Sits,
}
impl Drop for ToldAsSent {
    fn drop(&mut self) {
        self.known.asked.fetch_sub(1, Ordering::AcqRel);
    }
}

impl std::fmt::Debug for ToldAsSent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {:?}", self.permission, self.sits)
    }
}

fn first<'a>(all: impl IntoIterator<Item = &'a Uuid>, most: Option<usize>) -> Vec<&'a Uuid> {
    all.into_iter().take(most.unwrap_or(usize::MAX)).collect()
}

fn few(
    there: &BTreeMap<Uuid, Arc<[Uuid]>>,
    most: Option<usize>,
) -> (BTreeMap<&Uuid, usize>, Lists) {
    let is_few = |(_, who): &(&Uuid, &Arc<[Uuid]>)| most.is_none_or(|most| who.len() < most);
    Lists::of(there.iter().filter(is_few))
}

impl ToSql for ToldAsSent {
    fn to_sql(
        &self,
        ty: &Type,
        out: &mut BytesMut,
    ) -> std::result::Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        let rights = self.known.now().ok_or(
            "who holds what was not compared with the database before this statement was sent",
        )?;
        let all = rights.sitting(self.permission);
        let none = BTreeMap::new();
        let there = |kind: &str| all.places.get(kind).unwrap_or(&none);
        match self.sits {
            Sits::Everywhere(most) => Json(first(&all.everywhere, most)).to_sql(ty, out),
            Sits::Anywhere(most) => {
                let within = all.places.values().flat_map(BTreeMap::values);
                let within = within.flat_map(|who| who.iter());
                let own = all.own.iter();
                let any: BTreeSet<_> = all.everywhere.iter().chain(own).chain(within).collect();
                Json(first(any, most)).to_sql(ty, out)
            }
            Sits::Own => all.own.iter().collect::<Vec<_>>().to_sql(ty, out),
            Sits::Places(kind, least) => {
                let places = there(kind).iter().filter(|(_, who)| who.len() >= least);
                let places: Vec<_> = places.map(|(id, _)| id).collect();
                places.to_sql(ty, out)
            }
            Sits::Few(kind, most) => Json(few(there(kind), most).1).to_sql(ty, out),
            Sits::WhichFew(kind, most) => Json(few(there(kind), most).0).to_sql(ty, out),
        }
    }
    fn accepts(ty: &Type) -> bool {
        [Type::UUID_ARRAY, Type::JSONB].contains(ty)
    }
    tokio_postgres::types::to_sql_checked!();
}

impl Reader {
    /// Who holds what, as this sees it: out of memory where it is as it stands in the database, by the marks this goes by.
    #[doc(hidden)]
    pub async fn rights(&self) -> Result<Arc<Rights>> {
        let callers = self.shared::<CallersOf>()?;
        if self.has_altered_rights() {
            return Ok(Arc::new(callers.0.rights(self).await?));
        }
        let (mark, places) = (
            self.mark_of(Memory::Rights).await?,
            self.mark_of(Memory::Places).await?,
        );
        let kept = callers.1.get(mark);
        if let Some(kept) = kept.filter(|kept| kept.is_of(places, self.now())) {
            return Ok(kept);
        }
        let since = Instant::now();
        let read = Rights {
            places: Some(places),
            ..callers.0.rights(self).await?
        };
        let read = Arc::new(read);
        self.keep_in(&callers.1, mark, since, read.clone());
        Ok(read)
    }

    fn has_altered_rights(&self) -> bool {
        self.has_changed(|| Topic::new(PLACES_CHANGED)) || self.has_told(Memory::Rights)
    }

    pub(crate) async fn knows_rights(&self) -> Result<()> {
        let known = self.known_rights();
        if !known.is_asked() {
            return Ok(());
        }
        let _turn = known.turn.lock().await;
        if known.now().is_none() || self.has_altered_rights() {
            let rights = Box::pin(self.rights()).await?;
            *known.now.lock().unwrap_or_else(PoisonError::into_inner) = Some(rights);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_statement_is_not_sent_before_who_holds_what_was_compared_with_the_database() {
        let known = Arc::new(Known::default());
        assert!(!known.is_asked());
        let told = known.told("wishes.pass", Sits::Own);
        assert!(known.is_asked());
        let sent = || told.to_sql_checked(&Type::UUID_ARRAY, &mut BytesMut::new());
        assert!(sent().is_err());
        *known.now.lock().unwrap() = Some(Arc::default());
        assert!(sent().is_ok());
        known.is_over();
        assert!(sent().is_err());
        drop(told);
        assert!(!known.is_asked());
    }

    #[test]
    fn what_many_hold_alike_stands_once() {
        let role = |permissions: &[&str]| {
            let permissions = permissions.iter().map(|one| (*one).to_owned());
            Arc::new(crate::RoleNow {
                permissions: permissions.collect(),
                ..Default::default()
            })
        };
        let shop = |id: u128| Scope::Place {
            kind: "shop".to_owned(),
            id: Uuid::from_u128(id),
            below: false,
        };
        let person = |id: u128, role: &Arc<crate::RoleNow>, scopes: Vec<Scope>| {
            let grants = scopes.into_iter().map(|scope| Grant {
                id: Id::new(Uuid::nil()),
                role: role.clone(),
                scope,
                until: None,
                given_by: None,
            });
            let held = Held::new(grants.collect(), Arc::default());
            (Id::new(Uuid::from_u128(id)), held)
        };
        let (both, one) = (role(&["see", "sell"]), role(&["see"]));
        let people = vec![
            person(1, &both, vec![shop(7), shop(8)]),
            person(2, &both, vec![shop(7), shop(8)]),
            person(3, &one, vec![shop(8)]),
            person(4, &one, vec![Scope::Own]),
        ];
        let rights = Rights::new(people, (None, None));
        let seats = rights.seats("see", true);
        assert_eq!(
            (&*seats.anywhere, &*seats.own),
            (&[0, 1, 2, 3][..], &[3][..])
        );
        let list = |seats: &Seats, seat: i32| seats.places["shop"].0[&seat].clone();
        assert!(Arc::ptr_eq(
            &list(&seats, 0),
            &list(&rights.seats("sell", false), 1)
        ));
        let (which, lists) = Lists::of(seats.places["shop"].0.iter());
        assert_eq!(
            serde_json::json!(which),
            serde_json::json!({"0": 0, "1": 0, "2": 1})
        );
        let ids = |all: &[u128]| {
            all.iter()
                .map(|id| Uuid::from_u128(*id))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            serde_json::json!(lists),
            serde_json::json!([ids(&[7, 8]), ids(&[8])])
        );
        let sitting = rights.sitting("see");
        let (which, lists) = few(&sitting.places["shop"], None);
        assert_eq!(which.into_values().collect::<Vec<_>>(), [0, 1]);
        assert_eq!(
            serde_json::json!(lists),
            serde_json::json!([ids(&[1, 2]), ids(&[1, 2, 3])])
        );
        assert_eq!(few(&sitting.places["shop"], Some(3)).0.len(), 1);
    }
}
