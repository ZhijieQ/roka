use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use tokio_postgres::types::Json;
use uuid::Uuid;

use crate::{
    Account, Action, Caller, CallersOf, Context, Id, Origin, Params, Permission, Reader, Record,
    Result, Ruled,
    rights::{Lists, Rights},
};

pub(crate) struct Crowd {
    pub(crate) callers: Arc<CallersOf>,
    rights: Arc<Rights>,
    turns: usize,
    learns: bool,
    unfit: AtomicBool,
    blind: Mutex<BTreeSet<String>>,
    those: Vec<Id<Account>>,
}
impl std::fmt::Debug for Crowd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut said = f.debug_struct("Crowd");
        said.field("those", &self.those).finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Seat<'a> {
    pub(crate) crowd: &'a Crowd,
    pub(crate) by_name: bool,
    pub(crate) turn: usize,
}

#[derive(Debug, Default)]
pub(crate) struct Seats {
    pub(crate) everywhere: Vec<i32>,
    pub(crate) own: Vec<i32>,
    pub(crate) anywhere: Vec<i32>,
    pub(crate) places: BTreeMap<String, Arc<Where>>,
}

const NO_SEAT: i32 = -1;

#[derive(Debug, Default)]
pub(crate) struct Where(pub(crate) BTreeMap<i32, Arc<[Uuid]>>);

impl Crowd {
    fn new(callers: Arc<CallersOf>, rights: Arc<Rights>, those: Option<&[Id<Account>]>) -> Self {
        Self {
            callers,
            turns: rights.turns(those.unwrap_or_default()),
            learns: those.is_none(),
            rights,
            unfit: AtomicBool::new(false),
            blind: Mutex::default(),
            those: those.unwrap_or_default().to_vec(),
        }
    }
    pub(crate) fn turns(&self) -> usize {
        self.turns
    }
    pub(crate) fn is_unfit(&self) {
        self.unfit.store(true, Ordering::Release);
    }
    pub(crate) fn takes_unfit(&self) -> bool {
        self.unfit.swap(false, Ordering::AcqRel)
    }
    fn fits(&self) -> bool {
        self.learns || !self.takes_unfit()
    }
    pub(crate) fn looks_at(&self, tables: impl Iterator<Item = String>) {
        let mut blind = self.blind.lock().unwrap_or_else(PoisonError::into_inner);
        blind.extend(tables);
    }
    pub(crate) fn takes_blind(&self) -> BTreeSet<String> {
        std::mem::take(&mut *self.blind.lock().unwrap_or_else(PoisonError::into_inner))
    }
    pub(crate) fn knows<T>(&self, tables: &[&str], says: impl FnOnce() -> T) -> T {
        let before = self.takes_blind();
        let it = says();
        let mut blind = self.takes_blind();
        blind.retain(|table| !tables.contains(&table.as_str()));
        self.looks_at(before.into_iter().chain(blind));
        it
    }
    fn rows(&self, params: &mut Params) -> String {
        let (mut ids, mut first) = (Vec::new(), Vec::new());
        let mut others = vec![Vec::new(); self.turns - 1];
        for id in &self.those {
            let (seat, stands_for) = self.rights.seat_of(*id).unwrap_or((NO_SEAT, &[]));
            ids.push(*id);
            first.push(seat);
            for (nth, column) in others.iter_mut().enumerate() {
                column.push(stands_for.get(nth).map(|one| one.account));
            }
        }
        let mut said = format!("{}::uuid[], {}::int[]", params.add(ids), params.add(first));
        let mut columns = "id, seat".to_owned();
        for (nth, column) in others.into_iter().enumerate() {
            said.push_str(&format!(", {}::uuid[]", params.add(column)));
            columns.push_str(&format!(", whose_{}", nth + 1));
        }
        let more = params.takes_once().enumerate();
        let more: String = more
            .map(|(nth, one)| format!(", {one} AS once_{nth}"))
            .collect();
        format!("SELECT one.*{more} FROM unnest({said}) AS one ({columns}) OFFSET 0")
    }
}

impl Seat<'_> {
    pub(crate) fn whose(self) -> String {
        match self.turn {
            0 => "him.id".to_owned(),
            nth => format!("him.whose_{nth}"),
        }
    }
    pub(crate) fn both(self) -> String {
        match self.turn {
            0 => "ARRAY[him.id]".to_owned(),
            nth => format!("ARRAY[him.id, him.whose_{nth}]"),
        }
    }
    fn seat(self) -> String {
        match self.turn {
            0 => "him.seat".to_owned(),
            nth => format!("(him.seat + {nth})"),
        }
    }
    fn those(self) -> impl Iterator<Item = i32> {
        self.crowd.those.iter().filter_map(move |who| {
            let (first, others) = self.crowd.rights.seat_of(*who)?;
            let turn = (self.turn <= others.len()).then_some(self.turn)?;
            Some(first + i32::try_from(turn).ok()?)
        })
    }
    pub(crate) fn seats(self, permission: Permission) -> Arc<Seats> {
        self.crowd.rights.seats(permission.name, self.by_name)
    }
    pub(crate) fn is_one(self, seats: &[i32], params: &mut Params) -> Option<String> {
        if seats.is_empty() && !self.crowd.learns {
            return None;
        }
        let these = params.add(seats.to_vec());
        Some(format!("{} = ANY ({these}::int[])", self.seat()))
    }
    // His own places are compared: 0.09 µs a pair, and 1.6 µs among all who sit in a place (400 people, 328 records)
    pub(crate) fn is_there(
        self,
        places: Option<&Arc<Where>>,
        column: &str,
        params: &mut Params,
    ) -> Option<String> {
        if places.is_none() && !self.crowd.learns {
            return None;
        }
        Some(format!("{column} = ANY ({})", self.there(places, params)))
    }
    pub(crate) fn once(self, says: String, params: &mut Params) -> String {
        self.crowd.looks_at(crate::tx::tables(&says));
        format!("him.once_{}", params.once(says.clone(), |_| says))
    }
    pub(crate) fn there(self, places: Option<&Arc<Where>>, params: &mut Params) -> String {
        let which = places.map(Arc::as_ptr);
        let nth = params.once(format!("{which:?} {}", self.turn), |params| {
            let (which, lists) = Lists::of(self.those().filter_map(|seat| {
                let there = places?.0.get(&seat)?;
                Some((seat, there))
            }));
            let (which, lists) = (params.add(Json(which)), params.add(Json(lists)));
            let seat = match self.turn {
                0 => "one.seat".to_owned(),
                nth => format!("(one.seat + {nth})"),
            };
            format!("ARRAY(SELECT jsonb_array_elements_text({lists}::jsonb -> ({which}::jsonb ->> {seat}::text)::int))::uuid[]")
        });
        format!("him.once_{nth}")
    }
}

impl Reader {
    /// Begins to look for many at once: whatever a rule says of it is asked of `him` ([`Reader::all_of_many`]), and nothing it reads is for anybody
    /// to be shown, only for the program to know whom to ask. For none of them: only to learn what a rule looks at.
    #[doc(hidden)]
    pub async fn begin_for_many(
        cx: &Context,
        action: Action,
        those: Option<&[Id<Account>]>,
    ) -> Result<Self> {
        let nobody = Caller::anonymous(Origin::default());
        let db = Self::begin(cx, nobody, action).await?;
        let crowd = Crowd::new(db.shared()?, db.rights().await?, those);
        let _ = db.crowd().set(crowd);
        Ok(db)
    }
    /// As [`Reader::all_ruled`], with a row of each of those it is asked for where `{him}` stands: his account as `id`, and what the rules
    /// ask of him alone. The rules were given the same parameters. None: one of them looks at the caller by itself, and each is to be asked
    /// alone.
    #[doc(hidden)]
    pub async fn all_of_many<R: Record>(
        &self,
        sql: &str,
        rules: &[(&str, &Ruled)],
        mut params: Params,
    ) -> Result<Option<Vec<R>>> {
        let crowd = self.crowd().get();
        let crowd = crowd.ok_or_else(|| anyhow::anyhow!("it was not begun for many"))?;
        let (said, kinds) = self.filled(sql, rules, &mut params)?;
        if !crowd.fits() {
            return Ok(None);
        }
        let him = crowd.rows(&mut params);
        let said = said.replace("{him}", &format!("({him}) AS him"));
        let with: Vec<_> = params.refs().collect();
        self.all_filled(&said, &kinds, &with).await.map(Some)
    }
    /// Whether nothing that was said since this was asked last, or since [`Reader::all_of_many`], looks at the caller by itself.
    #[doc(hidden)]
    pub fn fits_many(&self) -> bool {
        self.crowd().get().is_none_or(Crowd::fits)
    }
    /// Whether something that was said since this was asked last looks at the caller by itself, so that it cannot be asked for many; and
    /// the tables that SQL of somebody's own looks at in it.
    #[doc(hidden)]
    pub fn asked_of_many(&self) -> (bool, BTreeSet<String>) {
        let crowd = self.crowd().get();
        crowd.map_or_else(Default::default, |crowd| {
            (!crowd.takes_unfit(), crowd.takes_blind())
        })
    }
}
