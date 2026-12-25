# In the background: tasks, the clock, between modules, other systems, caches

## Tasks

```rust
#[derive(Serialize, Deserialize)]
struct SendReceipt { order: Id<Order> }

impl Task for SendReceipt {
    const NAME: &'static str = "orders.send_receipt";
    async fn run(self, job: Job) -> Result<()> { … }
}
```

The module says `.task::<SendReceipt>()`. `tx.enqueue(SendReceipt { order })?` has it done once this is committed, `tx.enqueue_at(task, moment)?` then; a moment gone by is
at once.

| Of a kind | Says | Else |
| --- | --- | --- |
| `LANE` | what it uses up, below | `Io` |
| `AT_ONCE` | so many at once in an instance | three quarters of the lane |
| `IN_ALL` | so many at once over all instances: `Some(2)` | as many as like |
| `PACE` | so many may begin in a while over all instances, tries counted: `Some(Pace::a_minute(60))` | as many as like |
| `WITHIN` | how long it, or one step, may take | a minute |
| `AGAIN` | the waits before each new try | five, from a minute to eight hours |
| `WAITS` | `false`: given up, it does not wait for a person here | `true` |
| `key()` | the same thing waits once | each is one |
| `about()` | the record it is about: `About::of(self.order)` | none |
| `gave_up(tx)` | what to do with the rest when it is given up | nothing |

| `Lane` | For what |
| --- | --- |
| `Io` | it waits for others most of the time; many at once |
| `Memory` | it holds much at once, a large file; one or two at once |
| `Cpu` | it reckons; fewer than there are cores, and on a thread of its own (`tokio::task::spawn_blocking`) |
| `Heavy` | it waits for a program that is slow itself |

It may be done twice, so:

- change the database in `job.finish(|tx| async move { … })`, the last there is to do: it is committed with crossing the task off, so it is done
  once, whatever happens; what goes before the last, in `job.transaction(…)`; what is kept of a try that came to nothing, in `job.in_vain(…)`: the audit has that as failed;
- give another system the id of the thing itself as the key (this payment's); where there is none, `job.run_id()`: the same at every try, another
  once a task of the same key is done anew for something else (`job.id()` is not: it is the line of the queue); `job.tries()` counts them;
- long work goes by steps: `job.step(done, parts, &so_far)`, and at the beginning `job.so_far()`;
- look at much by `job.report()`.

Many put in as one, or one long one, so that it can be seen how far it is and be stopped; `then` is done once, when nothing of it is left to be
done by itself:

```rust
let batch: Id<Batch> = tx.batch("orders.send").then(&SendReceipt { order })?.enqueue(parcels)?;
```

Whoever put it in gets it from `GET /api/batches/{id}`, and by `GET /api/batches` all of his; `POST /api/batches/{id}/cancel` takes away what waits, and one
under way ends at its next `job.step`. In a page the name needs a text. A task with a `key()` is of no batch. In the task, `job.gives(&tx, About::of(file))`
says what came of it; in the one that `then` puts in, `job.follows()` how it went: `done`, `failed`, `dropped`.

A refusal (`check`, `refuse`) is not tried again. `roka::tasks::not_called(&error)` tells that another system was not asked at all.

## A time that is over for a record

What happens to one record once a time is over: an order nobody paid is cancelled, a request nobody answered goes to somebody else.

```rust
struct Unpaid;

impl Deadline for Unpaid {
    type Of = Order;
    const NAME: &'static str = "orders.unpaid";
    async fn reached(tx: Tx, mut order: Order) -> Result<()> {
        if order.status == Status::Placed {
            order.status = Status::Cancelled;
            tx.save(&mut order).await?;
        }
        Ok(())
    }
}
```

The module says `.deadline::<Unpaid>()`. In a transaction that has the record locked, or made it:

| `tx.deadline::<Unpaid>(order.id)` | Does |
| --- | --- |
| `.start(length).await?` | from now, anew where it was there; gives the moment it is over |
| `.pause()`, `.resume()` | stands still with what is left; goes on with that. Twice is as once |
| `.reckon()` | the end anew by the calendar as it is now; it began when it began |
| `.stop()` | nothing happens any more |

`Length::Time(duration)`, `Length::Until(moment)`, `Length::WorkingTime(duration, place)`, `Length::WorkingDays(n, place)`. How they stand: `db.deadlines::<Unpaid>(&ids).await?` gives a
`Remains::Until(moment)`, a `Remains::Still(left)` or, of one in working days, a `Remains::StillDays(days, time_of_day)` for each that has one.

- Whoever locks the record after the time is over finds it done: before he has it, all that is due of it is done in its order, each in a transaction of its own as the system. So a
  handler never has an order that should have been cancelled a second ago, and needs no look at the clock.
- The same for what a `Tx` looks for by a rule or an id (`find`, `find_all`, `count`, `exists`, `lock_all`, `all_visible`): what is due of that kind is done before it is found, so
  `tx.find_all(Order::status.is(Status::Placed))` leaves out the one whose time to be paid ended a second ago. What cannot be done now is found as it is.
- Not so for what only looks: a `Reader` (every `GET`), a listing, SQL of your own past what he may see (`unchecked("…").all`). They change nothing, so they may show it as it was until the task that sees to it
  has run, mostly within a second. Where that matters on a page, show what `db.deadlines::<Unpaid>(&ids)` says of it; what decides something takes a `Tx`.
- It is done once, whatever ends in the middle, and goes with the record when that is deleted.
- It changes other records too: `const OVER: &'static [&'static str] = &["room"];` and `.also(About::of(room_id))` before `.start(…)`. Nobody has those before it either.
  Each one it changes is given, or it is told while you write, as it is reached; what it makes itself is not.
- Which ones it changes shows only by then (who is next in the queue, what follows from what others did meanwhile): `const FINDS: &'static [&'static str] = &["room"];`, and nothing is
  given. Nobody is kept from those: until the task has come to it, mostly within a second, whoever has one sees it as it was. Where they can be said before, say them by `OVER`.
- Where it comes to nothing it is tried again after ten seconds, a minute and five; meanwhile whoever comes is refused with 409 `due_first`. Refused, or given up, it waits for a person like any
  task, and keeps nobody from the record any more.
- One that the program has no more does nothing and keeps nobody out. `check`, and the log at the start, say how many are left; a migration deletes them, or gives them their new name.

## By the clock

| On the module | Does |
| --- | --- |
| `.round(Round::every(std::time::Duration::from_secs(60), "name", work))` | first at once, then again and again; not a `SignedDuration`, as elsewhere |
| `.round(Round::at(When::Daily(time), "name", work))` | by the calendar; also `When::WorkingDays`, `When::Weekly`, `When::Monthly` |
| `.round(Round::at(…).each_missed(31))` | each of its times by itself and in order, also up to 31 that were missed: what belongs to its day. One that goes wrong is tried until it goes well, or somebody passes over it (`POST /api/rounds/{name}/skip`); without it, the last of those missed makes up for all |
| `.keep(Order::placed_at, &KEEP_CANCELLED, \|\| rule)` | lets records go that are old enough; `KEEP_CANCELLED` is a `Setting<Option<i64>>` |

`work` takes a `Due` and is done as the system, by one instance. What it changes and looks at goes by its name, which it does not say again;
A daily one counts from when the system first has it: what was before that is no time it missed.
`due.day()` and `due.at()` tell for which of its times it is done, which is not now where one was missed:

```rust
async fn close_old(due: Due) -> Result<()> {
    due.transaction(|tx| async move {
        for mut order in tx.lock_all(Order::status.is(Status::Placed).first(500), may(MANAGE)).await? {
            order.status = Status::Cancelled;
            tx.save(&mut order).await?;
        }
        Ok(())
    })
    .await
}
```

## By the calendar of who works

| Asked | By |
| --- | --- |
| whether a day is worked; the nth working day after one | `db.is_working(day, place)`, `db.working_days_after(day, n, place)` |
| the moment so much work was done since another | `db.working_hours_after(moment, SignedDuration::from_hours(4), place)`: nights, days off and pauses at noon do not count |
| more than one thing, or many | `db.calendar(place)` once, then `works`, `after`, `days_after` (the same time so many working days on), `hours_after`, and back from a moment `before`, `days_before` (when to remind of what ends then), `hours_before`; `worked_between`, `is_open`, `there` (day and time by the clock there) |

`place` is `Some(SITE.at(id))`, or `None` for what counts for all. The people who run the system set the week (`work_days.week`), the hours (`work_days.hours`) and
single days (`PUT /api/work-days/{day}`, half a day by its own `hours`), for all or for a place; a place without its own has those of the nearest it is within. By which clock the places of a
kind go is SQL on the module: `.place_zone(SITE, "SELECT time_zone FROM site WHERE id = $1")`; where that gives nothing, `APP_TIME_ZONE`.

## Between modules

What a lower module cannot know it asks, or tells. It defines the type:

```rust
pub struct Ordered { pub product: Id<Product> }
impl Question for Ordered { type Answer = bool; const NAME: &'static str = "products.ordered"; }
```

- To ask: `.asks::<Ordered>()` on its module and `db.ask(Ordered { product }).await?`; the other module `.answers(ordered)`, an
  `async fn(Reader, Arc<Ordered>) -> Result<bool>`. What no module answers does not start; what goes on without says `.asks_maybe::<Ordered>()`, and
  `db.ask_maybe(…).await?` is none then.
- To tell: a `Happening`, `.tells::<Received>()`, `tx.tell(Received { … }).await?`; the others `.hears(received)`, an `async fn(Tx, Arc<Received>) -> Result<()>`.
- Whoever hears it may do what has the same told of another record, which holds back a third: then `fn about(&self) -> Option<Uuid> { Some(self.order.uuid()) }` of the `Happening`
  says of which it is told. Told again of one it is still being told of, or without `about` told within itself at all, it is refused as a mistake that names the way, and so is
  what goes on more than sixteen deep: that is a task for each.
  An error of theirs undoes all; the codes they refuse with they say on their module: `.hears(received).refuses(&["store_counting"])`.

## The moment something holds

What goes on by itself as soon as a condition holds of a record, whatever made it so: said once, and not behind each thing that may make it so.

```rust
Module::new("stock").whenever(
    Whenever::new("stock.send_paid", Order::status.is(Status::Paid), |tx: Tx, order: Order| async move { send(&tx, order.id).await })
        .or_else(|tx: Tx, mut order: Order, no: Refusal| async move {
            order.stuck = Some(no.code);
            tx.save(&mut order).await
        }),
)
```

- It is done in the transaction that made it hold, before that is committed, with the record locked: both or neither. It is done as whoever called, asks for no right of
  his, and the audit names it.
- The module of the record need not know: this is how one that knows nothing of others hands on what it has brought about.
- Where it refuses, all is refused so and nothing has changed: `.refuses(&["nothing_there"])` says the codes, which then stand in the description of the interface. With `.or_else(…)` only what it did itself is undone, what made the condition hold stays, and this puts the refusal
  where a person sees it.
- It is done where the condition did not hold before the transaction and does at its end; one that holds already is left alone. What it does may make another condition hold, which goes on
  in the same transaction.
- The condition may ask for rows of the record (`having`). Where it asks for records of another kind that name this one, `.by(Order::customer_id)` says so: of two orders of a customer at once the
  second sees the first. It asks nothing of who calls or of the clock: what comes with time is a deadline.
- What a statement of your own writes (`execute`) is not noticed.

## Telling that something changed

`insert`, `save`, `delete` tell it. After SQL of your own: `tx.changed(topic)`. Something small in this process after the commit, that may be lost: `tx.after_commit(…)`.

## Other systems

| Where it is | By |
| --- | --- |
| at an address the deployment sets | `roka::partners`: from a `Job`, or from a `Visit` where somebody waits for the answer; from a `Tx` or a `Reader` it does not compile |
| at an address a person typed | `roka::calls::Outgoing` ([settings](settings.md)) |
| behind a client or a protocol of its own | `roka::calls::Side` around each call, kept by `App::share`, and `job.call(&side, twice, …)` (`partners::Asks` has the same for a `Visit`) |

```rust
const CARRIER_URL: EnvSetting = EnvSetting::new("CARRIER_URL", "Where the carrier is called").optional();
const CARRIER_POLL_URL: EnvSetting = EnvSetting::new("CARRIER_POLL_URL", "Where it is asked what became of a parcel").optional();
const CARRIER_KEY: EnvSetting = EnvSetting::new("CARRIER_KEY", "What it knows us by").secret().optional();
const CARRIER: Partner = Partner::new("carrier", CARRIER_URL).key(CARRIER_KEY);

roka::partners::post(&job, &CARRIER, "/labels", &parcel, &body).await?
```

- `App::partner(CARRIER)` puts it in, its settings with it. `.key_in("x-api-key", KEY)` sends the key in that header; `.signs_by(KEY)` never sends it,
  and `partners::access(&job, &CARRIER)?.key()` gives it to what signs. `.within(duration)`, `.most(bytes)`.
- Another host of the same one: `.also(&[("poll", CARRIER_POLL_URL)])`; a request goes there by its whole address, from `access(…)?.at("poll")?`.
- Any request made by something else: `partners::ask(&job, &CARRIER, twice, request, read)`, with a `Request` of the crate `http`. The body is bytes or a stream (`partners::Body`); `read` gets the whole
  answer and gives what it is, or `No::Refused`, `No::NotDone` (for sure), `No::Unknown`. `partners::usual` reads it by its status.
- `twice` says what it does to the other side to be asked the same again:

| `Twice::` | When |
| --- | --- |
| `Known(key)` | it knows it again by the `Idempotency-Key`, which this sends: the id of the payment itself |
| `InIt` | it knows it again by something in the request: the order's number, a header of its own |
| `Harmless` | it only looks, or a second one is no harm |
| `Double` | it does it twice. Asked once: where no answer came, the program ended, or what came after it went wrong, the task stops (`<partner>_unknown`) |

```rust
match partners::ask(&job, &CARRIER, Twice::Double, request, partners::usual).await {
    Err(error) if partners::unknown(&error, &CARRIER) => job.transaction(|tx| async move { /* written down as not known, and a task put in that looks */ }).await,
    done => { … }
}
```

- From a `Visit` nothing is asked again by itself: 422 `<partner>_refused`, 503 `<partner>_away`, 502 `<partner>_unknown`. What the other side said stands in the log and with the stopped task.
- A token of theirs that ends after a while: `roka::tokens::token(&job, "carrier", get).await?`, where `get` asks them and gives a `Given { token, lasts }`. All
  instances use the one, and it is got anew before it ends. Where they say it is none any more: `tokens::not_any_more(&job, "carrier", &token)`.

## Running a program

One that does its work and ends (`ffmpeg`), from a task; Cargo feature `programs`.

```rust
const AT: EnvSetting = EnvSetting::new("APP_FFMPEG", "Where ffmpeg is").optional();
const FFMPEG: Program = Program::new("ffmpeg", AT);       // App::program(FFMPEG)
const LIMITS: Limits = Limits::new(Duration::from_secs(1800), 1 << 30);

let folder = job.scratch(2 << 30)?;                       // gone when the task is over, with all in it
folder.put("in.mov", coming).await?;
let mut running = programs::run(&job, &FFMPEG, &folder, ["-i", "in.mov", "out.mp4"], LIMITS)?;
while let Some(line) = running.line().await? { /* how far it is */ }
running.ended().await?.ok()?;                             // or look at `code` and `said`
```

- No shell, none of our environment. Beyond the time, the memory or the size of the folder it is ended with all it began, and the task stops with `<program>_over_limits`.
- It may take the network and read files as this program may: what you do not trust runs in a container of its own, behind a partner.

## Kafka and RabbitMQ

Features `kafka`, `rabbitmq`. `tx.say(topic, key, json)` tells with the commit; it is an error where the deployment tells nobody, so ask `roka::streams::on(tx)` first where that may
be. To hear: `App::hear(Ear::new(topic, group, |tx, messages| async move { … }))`. In tests one in memory: `App::streams(roka::streams::Kept::default())`.

## Kept for a while

```rust
struct Published;
impl Cached for Published { type Value = i64; const NAME: &'static str = "stores.published"; }

let n = db.cached::<Published, _, _>(&store.to_string(), || async { … }).await?;
tx.forget::<Published>(&store.to_string())?;      // with every change; "" forgets all of it
```

`MOST` is how many are kept, `SHARED_FOR` keeps them in the service beside the instances too. Put into the key whatever the value depends on: language, store, currency.
