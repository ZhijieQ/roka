//! Records said by what is known of them, one and many: opened, counted, kept as they are, locked, made and saved, in as many
//! trips for a hundred as for one.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{sync::Arc, time::Duration};

use roka::{
    core::{CallersOf, Fault},
    prelude::*,
};
use roka_testing::TestApp;

use crate::{none_begins_with_a_database, until};

const HALL: Place = Place::new("hall");
const KEEP: Permission =
    Permission::new("goods.keep", "Keep the goods of a hall").in_places(&[HALL]);
const BUY: Permission = Permission::new("goods.buy", "Buy goods").in_places(&[HALL]);
const KEEPER: Role = Role::new("keeper", "Keeper", &[KEEP]);
const BUYER: Role = Role::new("buyer", "Buyer", &[BUY]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Hall {
    id: Id<Hall>,
    within_id: Option<Id<Hall>>,
    name: String,
}
impl Resource for Hall {
    const NAME: &'static str = "hall";
    const TABLE: &'static str = "through.hall";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum State {
    Open,
    Sold,
    Gone,
}

#[derive(Clone, Debug, PartialEq, Serialize, Schema, Record)]
struct Goods {
    id: Id<Goods>,
    hall_id: Id<Hall>,
    code: String,
    state: State,
    amount: i32,
    price: Option<Money>,
    due_at: Option<Timestamp>,
    cost: Option<i32>,
    version: i64,
}
impl Resource for Goods {
    const NAME: &'static str = "goods";
    const TABLE: &'static str = "through.goods";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![HALL.in_column(Goods::hall_id)]
    }
    fn visible() -> Rule<Self> {
        may(KEEP)
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        vec![hidden(Goods::cost, may(BUY))]
    }
    fn version() -> Option<Column<Self, i64>> {
        Some(Goods::version)
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![selling(), buying(), parting()]
    }
}
fn selling() -> Operation<Goods> {
    Operation::new("sell", may(KEEP))
        .when(Goods::state.is(State::Open), "not_open")
        .unaddressed()
}
fn buying() -> Operation<Goods> {
    Operation::new("buy", may(BUY)).unaddressed()
}
fn parting() -> Operation<Goods> {
    let whole = not(having(Lot::maker.is("sold")));
    Operation::new("part", may(KEEP))
        .when(whole, "sold_already")
        .unaddressed()
}

#[derive(Clone, Debug, PartialEq, Serialize, Schema, Record)]
struct Lot {
    goods_id: Id<Goods>,
    nth: i32,
    maker: String,
}
impl Part for Lot {
    const TABLE: &'static str = "through.lot";
    const OF: &'static str = "goods_id";
    const ORDER_BY: &'static str = "nth";
    const KEY: &'static [&'static str] = &["nth"];
    type Of = Goods;
}

/// Known by an exact number, and by a time that no other may have.
#[derive(Clone, Debug, PartialEq, Serialize, Schema, Record)]
struct Bin {
    id: Id<Bin>,
    size: Decimal,
    from_at: Timestamp,
    to_at: Timestamp,
}
impl Resource for Bin {
    const NAME: &'static str = "bin";
    const TABLE: &'static str = "through.bin";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Record)]
struct Tick {
    name: String,
    n: i32,
}

fn system() -> App {
    App::new("which", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("goods")
                .resource::<Hall>()
                .resource::<Goods>()
                .resource::<Bin>()
                .part::<Lot>()
                .nested_place(HALL, "SELECT id, within_id FROM through.hall")
                .permissions(&[BUY])
                .role(KEEPER)
                .role(BUYER)
                .routes([list("/api/goods", KEEP, listing())]),
        )
}

fn listing() -> Listing<Goods> {
    Listing::new()
        .filter(Goods::hall_id)
        .filter(Goods::state)
        .filter(Goods::price)
        .filter(Goods::amount)
        .filter(Goods::cost)
        .group(Goods::cost)
        .filter_part(Lot::maker)
        .sort(Goods::amount)
        .search(Goods::code)
        .search_also(|said| said.strip_prefix("number ").map(str::to_owned))
}

/// Two halls, and who keeps the goods of the first alone.
struct Halls {
    app: TestApp,
    one: Id<Hall>,
    other: Id<Hall>,
    keeper: Caller,
}

impl Halls {
    async fn open() -> Self {
        let app = TestApp::start(system(), &[]).await;
        let (one, other) = (Id::new(uuid::Uuid::new_v4()), Id::new(uuid::Uuid::new_v4()));
        let ann = app.person("ann").await;
        let account = ann.account().await;
        app.sql::<i32>(
            "INSERT INTO through.hall VALUES ($1, NULL, 'one'), ($2, NULL, 'other') RETURNING 1",
            &[&one, &other],
        )
        .await;
        app.grant(&account, "keeper", Some(("hall", &one.to_string())))
            .await;
        let callers: Arc<CallersOf> = app.context().shared().unwrap();
        let keeper = callers
            .0
            .caller(app.context(), account.parse().unwrap())
            .await
            .unwrap();
        Self {
            app,
            one,
            other,
            keeper,
        }
    }

    async fn reader(&self) -> Reader {
        let action = Action::new("test.look");
        Reader::begin(self.app.context(), self.keeper.clone(), action)
            .await
            .unwrap()
    }
    async fn does<O, F, Fut>(&self, work: F) -> Result<O>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        let action = Action::new("test.do");
        self.app
            .context()
            .transaction(&self.keeper, &action, work)
            .await
    }
    /// So many in a hall, made as they would be: `a0`, `a1` …, with as much of each as its number.
    async fn goods(&self, hall: Id<Hall>, code: &str, many: i32) -> Vec<Goods> {
        self.does(|tx| {
            let code = code.to_owned();
            async move {
                let all: Vec<_> = (0..many)
                    .map(|n| goods(&tx, hall, &format!("{code}{n}"), n))
                    .collect();
                stocked(&tx, &all).await?;
                Ok(all)
            }
        })
        .await
        .unwrap()
    }
    async fn trips<O>(&self, work: impl Future<Output = O>) -> u64 {
        let before = self.app.trips();
        work.await;
        self.app.trips() - before
    }
}

/// Made in whichever hall, also where the keeper keeps none.
async fn stocked(tx: &Tx, all: &[Goods]) -> Result<()> {
    let why = "a test has goods in every hall";
    tx.unchecked(why).insert_all(all).await
}

fn goods(tx: &Tx, hall: Id<Hall>, code: &str, amount: i32) -> Goods {
    Goods {
        id: tx.new_id(),
        hall_id: hall,
        code: code.to_owned(),
        state: State::Open,
        amount,
        price: Some(Money::new(i64::from(amount) * 100, "EUR")),
        due_at: None,
        cost: Some(7),
        version: 1,
    }
}

fn ids(all: &[Goods]) -> Vec<Id<Goods>> {
    all.iter().map(|one| one.id).collect()
}
fn codes(all: &[Goods]) -> String {
    let all: Vec<_> = all.iter().map(|one| one.code.as_str()).collect();
    all.join(" ")
}
fn refused<O: std::fmt::Debug>(done: Result<O>) -> (u16, String) {
    let error = done.unwrap_err();
    error
        .refusal()
        .map_or((500, String::new()), |r| (r.status, r.code.to_string()))
}

#[tokio::test]
async fn what_is_said_of_records_finds_and_counts_those_he_sees() {
    let halls = Halls::open().await;
    let mine = halls.goods(halls.one, "a", 5).await;
    let theirs = halls.goods(halls.other, "b", 3).await;
    let db = halls.reader().await;

    assert_eq!(
        db.find::<Goods>(Goods::code.is("a3")).await.unwrap().amount,
        3
    );
    assert!(
        db.find_maybe::<Goods>(Goods::code.is("b1"))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        refused(db.find::<Goods>(theirs[0].id).await),
        (404, "not_found".to_owned())
    );
    // Two are not one, unless it is said which of them.
    let some = || Goods::amount.at_least(3);
    assert_eq!(refused(db.find::<Goods>(some()).await).0, 500);
    let last = db.find::<Goods>(some().sort_down(Goods::amount)).await;
    assert_eq!(last.unwrap().code, "a4");

    let all = [ids(&mine), ids(&theirs)].concat();
    assert_eq!(
        codes(&db.find_all::<Goods>(&all).await.unwrap()),
        "a0 a1 a2 a3 a4"
    );
    let two = some()
        .or(Goods::code.is("a0"))
        .sort_down(Goods::amount)
        .first(2);
    assert_eq!(codes(&db.find_all::<Goods>(two).await.unwrap()), "a4 a3");
    assert_eq!(db.count::<Goods>(anyone()).await.unwrap(), 5);
    assert_eq!(db.count::<Goods>(anyone().first(2)).await.unwrap(), 2);
    assert!(!db.exists::<Goods>(Goods::code.is("b1")).await.unwrap());

    let whole = db.unchecked("a test looks at all there are");
    assert_eq!(whole.count::<Goods>(anyone()).await.unwrap(), 8);
    assert!(whole.exists::<Goods>(Goods::code.is("b1")).await.unwrap());
    // Seen whole only there; and what one does not see whole is nothing to look by.
    assert_eq!(db.find(mine[0].id).await.unwrap().cost, None);
    assert_eq!(whole.find(mine[0].id).await.unwrap().cost, Some(7));
    assert_eq!(refused(db.count::<Goods>(Goods::cost.is(7)).await).0, 500);
    assert_eq!(whole.count::<Goods>(Goods::cost.is(7)).await.unwrap(), 8);
}

#[tokio::test]
async fn fields_are_compared_as_everybody_does_and_an_empty_one_is_nothing() {
    let halls = Halls::open().await;
    halls
        .does(|tx| {
            let hall = halls.one;
            async move {
                let day = tx.day(date(2026, 3, 1));
                let mut all: Vec<_> = (0..5)
                    .map(|n| goods(&tx, hall, &format!("a{n}"), n))
                    .collect();
                all[1].price = Some(Money::new(100, "USD"));
                all[2].price = None;
                all[1].due_at = Some(day.start);
                all[2].due_at = Some(day.end);
                all[3].state = State::Sold;
                all[4].state = State::Gone;
                stocked(&tx, &all).await
            }
        })
        .await
        .unwrap();
    let db = halls.reader().await;
    let day = db.day(date(2026, 3, 1));
    for (rule, found) in [
        (Goods::amount.more_than(3), "a4"),
        (Goods::amount.at_most(1), "a0 a1"),
        (Goods::price.at_least(Money::new(100, "EUR")), "a3 a4"),
        (Goods::price.less_than(Money::new(300, "EUR")), "a0"),
        (Goods::price.is(Money::new(100, "USD")), "a1"),
        (Goods::due_at.is_within(day), "a1"),
        (not(Goods::price.is(Money::new(100, "USD"))), "a0 a2 a3 a4"),
        (Goods::due_at.has_passed(), "a1 a2"),
        (Goods::due_at.is_to_come(), ""),
        (not(Goods::due_at.is_there()), "a0 a3 a4"),
        (Goods::state.is_one_of([State::Sold, State::Gone]), "a3 a4"),
        (
            not(Goods::state.is_one_of([State::Sold, State::Gone])),
            "a0 a1 a2",
        ),
        (Goods::code.is_one_of(["a0", "a4", "b"]), "a0 a4"),
        (Goods::code.is_one_of(Vec::<String>::new()), ""),
        (
            Goods::price.is_one_of([Money::new(0, "EUR"), Money::new(100, "USD")]),
            "a0 a1",
        ),
        (not(anyone()), ""),
        (not(nobody()).and(Goods::amount.is(2)), "a2"),
    ] {
        assert_eq!(codes(&db.find_all::<Goods>(rule).await.unwrap()), found);
    }
}

#[tokio::test]
async fn many_are_changed_in_as_many_trips_as_one() {
    let halls = Halls::open().await;
    let all = halls.goods(halls.one, "a", 100).await;
    halls.goods(halls.one, "m", 100).await;
    let mut trips = Vec::new();
    for some in [&all[..2], &all[..]] {
        let work = halls.does(|tx| {
            let (ids, hall) = (ids(some), halls.one);
            async move {
                let mut all: Vec<Goods> = tx.lock_all(&ids, may(KEEP)).await?;
                all.iter_mut().for_each(|one| one.amount += 1000);
                tx.save_all(&mut all).await?;
                let lots: Vec<_> = ids
                    .iter()
                    .map(|id| Lot {
                        goods_id: *id,
                        nth: ids.len() as i32,
                        maker: "m".to_owned(),
                    })
                    .collect();
                tx.insert_parts(&lots).await?;
                assert_eq!(tx.parts_of_all::<Lot>(&ids).await?.len(), ids.len());
                let more: Vec<_> = (0..ids.len())
                    .map(|n| goods(&tx, hall, &format!("m{n}"), 1))
                    .collect();
                let key = (Goods::hall_id, Goods::code);
                let more = tx.insert_or_lock_all(&more, key, may(KEEP)).await?;
                tx.delete_all(&more).await?;
                tx.insert_all(&more).await
            }
        });
        trips.push(halls.trips(async { work.await.unwrap() }).await);
    }
    assert_eq!(trips[0], trips[1], "{trips:?}");
    // Each is in the audit by itself.
    let lines = "SELECT count(DISTINCT record_id) FROM roka.audit WHERE kind = 'goods' AND op = 'update' AND changes ? 'amount'";
    assert_eq!(halls.app.sql::<i64>(lines, &[]).await, [100]);
}

#[tokio::test]
async fn all_that_were_named_are_locked_or_none() {
    let halls = Halls::open().await;
    let mine = halls.goods(halls.one, "a", 3).await;
    let theirs = halls.goods(halls.other, "b", 1).await;
    let lock = |which: Vec<Id<Goods>>, operation: fn() -> Operation<Goods>| {
        halls.does(move |tx| {
            let which = which.clone();
            async move {
                let mut all: Vec<Goods> = tx.lock_all(which, operation()).await?;
                all.iter_mut().for_each(|one| one.state = State::Sold);
                tx.save_all(&mut all).await?;
                Ok(all.len())
            }
        })
    };
    // One he does not see.
    let all = [ids(&mine), ids(&theirs)].concat();
    assert_eq!(
        refused(lock(all, selling).await),
        (404, "not_found".to_owned())
    );
    // One he sees and may not.
    assert_eq!(refused(lock(ids(&mine), buying).await).0, 403);
    assert_eq!(lock(ids(&mine[..1]), selling).await.unwrap(), 1);
    // One that is not open any more.
    assert_eq!(
        refused(lock(ids(&mine), selling).await),
        (422, "not_open".to_owned())
    );
    let sold = "SELECT count(*) FROM through.goods WHERE state = 'sold'";
    assert_eq!(halls.app.sql::<i64>(sold, &[]).await, [1]);
    // Named twice it is one.
    let twice = vec![mine[1].id, mine[1].id];
    assert_eq!(lock(twice, selling).await.unwrap(), 1);

    // By a rule: the first in an order, though locked in that of their ids.
    let most = halls
        .does(|tx| async move {
            let which = Goods::state.is_one_of([State::Open, State::Sold]);
            let which = which.sort_down(Goods::amount).first(2);
            let mut found: Vec<Goods> = tx.lock_all(which, may(KEEP)).await?;
            let one: Goods = tx.lock(Goods::code.is("a0"), may(KEEP)).await?;
            assert_eq!(one.code, "a0");
            tx.unchanged(&one)?;
            found.iter_mut().for_each(|one| one.amount = 0);
            tx.save_all(&mut found).await?;
            Ok(found)
        })
        .await
        .unwrap();
    assert_eq!(codes(&most), "a2 a1");
}

/// Whoever works on the same few at the same time waits, and nobody is thrown out.
#[tokio::test]
async fn two_who_change_the_same_ones_wait_for_each_other() {
    let halls = Halls::open().await;
    let all = halls.goods(halls.one, "a", 20).await;
    let add = |turned: bool| {
        halls.does({
            let mut ids = ids(&all);
            if turned {
                ids.reverse();
            }
            move |tx| {
                let ids = ids.clone();
                async move {
                    let mut all: Vec<Goods> = tx.lock_all(ids, may(KEEP)).await?;
                    all.iter_mut().for_each(|one| one.amount += 1);
                    tx.save_all(&mut all).await
                }
            }
        })
    };
    let done = futures_util::future::join_all((0..8).map(|n| add(n % 2 == 0))).await;
    done.into_iter().for_each(|one| one.unwrap());
    let sum = "SELECT sum(amount) FROM through.goods";
    assert_eq!(halls.app.sql::<i64>(sum, &[]).await, [190 + 8 * 20]);
}

#[tokio::test]
async fn one_that_is_not_there_is_made_and_one_that_is_is_locked() {
    let halls = Halls::open().await;
    halls.goods(halls.other, "b", 1).await;
    let count = |hall: Id<Hall>, codes: Vec<&'static str>| {
        halls.does(move |tx| {
            let codes = codes.clone();
            async move {
                // Who may lock one that is there may not make one for that.
                if hall != halls.other {
                    tx.require(KEEP, HALL.at(hall))?;
                }
                let new: Vec<_> = codes.iter().map(|code| goods(&tx, hall, code, 0)).collect();
                let key = (Goods::hall_id, Goods::code);
                let mut all = tx.insert_or_lock_all(&new, key, may(KEEP)).await?;
                assert!(all.iter().map(|one| one.code.as_str()).eq(codes));
                all.iter_mut().for_each(|one| one.amount += 1);
                tx.save_all(&mut all).await
            }
        })
    };
    let many = (0..8).map(|n| {
        let codes = if n % 2 == 0 {
            vec!["x", "y"]
        } else {
            vec!["y", "x"]
        };
        count(halls.one, codes)
    });
    for one in futures_util::future::join_all(many).await {
        one.unwrap();
    }
    let sums = "SELECT string_agg(code || amount || version, ' ' ORDER BY code) FROM through.goods WHERE code <> 'b0'";
    assert_eq!(halls.app.sql::<String>(sums, &[]).await, ["x88 y88"]);
    let made = "SELECT count(*) FROM roka.audit WHERE kind = 'goods' AND op = 'insert' AND record_id IN (SELECT id FROM through.goods WHERE code <> 'b0')";
    assert_eq!(halls.app.sql::<i64>(made, &[]).await, [2]);
    // There already where he does not see it; and two that are one are a mistake.
    assert_eq!(refused(count(halls.other, vec!["b0"]).await).0, 404);
    assert_eq!(refused(count(halls.one, vec!["z", "z"]).await).0, 500);
    halls
        .does(|tx| {
            let hall = halls.other;
            async move {
                let new = goods(&tx, hall, "b0", 5);
                let all = tx.unchecked("a test counts them all");
                let mut found = all
                    .insert_or_lock(&new, (Goods::hall_id, Goods::code))
                    .await?;
                assert_ne!(found.id, new.id);
                found.amount = 9;
                tx.save(&mut found).await
            }
        })
        .await
        .unwrap();
    let why = "SELECT detail->>'roka.unchecked' FROM roka.audit WHERE kind = 'goods' AND op = 'update' ORDER BY id DESC LIMIT 1";
    assert_eq!(
        halls.app.sql::<String>(why, &[]).await,
        ["a test counts them all"]
    );
}

#[tokio::test]
async fn one_that_is_held_stays_as_it_is_until_that_is_over() {
    let halls = Halls::open().await;
    let one = halls.goods(halls.one, "a", 1).await[0].id;
    let changes = || async {
        halls
            .does(|tx| async move {
                let mut it: Goods = tx.lock(one, may(KEEP)).await?;
                it.state = State::Sold;
                tx.save(&mut it).await
            })
            .await
    };
    let holds = halls.does(|tx| {
        let changes = &changes;
        async move {
            let held: Goods = tx.hold(one).await?;
            let waits = tokio::time::timeout(Duration::from_millis(200), changes()).await;
            assert!(waits.is_err(), "changed while it was held");
            assert_eq!(tx.find(one).await?.state, held.state);
            // Others may hold it too.
            assert_eq!(
                tx.unchecked("a test")
                    .hold_all::<Goods>(anyone())
                    .await?
                    .len(),
                1
            );
            Ok(())
        }
    });
    holds.await.unwrap();
    changes().await.unwrap();
}

#[tokio::test]
async fn parts_of_many_are_read_with_those_he_sees_and_records_found_by_them() {
    let halls = Halls::open().await;
    let mine = halls.goods(halls.one, "a", 3).await;
    let theirs = halls.goods(halls.other, "b", 1).await;
    let lots = [
        (mine[0].id, 1, "m"),
        (mine[0].id, 2, "n"),
        (mine[1].id, 1, "n"),
        (theirs[0].id, 1, "n"),
    ]
    .map(|(goods_id, nth, maker)| Lot {
        goods_id,
        nth,
        maker: maker.to_owned(),
    });
    halls
        .does(|tx| {
            let lots = lots.clone();
            async move {
                let all = tx
                    .unchecked("a test puts them in")
                    .lock_all::<Goods>(anyone())
                    .await?;
                assert_eq!(all.len(), 4);
                tx.unchanged_all(&all)?;
                tx.insert_parts(&lots).await
            }
        })
        .await
        .unwrap();
    let db = halls.reader().await;
    let all = [ids(&mine), ids(&theirs)].concat();
    let parts = db.parts_of_all::<Lot>(&all).await.unwrap();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[&mine[0].id], lots[..2]);
    assert_eq!(parts[&mine[2].id], []);
    let whole = db.unchecked("a test looks at all");
    assert_eq!(whole.parts_of_all::<Lot>(&all).await.unwrap().len(), 4);
    assert_eq!(refused(db.parts_of::<Lot>(theirs[0].id).await).0, 404);

    let of_n = || having(Lot::maker.is("n"));
    assert_eq!(codes(&db.find_all::<Goods>(of_n()).await.unwrap()), "a0 a1");
    assert_eq!(whole.count::<Goods>(of_n()).await.unwrap(), 3);
    assert_eq!(
        codes(&db.find_all::<Goods>(not(of_n())).await.unwrap()),
        "a2"
    );
}

/// Two moves that are each right alone would make a circle together: the second sees the first.
#[tokio::test]
async fn places_moved_at_once_never_come_to_lie_within_themselves() {
    let halls = Halls::open().await;
    let app = &halls.app;
    let moves = |at: Id<Hall>, to: Id<Hall>| {
        halls.does(move |tx| async move {
            let mut hall: Hall = tx.lock(at, anyone()).await?;
            let may = tx.may_lie_within(HALL.at(at), to).await?;
            if may {
                // The other has asked meanwhile, and waits.
                until::stand_waiting(app, 1).await;
                hall.within_id = Some(to);
                tx.save(&mut hall).await?;
                tx.places_moved();
            } else {
                tx.unchanged(&hall)?;
            }
            Ok(may)
        })
    };
    let (one, other) = (halls.one, halls.other);
    assert!(!moves(one, one).await.unwrap());
    let (first, second) = tokio::join!(moves(one, other), moves(other, one));
    assert!(first.unwrap() != second.unwrap());
}

#[tokio::test]
async fn rows_that_are_there_stay_and_the_others_are_put_in() {
    let halls = Halls::open().await;
    let put = |names: &'static [&'static str], n: i32| {
        halls.does(move |tx| async move {
            let row = |name: &&str| Tick {
                name: (*name).to_owned(),
                n,
            };
            let rows: Vec<_> = names.iter().map(row).collect();
            tx.insert_missing("through.tick", &rows).await
        })
    };
    assert_eq!(put(&["a", "b", "c"], 1).await.unwrap(), 3);
    assert_eq!(put(&["b", "c", "d"], 2).await.unwrap(), 1);
    let sum = "SELECT sum(n) FROM through.tick";
    assert_eq!(halls.app.sql::<i64>(sum, &[]).await, [5]);
    let over = halls
        .does(|tx| async move { tx.insert_rows::<Tick>("THROUGH.\"goods\"", &[]).await })
        .await;
    assert_eq!(refused(over).0, 500);
}

#[tokio::test]
async fn a_list_is_narrowed_to_what_is_empty_and_to_what_is_not() {
    let halls = Halls::open().await;
    halls
        .does(|tx| {
            let hall = halls.one;
            async move {
                let mut all: Vec<_> = (0..5)
                    .map(|n| goods(&tx, hall, &format!("a{n}"), n))
                    .collect();
                all[0].price = None;
                all[1].price = Some(Money::new(100, "USD"));
                all[3].state = State::Sold;
                all[4].state = State::Gone;
                let ids: Vec<_> = all.iter().map(|one| one.id).collect();
                stocked(&tx, &all).await?;
                // a0 has none; a3 has two of the same, and is there once.
                let made = [
                    (1, "oak"),
                    (2, "elm"),
                    (3, "oak"),
                    (3, "oak"),
                    (4, "oak"),
                    (4, "elm"),
                ];
                let lots = (0..).zip(made).map(|(nth, (n, maker))| Lot {
                    goods_id: ids[n],
                    nth,
                    maker: maker.to_owned(),
                });
                tx.insert_parts(&lots.collect::<Vec<_>>()).await
            }
        })
        .await
        .unwrap();
    let ann = halls
        .app
        .anyone()
        .signed_in("ann", roka_testing::PASSWORD)
        .await;
    for (asked, found) in [
        ("state=!sold", "a0 a1 a2 a4"),
        ("state=!sold,!gone", "a0 a1 a2"),
        ("price=", "a0"),
        ("price=!", "a1 a2 a3 a4"),
        ("price=USD:100,", "a0 a1"),
        ("price=!USD:100", "a0 a2 a3 a4"),
        ("price=!USD:100,!", "a2 a3 a4"),
        ("amount=!1..3", "a0 a4"),
        ("amount=0,2..3", "a0 a2 a3"),
        ("search=a3", "a3"),
        ("search=number%20a3", "a3"),
        ("search=number", ""),
        ("maker=oak", "a1 a3 a4"),
        ("maker=oak,elm", "a1 a2 a3 a4"),
        ("maker=!oak", "a0 a2"),
        ("maker=!oak,!elm", "a0"),
        ("maker=oak&state=!sold", "a1 a4"),
    ] {
        let page = ann
            .get(&format!("/api/goods?sort=amount&{asked}"))
            .await
            .ok();
        let codes: Vec<_> = page["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| one["code"].as_str().unwrap())
            .collect();
        assert_eq!(codes.join(" "), found, "{asked}");
    }
    for asked in [
        "state=",
        "state=!",
        "state=!sold,gone",
        "amount=!!1",
        "amount=1,,2",
    ] {
        let answer = ann.get(&format!("/api/goods?{asked}")).await;
        answer.refused(400, "query_invalid");
    }
}

/// Asked for by their ids, of which one that he may not see is as one that is not there.
#[tokio::test]
async fn every_list_gives_those_of_some_ids() {
    let halls = Halls::open().await;
    let ids = halls
        .does(|tx| {
            let (one, other) = (halls.one, halls.other);
            async move {
                let mut all: Vec<_> = (0..3)
                    .map(|n| goods(&tx, one, &format!("a{n}"), n))
                    .collect();
                all.push(goods(&tx, other, "b0", 0));
                stocked(&tx, &all).await?;
                Ok(all.iter().map(|g| g.id.to_string()).collect::<Vec<_>>())
            }
        })
        .await
        .unwrap();
    let ann = halls.app.anyone();
    let ann = ann.signed_in("ann", roka_testing::PASSWORD).await;
    let asked = format!("/api/goods?sort=amount&id={},{},{}", ids[0], ids[2], ids[3]);
    let page = ann.get(&asked).await.ok();
    let codes = page["data"].as_array().unwrap().iter();
    let codes: Vec<_> = codes.map(|one| one["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["a0", "a2"]);
    let answer = ann.get("/api/goods?id=a0").await;
    answer.refused(400, "query_invalid");
}

fn listed<T: Resource + Schema>(listing: Listing<T>) -> App {
    App::new("which", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("goods")
                .resource::<Hall>()
                .resource::<Goods>()
                .place(HALL)
                .role(KEEPER)
                .routes([list("/api/goods", KEEP, listing)]),
        )
}

/// The index there is on the day it is due holds some of them only: whoever puts them all in that order reads the whole table.
#[tokio::test]
async fn a_list_in_an_order_or_searched_by_what_no_index_has_does_not_start() {
    none_begins_with_a_database([
        (
            listed(Listing::new().sort(Goods::due_at)),
            "no index begins with: through.goods.due_at (GET /api/goods)",
        ),
        (
            listed(Listing::new().search(Hall::name)),
            "through.hall USING gin (roka.letter_pairs(",
        ),
    ])
    .await;
}

/// Of few rows just counted the database would rather read another index with the same words in it: the one that is there is found.
#[tokio::test]
async fn a_list_searched_by_an_index_that_is_there_starts_however_few_rows_there_are() {
    let of = || listed(Listing::new().search(Goods::code));
    let app = TestApp::start(of(), &[]).await;
    let owner = app.owner_connection().await;
    for sql in [
        "INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'one')",
        "INSERT INTO through.goods (id, hall_id, code, state, amount, version) SELECT gen_random_uuid(), id, 'tea', 'open', 1, 1 FROM through.hall",
        "VACUUM (ANALYZE) through.goods",
    ] {
        owner.execute(sql, &[]).await.unwrap();
    }
    app.again(of(), &[]).await;
}

const fn date(year: i16, month: i8, day: i8) -> Date {
    Date::constant(year, month, day)
}

/// One name asks for one thing: which of the two were meant nobody could say.
#[test]
#[should_panic(expected = "the list of goods is narrowed by two fields called goods_id")]
fn a_list_is_not_narrowed_by_two_fields_of_one_name() {
    let lots = Listing::<Goods>::new().filter_part(Lot::goods_id);
    drop(lots.filter_part(Lot::goods_id));
}

/// What an operation asks of other rows than the record's own is asked once the record is locked: of two who come at once, the second
/// finds what the first left there, also where the first changed nothing of the record itself.
#[tokio::test]
async fn what_hangs_on_the_parts_is_asked_when_the_record_is_locked() {
    let halls = Arc::new(Halls::open().await);
    for (nth, by_id) in [true, false].into_iter().enumerate() {
        let code = format!("c{nth}");
        let id = halls.goods(halls.one, &code, 1).await[0].id;
        let locked = Arc::new(tokio::sync::Notify::new());
        let (first, seen, app) = (halls.clone(), locked.clone(), &halls.app);
        let first = async move {
            first
                .does(|tx| {
                    let seen = seen.clone();
                    async move {
                        tx.unchanged(&tx.lock::<Goods>(id, may(KEEP)).await?)?;
                        seen.notify_one();
                        until::stand_waiting(app, 1).await;
                        let sold = Lot {
                            goods_id: id,
                            nth: 1,
                            maker: "sold".to_owned(),
                        };
                        tx.insert_parts(&[sold]).await
                    }
                })
                .await
        };
        let second = async {
            locked.notified().await;
            halls
                .does(|tx| async move {
                    if by_id {
                        tx.lock::<Goods>(id, parting()).await.map(|_| 1)
                    } else {
                        let code = Goods::code.is(format!("c{nth}0"));
                        tx.lock_all(code, parting()).await.map(|all| all.len())
                    }
                })
                .await
        };
        let (first, second) = tokio::join!(first, second);
        first.unwrap();
        assert_eq!(
            refused(second),
            (422, "sold_already".to_owned()),
            "by its id: {by_id}"
        );
        // The same where it is made or, being there, locked.
        let hall = halls.one;
        let again = halls
            .does(|tx| async move {
                let one = goods(&tx, hall, &format!("c{nth}0"), 1);
                let key = (Goods::hall_id, Goods::code);
                tx.insert_or_lock(&one, key, parting()).await
            })
            .await;
        assert_eq!(refused(again), (422, "sold_already".to_owned()));
    }
}

/// Whoever fetches what changed while others change it misses nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changes_fetched_while_others_write_are_all_there() {
    let halls = Arc::new(Halls::open().await);
    let admin = halls.app.admin().await;
    let page = |after: String| {
        let admin = admin.clone();
        async move {
            let page = admin
                .get(&format!("/api/changes?kinds=hall&after={after}"))
                .await
                .ok();
            let ids: Vec<String> = page["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|one| one["id"].as_str().unwrap().to_owned())
                .collect();
            (ids, page["after"].as_str().unwrap().to_owned())
        }
    };
    let first = admin.get("/api/changes?kinds=hall").await.ok();
    let mut after = first["after"].as_str().unwrap().to_owned();
    let mut writers = tokio::task::JoinSet::new();
    for _ in 0..4 {
        let halls = halls.clone();
        writers.spawn(async move {
            let mut made = Vec::new();
            for _ in 0..300 {
                let one = halls.does(|tx| async move {
                    let hall = Hall {
                        id: tx.new_id(),
                        within_id: None,
                        name: "x".to_owned(),
                    };
                    tx.insert(&hall).await?;
                    Ok(hall.id.to_string())
                });
                made.push(one.await.unwrap());
            }
            made
        });
    }
    let mut told = std::collections::HashSet::new();
    let mut made = Vec::new();
    while let Some(some) = {
        while writers.try_join_next().is_some_and(|some| {
            made.extend(some.unwrap());
            true
        }) {}
        let (ids, next) = page(after.clone()).await;
        let over = writers.is_empty() && ids.is_empty() && next == after;
        after = next;
        (!over).then_some(ids)
    } {
        told.extend(some);
    }
    assert_eq!(made.len(), 1200);
    let missed = made.iter().filter(|id| !told.contains(*id)).count();
    assert_eq!(missed, 0, "of 1200");
}

/// One query of one's own over several kinds, each with what he may see of it: they are counted and put in order together.
#[tokio::test]
async fn a_query_of_ones_own_goes_over_several_kinds() {
    let halls = Halls::open().await;
    halls.goods(halls.one, "a", 2).await;
    let strange = halls.goods(halls.other, "b", 1).await;
    #[derive(Debug, PartialEq, Record)]
    struct Found {
        kind: String,
        name: String,
        nth: i64,
    }
    let db = halls.reader().await;
    let sql = "WITH found AS (
        SELECT 'goods' AS kind, code AS name FROM through.goods WHERE {visible:goods} AND code >= $1
        UNION ALL SELECT 'hall', h.name FROM through.hall h WHERE {visible:hall h} AND EXISTS (SELECT FROM through.goods g WHERE g.hall_id = h.id AND {visible:goods g})
      ) SELECT kind, name, count(*) OVER () AS nth FROM found ORDER BY name";
    let found: Vec<Found> = db.all_visible(sql, &[&"a"]).await.unwrap();
    let said: Vec<_> = found.iter().map(|f| (&*f.kind, &*f.name, f.nth)).collect();
    assert_eq!(
        said,
        [("goods", "a0", 3), ("goods", "a1", 3), ("hall", "one", 3)]
    );
    assert!(!said.iter().any(|(_, name, _)| *name == strange[0].code));
    // A kind it names without saying what may be seen of it, one that is none, and none at all.
    for (sql, why) in [
        (
            "SELECT 'x' AS kind, h.name, 1::bigint AS nth FROM through.hall h, through.goods g WHERE {visible:hall h}",
            "through.goods",
        ),
        (
            "SELECT 'x' AS kind, 'y' AS name, 1::bigint AS nth WHERE {visible:cellar}",
            "of no kind",
        ),
        (
            "SELECT 'x' AS kind, 'y' AS name, 1::bigint AS nth",
            "without",
        ),
        (
            "SELECT 'x' AS kind, h.name, 1::bigint AS nth FROM through.hall h WHERE {visible:hall h} AND {rule:his}",
            "of no rule",
        ),
    ] {
        let no = db.all_visible::<Found>(sql, &[]).await.unwrap_err();
        assert!(no.to_string().contains(why), "{no}");
    }
}

#[tokio::test]
async fn the_version_is_what_it_is_until_it_is_saved_and_changed() {
    let halls = Halls::open().await;
    let id = halls.goods(halls.one, "a", 1).await[0].id;
    let there = async || {
        let mut all: Vec<i64> = halls
            .app
            .sql("SELECT version FROM through.goods WHERE id = $1", &[&id])
            .await;
        let lines = "SELECT count(*) FROM roka.audit WHERE record_id = $1 AND op = 'update'";
        all.extend(halls.app.sql::<i64>(lines, &[&id]).await);
        all
    };
    // Saved as it was, nothing is another; changed and not saved it is a mistake.
    let does = async |changes: bool, saves: bool| {
        halls
            .does(|tx| async move {
                let mut it = tx.lock::<Goods>(id, may(KEEP)).await?;
                it.amount += i32::from(changes);
                it.version = 40; // it is not the code's to count
                if saves {
                    tx.save(&mut it).await?;
                    // Again, and nothing more is written.
                    tx.save(&mut it).await?;
                }
                Ok(it.version)
            })
            .await
    };
    let first = does(false, true).await.unwrap();
    assert_eq!((first, there().await), (1, vec![1, 0]));
    let then = does(true, true).await.unwrap();
    assert_eq!((then, there().await), (2, vec![2, 1]));
    assert_eq!(refused(does(true, false).await).0, 500);
    assert_eq!(there().await, [2, 1]);
}

#[tokio::test]
async fn what_goes_is_kept_whole_also_by_who_does_not_see_all_of_it() {
    let halls = Halls::open().await;
    let id = halls.goods(halls.one, "a", 1).await[0].id;
    halls
        .does(|tx| async move {
            let it = tx.lock::<Goods>(id, may(KEEP)).await?;
            assert_eq!(it.cost, None);
            tx.delete(&it).await
        })
        .await
        .unwrap();
    let kept = "SELECT changes->'cost' FROM roka.audit WHERE record_id = $1 AND op = 'delete'";
    let kept: Vec<serde_json::Value> = halls.app.sql(kept, &[&id]).await;
    assert_eq!(kept, [serde_json::json!([7, null])]);
}

#[tokio::test]
async fn one_is_found_by_its_key_however_that_is_written() {
    let halls = Halls::open().await;
    let day = halls.reader().await.day(date(2026, 3, 1));
    let make = async |sizes: &[&str]| {
        halls
            .does(|tx| async move {
                let all: Vec<Bin> = sizes
                    .iter()
                    .map(|size| Bin {
                        id: tx.new_id(),
                        size: size.parse().unwrap(),
                        from_at: day.start,
                        to_at: day.start,
                    })
                    .collect();
                let all = tx.insert_or_lock_all(&all, Bin::size, anyone()).await?;
                tx.unchanged_all(&all)?;
                Ok(all)
            })
            .await
    };
    let first = make(&["1.50"]).await.unwrap();
    let again = make(&["2", "1.5", "0.7"]).await.unwrap();
    assert_eq!((again.len(), again[1].id), (3, first[0].id));
    let all = make(&["0.70", "2.00", "1.500", "9"]).await.unwrap();
    assert_eq!([all[0].id, all[1].id], [again[2].id, again[0].id]);
    // The same twice among those to be made.
    assert_eq!(refused(make(&["5", "5.0"]).await).0, 500);
}

/// `EXCLUDE USING gist`: two that may not be at the same time.
#[tokio::test]
async fn what_may_not_be_beside_another_is_there_already() {
    let halls = Halls::open().await;
    let day = halls.reader().await.day(date(2026, 3, 1));
    let book = async |size: &str, code: Option<&'static str>| {
        halls
            .does(|tx| async move {
                let it = Bin {
                    id: tx.new_id(),
                    size: size.parse().unwrap(),
                    from_at: day.start,
                    to_at: day.end,
                };
                let made = tx.insert(&it).await;
                match code {
                    Some(code) => made.if_exists(code),
                    None => made,
                }
            })
            .await
    };
    book("1", None).await.unwrap();
    let there = |code: &str| (409, code.to_owned());
    assert_eq!(refused(book("2", None).await), there("already_exists"));
    assert_eq!(refused(book("3", Some("booked")).await), there("booked"));
}

#[tokio::test]
async fn a_part_with_a_key_is_changed_and_what_points_at_it_stays() {
    let halls = Halls::open().await;
    let id = halls.goods(halls.one, "a", 1).await[0].id;
    let lot = |nth, maker: &str| Lot {
        goods_id: id,
        nth,
        maker: maker.to_owned(),
    };
    let put = async |all: Vec<Lot>| {
        halls
            .does(|tx| {
                let all = all.clone();
                async move {
                    tx.unchanged(&tx.lock::<Goods>(id, may(KEEP)).await?)?;
                    tx.replace_parts(id, &all).await
                }
            })
            .await
            .unwrap();
    };
    put(vec![lot(1, "x"), lot(2, "y"), lot(3, "z")]).await;
    let sql = "INSERT INTO through.lot_sent (goods_id, nth) VALUES ($1, 1), ($1, 2) RETURNING nth";
    halls.app.sql::<i32>(sql, &[&id]).await;
    put(vec![lot(1, "w"), lot(2, "y"), lot(4, "z")]).await;
    let parts = halls.reader().await.parts_of::<Lot>(id).await.unwrap();
    assert_eq!(parts, [lot(1, "w"), lot(2, "y"), lot(4, "z")]);
    let sql = "SELECT changes->'parts.through.lot' FROM roka.audit WHERE record_id = $1 ORDER BY id DESC LIMIT 1";
    let told: Vec<serde_json::Value> = halls.app.sql(sql, &[&id]).await;
    let nths = |side: &str| {
        let all = told[0][side].as_array().unwrap().iter();
        let mut all: Vec<_> = all.map(|row| row["nth"].as_i64().unwrap()).collect();
        all.sort_unstable();
        all
    };
    assert_eq!((nths("removed"), nths("added")), (vec![1, 3], vec![1, 4]));
}

/// From a few on they go as arrays: each still has just what was written of it, and its own line.
#[tokio::test]
async fn many_saved_together_are_each_what_they_were_made() {
    let halls = Halls::open().await;
    let all = ids(&halls.goods(halls.one, "a", 30).await);
    let saved = halls
        .does(|tx| {
            let all = all.clone();
            async move {
                let mut all: Vec<Goods> = tx.lock_all(&all, may(KEEP)).await?;
                for (n, it) in all.iter_mut().enumerate() {
                    match n % 3 {
                        0 => it.price = (n % 2 == 0).then(|| Money::new(n as i64, "USD")),
                        1 => it.code = format!("it's {n}"),
                        _ => {}
                    }
                }
                tx.save_all(&mut all).await?;
                Ok(all)
            }
        })
        .await
        .unwrap();
    let there = halls.reader().await.find_all::<Goods>(&all).await.unwrap();
    let by_id = |mut all: Vec<Goods>| {
        all.sort_by_key(|it| it.id.uuid());
        all
    };
    assert_eq!(by_id(there), by_id(saved));
    let sql = "SELECT string_agg(DISTINCT array_to_string(ARRAY(SELECT jsonb_object_keys(changes) ORDER BY 1), ' '), ', ') || ' ' || count(*) FROM roka.audit WHERE op = 'update'";
    let told: Vec<String> = halls.app.sql(sql, &[]).await;
    assert_eq!(told, ["code version, price version 20"]);
}

/// The field is told where one alone makes it unique; two that are unique together are no field.
#[tokio::test]
async fn what_is_there_already_is_told_by_a_field_there_is() {
    let halls = Halls::open().await;
    let hall = halls.one;
    let made = halls
        .does(|tx| async move {
            let both = [goods(&tx, hall, "a", 1), goods(&tx, hall, "a", 2)];
            stocked(&tx, &both).await
        })
        .await
        .unwrap_err();
    let no = made.refusal().unwrap();
    assert_eq!((no.code.as_ref(), no.faults.len()), ("already_exists", 0));
    let day = halls.reader().await.day(date(2026, 3, 1));
    let made = halls
        .does(|tx| async move {
            let bin = |from_at| Bin {
                id: tx.new_id(),
                size: 1.into(),
                from_at,
                to_at: day.end,
            };
            tx.insert_all(&[bin(day.end), bin(day.end)]).await
        })
        .await
        .unwrap_err();
    let no = made.refusal().unwrap();
    assert_eq!(no.faults, [Fault::new("size", "already_exists")]);
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Contact {
    id: Id<Contact>,
    name: Option<String>,
    town: Option<String>,
}
impl Resource for Contact {
    const NAME: &'static str = "contact";
    const TABLE: &'static str = "through.contact";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

/// By every word, whichever field it stands in; one that is empty takes nothing from the others.
#[tokio::test]
async fn several_fields_are_searched_though_one_is_empty() {
    let contacts = Listing::new().search(Contact::name).search(Contact::town);
    let module = Module::new("contacts").resource::<Contact>();
    let module = module.routes([list("/api/contacts", SIGNED_IN, contacts)]);
    let app = App::new("contacts", "0.1.0").migrations(migrations!("through"));
    let app = TestApp::start(app.module(module), &[]).await;
    app.owner_connection()
        .await
        .batch_execute(
            "INSERT INTO through.contact VALUES (gen_random_uuid(), 'Anna', NULL), (gen_random_uuid(), NULL, 'Berlin'), (gen_random_uuid(), 'Beate', 'Bern')",
        )
        .await
        .unwrap();
    let ann = app.person("ann").await;
    for (asked, found) in [
        ("anna", 1),
        ("ber", 2),
        ("beate%20bern", 1),
        ("anna%20bern", 0),
    ] {
        let page = ann.get(&format!("/api/contacts?search={asked}")).await.ok();
        assert_eq!(page["total"], found, "{asked}: {page}");
    }
}

/// What stands in a field he does not see is in the group of those without one, as it is where he narrows the list by it.
#[tokio::test]
async fn a_group_tells_nothing_of_a_field_that_is_not_seen() {
    let app = TestApp::start(system(), &[]).await;
    app.owner_connection()
        .await
        .batch_execute(
            "INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'one'), (gen_random_uuid(), NULL, 'other');
             INSERT INTO through.goods (id, hall_id, code, state, amount, cost, version)
             SELECT gen_random_uuid(), hall.id, name || n, 'open', n, CASE WHEN name = 'one' OR n > 1 THEN 7 END, 1
             FROM through.hall, generate_series(1, 3) AS n",
        )
        .await
        .unwrap();
    let ann = app.person("ann").await;
    let account = ann.account().await;
    let one: Vec<Id<Hall>> = app
        .sql("SELECT id FROM through.hall WHERE name = 'one'", &[])
        .await;
    app.grant(&account, "keeper", None).await;
    app.grant(&account, "buyer", Some(("hall", &one[0].to_string())))
        .await;
    let answer = ann.get("/api/goods?group=cost&sort=amount").await.ok();
    let mut groups: Vec<_> = answer["groups"].as_array().unwrap().iter().collect();
    groups.sort_by_key(|group| group["value"].is_null());
    let told: Vec<_> = groups
        .iter()
        .map(|one| (&one["value"], &one["total"]))
        .collect();
    assert_eq!(told, [(&json!(7), &json!(3)), (&json!(null), &json!(3))]);
    for (group, narrowed) in groups.iter().zip(["7", ""]) {
        let list = ann
            .get(&format!("/api/goods?cost={narrowed}&sort=amount"))
            .await
            .ok();
        assert_eq!(list["data"], group["data"], "{narrowed}");
        assert!(narrowed == "7" || !group["data"].to_string().contains("\"cost\":7"));
    }
}
