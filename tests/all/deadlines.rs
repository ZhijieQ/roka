//! What happens to a record once a time is over: the time stands still, goes on and begins anew; what is due is done before anybody
//! else has the record, once, whatever ends in the middle of it.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use roka::prelude::*;
use roka_testing::{Client, TestApp, json};

const SITE: Place = Place::new("site");
const HANDLE: Permission = Permission::new("offers.handle", "Handle offers");

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Room {
    id: Id<Room>,
    released: i64,
}
impl Resource for Room {
    const NAME: &'static str = "room";
    const TABLE: &'static str = "through.room";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum State {
    Open,
    Taken,
    Lapsed,
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
#[schema(name = "RoomOffer")]
struct Offer {
    id: Id<Offer>,
    account_id: Id<Account>,
    room_id: Id<Room>,
    state: State,
    /// So often its owner was reminded of it.
    nudged: i64,
    /// What goes wrong when it is to lapse.
    goes_wrong: Option<String>,
}
impl Resource for Offer {
    const NAME: &'static str = "offer";
    const TABLE: &'static str = "through.offer";
    fn visible() -> Rule<Self> {
        anyone()
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![taking()]
    }
}
fn taking() -> Operation<Offer> {
    Operation::new("take", anyone()).when(Offer::state.is(State::Open), "offer_closed")
}

/// Whether what makes an offer lapse stops in the middle, for a test that ends it there.
#[derive(Default)]
struct Hangs(AtomicBool);

struct Lapse;
impl Deadline for Lapse {
    type Of = Offer;
    const NAME: &'static str = "offers.lapse";
    const OVER: &'static [&'static str] = &["room"];
    async fn reached(tx: Tx, mut offer: Offer) -> Result<()> {
        if offer.state != State::Open {
            return Ok(());
        }
        let mut room: Room = tx.lock(offer.room_id, anyone()).await?;
        room.released += 1;
        tx.save(&mut room).await?;
        if tx.shared::<Hangs>()?.0.load(Ordering::Acquire) {
            std::future::pending::<()>().await;
        }
        match offer.goes_wrong.as_deref() {
            Some("error") => {
                return Err(roka::core::Error::Failed(
                    std::io::Error::other("no paper").into(),
                ));
            }
            Some(code) => return Err(refuse(code)),
            None => {}
        }
        offer.state = State::Lapsed;
        tx.save(&mut offer).await
    }
}

/// Every hour again while it is open.
struct Nudge;
impl Deadline for Nudge {
    type Of = Offer;
    const NAME: &'static str = "offers.nudge";
    async fn reached(tx: Tx, mut offer: Offer) -> Result<()> {
        offer.nudged += 1;
        tx.save(&mut offer).await?;
        if offer.state == State::Open {
            let hour = Length::Time(SignedDuration::from_hours(1));
            tx.deadline::<Nudge>(offer.id).start(hour).await?;
        }
        Ok(())
    }
}

#[derive(Deserialize, Schema)]
struct New {
    room_id: Id<Room>,
    goes_wrong: Option<String>,
    lapses: Lasts,
}
#[derive(Clone, Copy, Deserialize, Schema)]
struct Lasts {
    minutes: Option<i64>,
    working_hours: Option<i64>,
    working_days: Option<u32>,
    until: Option<Timestamp>,
    site: Option<uuid::Uuid>,
    /// It is nudged after so many minutes too.
    nudge: Option<i64>,
}

async fn lasts(tx: &Tx, offer: &Offer, long: Lasts) -> Result<()> {
    let at = long.site.map(|id| SITE.at(id));
    let length = if let Some(n) = long.working_hours {
        Length::WorkingTime(SignedDuration::from_hours(n), at)
    } else if let Some(n) = long.working_days {
        Length::WorkingDays(n, at)
    } else if let Some(moment) = long.until {
        Length::Until(moment)
    } else {
        Length::Time(SignedDuration::from_mins(long.minutes.unwrap_or(60)))
    };
    let lapse = tx.deadline::<Lapse>(offer.id);
    lapse.also(About::of(offer.room_id)).start(length).await?;
    if let Some(minutes) = long.nudge {
        let length = Length::Time(SignedDuration::from_mins(minutes));
        tx.deadline::<Nudge>(offer.id).start(length).await?;
    }
    Ok(())
}

async fn room(tx: Tx) -> Result<Created<Room>> {
    let it = Room {
        id: tx.new_id(),
        released: 0,
    };
    tx.insert(&it).await?;
    Ok(Created(it))
}

/// Somebody has the room: how often it was released before that.
async fn enter(tx: Tx, Path(id): Path<Id<Room>>) -> Result<Json<i64>> {
    let it: Room = tx.lock(id, anyone()).await?;
    tx.unchanged(&it)?;
    Ok(Json(it.released))
}

async fn offer(tx: Tx, Json(input): Json<New>) -> Result<Created<Offer>> {
    let it = Offer {
        id: tx.new_id(),
        account_id: tx.account()?,
        room_id: input.room_id,
        state: State::Open,
        nudged: 0,
        goes_wrong: input.goes_wrong,
    };
    tx.insert(&it).await?;
    lasts(&tx, &it, input.lapses).await?;
    Ok(Created(it))
}

async fn again(tx: Tx, Path(id): Path<Id<Offer>>, Json(long): Json<Lasts>) -> Result<()> {
    let it: Offer = tx.lock(id, anyone()).await?;
    tx.unchanged(&it)?;
    lasts(&tx, &it, long).await
}

#[derive(Deserialize, Schema)]
struct Does {
    does: String,
}

async fn time(tx: Tx, Path(id): Path<Id<Offer>>, Json(input): Json<Does>) -> Result<()> {
    if input.does != "unlocked" {
        let it: Offer = tx.lock(id, may(HANDLE)).await?;
        tx.unchanged(&it)?;
    }
    let lapse = tx.deadline::<Lapse>(id);
    match input.does.as_str() {
        "resume" => lapse.resume().await.map(drop),
        "reckon" => lapse.reckon().await.map(drop),
        "stop" => lapse.stop().await,
        _ => lapse.pause().await,
    }
}

async fn take(tx: Tx, Path(id): Path<Id<Offer>>) -> Result<()> {
    let mut it: Offer = tx.lock(id, taking()).await?;
    it.state = State::Taken;
    tx.save(&mut it).await?;
    tx.deadline::<Lapse>(id).stop().await
}

async fn withdraw(tx: Tx, Path(id): Path<Id<Offer>>) -> Result<()> {
    let it: Offer = tx.lock(id, anyone()).await?;
    tx.delete(&it).await
}

/// What goes wrong with it is put right.
async fn mend(tx: Tx, Path(id): Path<Id<Offer>>) -> Result<()> {
    let mut it: Offer = tx.lock(id, anyone()).await?;
    it.goes_wrong = None;
    tx.save(&mut it).await
}

#[derive(Serialize, Schema)]
struct Seen {
    state: State,
    nudged: i64,
    until: Option<Timestamp>,
    minutes_left: Option<i64>,
    days_left: Option<String>,
}

async fn seen(db: Reader, Path(id): Path<Id<Offer>>) -> Result<Json<Seen>> {
    let it: Offer = db.find(id).await?;
    let stands = db.deadlines::<Lapse>(&[id]).await?.remove(&id);
    let (until, minutes_left, days_left) = match stands {
        Some(Remains::Until(at)) => (Some(at), None, None),
        Some(Remains::Still(left)) => (None, Some(left.as_mins()), None),
        Some(Remains::StillDays(days, at)) => (None, None, Some(format!("{days} until {at}"))),
        None => (None, None, None),
    };
    Ok(Json(Seen {
        state: it.state,
        nudged: it.nudged,
        until,
        minutes_left,
        days_left,
    }))
}

fn app() -> App {
    let offers = Module::new("offers")
        .place(SITE)
        .permissions(&[HANDLE])
        .role(Role::new("clerk", "Clerk", &[HANDLE]))
        .resource::<Room>()
        .deadline::<Lapse>()
        .deadline::<Nudge>()
        .routes([
            post("/api/rooms", SIGNED_IN, room),
            post("/api/rooms/{id}/enter", SIGNED_IN, enter),
            post("/api/offers", SIGNED_IN, offer),
            get("/api/offers/{id}", SIGNED_IN, seen),
            delete("/api/offers/{id}", SIGNED_IN, withdraw),
            post("/api/offers/{id}/again", SIGNED_IN, again),
            post("/api/offers/{id}/time", HANDLE, time),
            post("/api/offers/{id}/take", SIGNED_IN, take).refuses(&["offer_closed"]),
            post("/api/offers/{id}/mend", SIGNED_IN, mend),
        ]);
    App::new("offers", "0.1.0")
        .migrations(migrations!("through"))
        .share(Hangs::default())
        .module(offers)
}

fn minutes(n: i64) -> SignedDuration {
    SignedDuration::from_mins(n)
}

/// A room, and an offer of it that lapses as `long` says: their addresses.
async fn made(who: &Client, long: Value) -> (String, String) {
    made_wrong(who, long, Value::Null).await
}

/// The same, where that goes wrong.
async fn made_wrong(who: &Client, long: Value, goes_wrong: Value) -> (String, String) {
    let room = who.post("/api/rooms", Value::Null).await.ok()["id"].clone();
    let new = json!({"room_id": room, "lapses": long, "goes_wrong": goes_wrong});
    let offer = who.post("/api/offers", new).await.ok()["id"].clone();
    let id = |it: Value| it.as_str().unwrap().to_owned();
    (
        format!("/api/rooms/{}/enter", id(room)),
        format!("/api/offers/{}", id(offer)),
    )
}

/// What a transaction finds, by each way there is to find it; whether it holds them too.
async fn found(app: &TestApp, id: Id<Offer>, holds: bool) -> Result<[i64; 6]> {
    let (nobody, looks) = (Caller::system("a test"), Action::new("offers.look"));
    let is = |state| Offer::state.is(state);
    app.context()
        .transaction(&nobody, &looks, |tx| async move {
            #[derive(Record)]
            struct Many {
                many: i64,
            }
            let sql = "SELECT count(*) AS many FROM through.offer WHERE state = 'open' AND {visible:offer}";
            let summed: Vec<Many> = tx.all_visible(sql, &[]).await?;
            let named: Offer = tx.find(id).await?;
            let open = is(State::Open);
            let held: Vec<Offer> = if holds {
                tx.hold_all(open).await?
            } else {
                tx.find_all(open.sort(Offer::id).first(9)).await?
            };
            Ok([
                summed[0].many,
                tx.count(is(State::Open)).await?,
                tx.find_all(is(State::Open)).await?.len() as i64,
                tx.exists(is(State::Open)).await?.into(),
                held.len() as i64,
                (named.state == State::Open).into(),
            ])
        })
        .await
}
fn id_in(address: &str) -> Id<Offer> {
    Id::new(address.rsplit('/').next().unwrap().parse().unwrap())
}

/// Nobody works and nobody came for it: what is looked for by a rule, and what is opened by its id, is as it is with that done.
#[tokio::test]
async fn what_is_looked_for_in_a_transaction_has_done_what_was_due_of_it() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.admin().await;
    let (_, lapses) = made(ann, json!({"minutes": 60})).await;
    made(ann, json!({"minutes": 600})).await;
    let id = id_in(&lapses);
    let before = app.trips();
    assert_eq!(found(&app, id, true).await.unwrap(), [2, 2, 2, 1, 2, 1]);
    let trips = app.trips() - before;
    app.later(minutes(60));
    // Who only looks changes nothing: it stands there until somebody does.
    assert_eq!(ann.get(&lapses).await.ok()["state"], "open");
    assert_eq!(found(&app, id, true).await.unwrap(), [1, 1, 1, 1, 1, 0]);
    assert_eq!(ann.get(&lapses).await.ok()["state"], "lapsed");
    // It costs no trip where nothing is due: as many as where no deadline ever was of them.
    let before = app.trips();
    found(&app, id, true).await.unwrap();
    assert_eq!(app.trips() - before, trips);
    let sql = "SELECT count(*) FROM roka_tasks.deadline";
    app.sql::<i64>(
        "WITH gone AS (DELETE FROM roka_tasks.deadline RETURNING 1) SELECT count(*) FROM gone",
        &[],
    )
    .await;
    assert_eq!(app.sql::<i64>(sql, &[]).await, [0]);
    let before = app.trips();
    found(&app, id, true).await.unwrap();
    assert_eq!(app.trips() - before, trips);
}

/// What one of them comes to keeps nobody from looking: it is found as it is, and the others with theirs done.
#[tokio::test]
async fn one_that_goes_wrong_is_looked_for_as_it_is() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.admin().await;
    let (_, wrong) = made_wrong(ann, json!({"minutes": 60}), json!("error")).await;
    made(ann, json!({"minutes": 60})).await;
    app.later(minutes(60));
    let id = id_in(&wrong);
    assert_eq!(found(&app, id, false).await.unwrap(), [1, 1, 1, 1, 1, 1]);
    // To have it for himself he waits until it is done, as whoever names it does.
    assert!(found(&app, id, true).await.is_err());
}

#[tokio::test]
async fn it_stands_still_goes_on_and_begins_anew() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.admin().await;
    let (_, offer) = made(ann, json!({"minutes": 60})).await;
    let time = async |does: &str| {
        ann.post(&format!("{offer}/time"), json!({"does": does}))
            .await
            .ok()
    };
    let state = async || ann.get(&offer).await.ok();
    app.later(minutes(20));
    time("pause").await;
    // Standing still already, it stays as it is; and it does not get shorter.
    app.later(minutes(200));
    time("pause").await;
    app.work().await;
    let still = state().await;
    assert_eq!(
        (&still["state"], &still["minutes_left"]),
        (&json!("open"), &json!(40))
    );
    time("resume").await;
    app.later(minutes(39));
    app.work().await;
    assert_eq!(state().await["state"], "open");
    // Anew, what it was before is void.
    let anew = format!("{offer}/again");
    ann.post(&anew, json!({"minutes": 30})).await.ok();
    app.later(minutes(29));
    app.work().await;
    assert_eq!(state().await["state"], "open");
    app.later(minutes(1));
    app.work().await;
    assert_eq!(state().await["state"], "lapsed");
    // It was done by the system, and stands so in the history.
    let id = offer.rsplit('/').next().unwrap();
    let who = "SELECT cause FROM roka.audit WHERE action = 'offers.lapse' AND record_id::text = $1 AND op = 'update'";
    assert_eq!(
        app.sql::<String>(who, &[&id]).await,
        ["offers.lapse after offers.post_offers_id_again"]
    );
    // Taken away it is over for nobody, and nothing is there to go on.
    let (_, offer) = made(ann, json!({"minutes": 5})).await;
    let time = format!("{offer}/time");
    ann.post(&time, json!({"does": "stop"})).await.ok();
    ann.post(&time, json!({"does": "resume"})).await.ok();
    app.later(minutes(10));
    app.work().await;
    let there = ann.get(&offer).await.ok();
    assert_eq!(
        (&there["state"], &there["until"]),
        (&json!("open"), &Value::Null)
    );
    // Only whoever has the record locked sets it.
    let unlocked = ann.post(&time, json!({"does": "unlocked"})).await;
    assert_eq!(unlocked.status, 500);
}

#[tokio::test]
async fn working_time_stands_still_and_goes_on_as_working_time() {
    // Monday 2027-01-04, nine o'clock.
    let app = TestApp::start(app(), &[]).await;
    let ann = app.admin().await;
    let (_, offer) = made(ann, json!({"working_hours": 12})).await;
    let until = async || ann.get(&offer).await.ok()["until"].clone();
    assert_eq!(until().await, "2027-01-05T12:00:00Z");
    let time = format!("{offer}/time");
    // Five in the afternoon: four of the twelve remain. It goes on on Tuesday at seven in the evening.
    app.later(SignedDuration::from_hours(8));
    ann.post(&time, json!({"does": "pause"})).await.ok();
    assert_eq!(ann.get(&offer).await.ok()["minutes_left"], 240);
    app.later(SignedDuration::from_hours(26));
    let ann = &app
        .anyone()
        .signed_in("admin@example.test", roka_testing::PASSWORD)
        .await;
    let until = async || ann.get(&offer).await.ok()["until"].clone();
    ann.post(&time, json!({"does": "resume"})).await.ok();
    assert_eq!(until().await, "2027-01-06T13:00:00Z");
    // Wednesday turns out to be off. What is under way stays as it was, until it is reckoned anew.
    ann.put("/api/work-days/2027-01-06", json!({"working": false}))
        .await
        .ok();
    assert_eq!(until().await, "2027-01-06T13:00:00Z");
    ann.post(&time, json!({"does": "reckon"})).await.ok();
    assert_eq!(until().await, "2027-01-07T13:00:00Z");
    // Two working days on, at the same time of the day; a moment that is said is that moment.
    let anew = format!("{offer}/again");
    ann.post(&anew, json!({"working_days": 2})).await.ok();
    assert_eq!(until().await, "2027-01-08T19:00:00Z");
    ann.post(&anew, json!({"until": "2027-02-01T00:00:00Z"}))
        .await
        .ok();
    assert_eq!(until().await, "2027-02-01T00:00:00Z");
}

/// One in working days is stopped in the evening, after work, and goes on some days later: what is left are days, and never nothing.
#[tokio::test]
async fn working_days_stand_still_as_days() {
    // Monday 2027-01-04, nine o'clock; it begins at eight in the evening.
    let app = TestApp::start(app(), &[]).await;
    app.admin().await;
    app.later(SignedDuration::from_hours(11));
    let signs_in = async || {
        app.anyone()
            .signed_in("admin@example.test", roka_testing::PASSWORD)
            .await
    };
    let ann = signs_in().await;
    let (_, offer) = made(&ann, json!({"working_days": 2})).await;
    let time = format!("{offer}/time");
    // When it stopped, when it went on, what was left and when it is over then.
    for (stops, left, goes_on, until) in [
        // At once: as if nothing had been.
        (0, "2 until 20:00:00", 0, "2027-01-06T20:00:00Z"),
        // Tuesday at ten in the evening to Friday at the same time: a day of work, so Monday.
        (26, "1 until 20:00:00", 72, "2027-01-11T20:00:00Z"),
        // On Monday, two hours before; on Tuesday before that time, it is over that day.
        (68, "0 until 20:00:00", 24, "2027-01-12T20:00:00Z"),
        // An hour before, till a Saturday: the next day of work.
        (1, "0 until 20:00:00", 24 * 4, "2027-01-18T20:00:00Z"),
        // An hour before, till the next day and an hour past that time: the day after.
        (48, "0 until 20:00:00", 26, "2027-01-20T20:00:00Z"),
    ] {
        app.later(SignedDuration::from_hours(stops));
        let ann = signs_in().await;
        ann.post(&time, json!({"does": "pause"})).await.ok();
        let still = ann.get(&offer).await.ok();
        assert_eq!(still["days_left"], left, "at {}", app.now());
        app.later(SignedDuration::from_hours(goes_on));
        let ann = signs_in().await;
        ann.post(&time, json!({"does": "resume"})).await.ok();
        app.work().await;
        let there = ann.get(&offer).await.ok();
        assert_eq!(
            (&there["state"], &there["until"]),
            (&json!("open"), &json!(until)),
            "at {}",
            app.now()
        );
    }
}

/// A later program has it no more, and it is over: nobody is kept from the record, and whoever runs it is told.
#[tokio::test]
async fn one_that_the_program_has_no_more_keeps_nobody_out() {
    let first = TestApp::start(app(), &[]).await;
    let ann = first.admin().await;
    let (_, offer) = made(ann, json!({"minutes": 60, "nudge": 30})).await;
    let offers = Module::new("offers")
        .place(SITE)
        .permissions(&[HANDLE])
        .role(Role::new("clerk", "Clerk", &[HANDLE]))
        .resource::<Room>()
        .deadline::<Lapse>()
        .routes([
            get("/api/offers/{id}", SIGNED_IN, seen),
            post("/api/offers/{id}/mend", SIGNED_IN, mend),
            post("/api/offers/{id}/take", SIGNED_IN, take).refuses(&["offer_closed"]),
        ]);
    let without = App::new("offers", "0.1.0")
        .migrations(migrations!("through"))
        .share(Hangs::default())
        .module(offers);
    let second = first.again(without, &[]).await;
    let said = second.program.check_tables().await.unwrap();
    assert!(
        said.iter().any(|one| one.contains("offers.nudge")),
        "{said:?}"
    );
    let ann = second.anyone();
    let ann = ann
        .signed_in("admin@example.test", roka_testing::PASSWORD)
        .await;
    second.later(minutes(31));
    let mend = format!("{offer}/mend");
    ann.post(&mend, json!({})).await.ok();
    // What it has it does still.
    second.later(minutes(30));
    ann.post(&mend, json!({})).await.ok();
    assert_eq!(ann.get(&offer).await.ok()["state"], "lapsed");
}

#[tokio::test]
async fn all_that_is_due_is_done_before_anybody_has_the_record() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.admin().await;
    // Nobody works: whoever comes has it done.
    let (_, offer) = made(ann, json!({"minutes": 60, "nudge": 60})).await;
    app.later(minutes(60));
    let take = format!("{offer}/take");
    ann.post(&take, json!({}))
        .await
        .refused(422, "offer_closed");
    let there = ann.get(&offer).await.ok();
    assert_eq!(
        (&there["state"], &there["nudged"]),
        (&json!("lapsed"), &json!(1))
    );
    // One minute before it, he has it, and it never lapses.
    let (_, offer) = made(ann, json!({"minutes": 60})).await;
    app.later(minutes(59));
    ann.post(&format!("{offer}/take"), json!({})).await.ok();
    app.later(minutes(60));
    app.work().await;
    assert_eq!(ann.get(&offer).await.ok()["state"], "taken");
    // What it changes besides, nobody has before it either.
    let (enter, offer) = made(ann, json!({"minutes": 60})).await;
    app.later(minutes(60));
    assert_eq!(ann.post(&enter, json!({})).await.ok(), 1);
    assert_eq!(ann.get(&offer).await.ok()["state"], "lapsed");
    // The task that comes for it later finds nothing to do.
    app.work().await;
    assert_eq!(ann.post(&enter, json!({})).await.ok(), 1);
}

#[tokio::test]
async fn many_who_come_at_that_moment_have_it_done_once() {
    let first = TestApp::start(app(), &[]).await;
    let second = first.again(app(), &[]).await;
    let ann = first.admin().await;
    let bob = &second
        .anyone()
        .signed_in("admin@example.test", roka_testing::PASSWORD)
        .await;
    for _ in 0..5 {
        let (enter, offer) = made(ann, json!({"minutes": 60, "nudge": 60})).await;
        first.later(minutes(60));
        second.later(minutes(60));
        let take = format!("{offer}/take");
        let come = async |who: &Client| {
            let took = who.post(&take, json!({})).await;
            took.refused(422, "offer_closed");
        };
        let came = async |who: &Client| {
            assert_eq!(who.post(&enter, json!({})).await.ok(), 1);
        };
        tokio::join!(
            come(ann),
            come(bob),
            came(ann),
            came(bob),
            async { first.work().await },
            async { second.work().await },
        );
        let there = ann.get(&offer).await.ok();
        assert_eq!(
            (&there["state"], &there["nudged"]),
            (&json!("lapsed"), &json!(1))
        );
    }
}

#[tokio::test]
async fn a_program_that_ends_in_the_middle_has_done_nothing_and_another_does_it_once() {
    let app = Arc::new(TestApp::start(app(), &[]).await);
    let ann = app.admin().await;
    let (enter, offer) = made(ann, json!({"minutes": 60})).await;
    app.later(minutes(60));
    let hangs: Arc<Hangs> = app.context().shared().unwrap();
    hangs.0.store(true, Ordering::Release);
    let working = app.clone();
    let doing = tokio::spawn(async move { working.work().await });
    let begun = "SELECT count(*) FROM pg_locks l JOIN pg_class c ON c.oid = l.relation WHERE c.relname = 'room' AND l.mode = 'RowExclusiveLock'";
    while app.sql::<i64>(begun, &[]).await == [0] {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    doing.abort();
    assert!(doing.await.unwrap_err().is_cancelled());
    hangs.0.store(false, Ordering::Release);
    assert_eq!(ann.get(&offer).await.ok()["state"], "open");
    // Whoever comes does not wait until the task is another's.
    assert_eq!(ann.post(&enter, json!({})).await.ok(), 1);
    assert_eq!(ann.get(&offer).await.ok()["state"], "lapsed");
    app.later(minutes(30));
    app.work().await;
    assert_eq!(ann.post(&enter, json!({})).await.ok(), 1);
}

#[tokio::test]
async fn one_that_goes_wrong_keeps_others_out_until_it_is_given_up() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.admin().await;
    let (_, offer) = made_wrong(ann, json!({"minutes": 60}), json!("error")).await;
    app.later(minutes(60));
    let mend = format!("{offer}/mend");
    ann.post(&mend, json!({})).await.refused(409, "due_first");
    app.work().await;
    ann.post(&mend, json!({})).await.refused(409, "due_first");
    for _ in 0..4 {
        app.later(minutes(20));
        app.work().await;
    }
    // Given up it waits for a person, who can put right what is wrong with the record; done again, it goes well.
    ann.post(&mend, json!({})).await.ok();
    assert_eq!(ann.get(&offer).await.ok()["state"], "open");
    let stopped = ann.get("/api/tasks/stopped").await.ok();
    let one = &stopped["data"][0];
    assert_eq!(one["name"], "offers.lapse", "{stopped}");
    let retry = format!("/api/tasks/{}/retry", one["id"]);
    ann.post(&retry, json!({"why": "mended"})).await.ok();
    app.work().await;
    assert_eq!(ann.get(&offer).await.ok()["state"], "lapsed");

    // What is refused is given up at once.
    let (_, offer) = made_wrong(ann, json!({"minutes": 60}), json!("not_today")).await;
    app.later(minutes(60));
    app.work().await;
    ann.post(&format!("{offer}/mend"), json!({})).await.ok();
    assert_eq!(ann.get(&offer).await.ok()["state"], "open");
}

/// One that has another name in a newer program, and one it has no more: a migration says so.
#[tokio::test]
async fn it_goes_along_with_its_name_or_is_dropped_by_a_migration() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.admin().await;
    let n = async |sql: &str| app.sql::<i64>(sql, &[]).await[0];
    let (_, first) = made(ann, json!({"minutes": 60})).await;
    let old = "SELECT roka_tasks.rename_deadline('offers.lapse', 'offers.gone')";
    assert_eq!(n(old).await, 1);
    app.later(minutes(60));
    app.work().await;
    assert_eq!(ann.get(&first).await.ok()["state"], "open");
    let new = "SELECT roka_tasks.rename_deadline('offers.gone', 'offers.lapse')";
    assert_eq!(n(new).await, 1);
    app.work().await;
    assert_eq!(ann.get(&first).await.ok()["state"], "lapsed");
    let (_, second) = made(ann, json!({"minutes": 60})).await;
    assert_eq!(
        n("SELECT roka_tasks.drop_deadline('offers.lapse')").await,
        1
    );
    app.later(minutes(60));
    app.work().await;
    assert_eq!(ann.get(&second).await.ok()["state"], "open");
}

#[tokio::test]
async fn it_is_reached_whatever_became_of_who_set_it() {
    let app = TestApp::start(app(), &[]).await;
    let admin = app.admin().await;
    let ann = app.person("ann").await;
    let id = ann.account().await;
    app.grant(&id, "clerk", None).await;
    let (_, offer) = made(&ann, json!({"minutes": 60})).await;
    let time = format!("{offer}/time");
    ann.post(&time, json!({"does": "pause"})).await.ok();
    ann.post(&time, json!({"does": "resume"})).await.ok();
    // What he held is taken back: he sets it no more, and what he set stays.
    let grants = admin.get(&format!("/api/grants?account={id}")).await.ok();
    let grant = grants["data"][0]["id"].as_str().unwrap();
    admin.delete(&format!("/api/grants/{grant}")).await.ok();
    ann.post(&time, json!({"does": "pause"}))
        .await
        .refused(403, "not_allowed");
    app.later(minutes(60));
    app.work().await;
    assert_eq!(admin.get(&offer).await.ok()["state"], "lapsed");
    // A record that is gone takes what was to happen to it along.
    let (_, offer) = made(admin, json!({"minutes": 60})).await;
    admin.delete(&offer).await.ok();
    app.later(minutes(60));
    app.work().await;
    let left = "SELECT count(*) FROM roka_tasks.deadline";
    assert_eq!(app.sql::<i64>(left, &[]).await, [0]);
    let stopped = "SELECT count(*) FROM roka_tasks.task WHERE stopped";
    assert_eq!(app.sql::<i64>(stopped, &[]).await, [0]);
}
