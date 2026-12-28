# What is not done at once: tasks, times that are over, the clock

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
| `Own("graphics")` | it needs what only some machines have. Only those take it whose `APP_DOES` says `graphics=1`, or that are given it [while they run](instances.md#what-each-machine-does); until one does it waits, and whoever runs the system is told |
| `.lane()` of a program beside | it asks a [program beside this one](beside.md) |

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

Whoever put it in gets it from `GET /api/batches/{id}`, and by `GET /api/batches` all of his, both also live; `POST /api/batches/{id}/cancel` takes away what waits, and one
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

`Length::Time(duration)`, `Length::Until(moment)`, `Length::WorkingTime(duration, place)`, `Length::WorkingDays(n, place)`, and `Length::WorkingDaysSet(&GIVEN, place)`, so many as a
[setting](settings.md) says. How they stand: `db.deadlines::<Unpaid>(&ids).await?` gives a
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
- One that the program has no more does nothing and keeps nobody out. `check`, and the log at the start, say how many are left; a migration deletes them, or gives them their new name:
  `SELECT roka_tasks.drop_deadline('shop.unpaid');`, `SELECT roka_tasks.rename_deadline('shop.unpaid', 'shop.to_be_paid');`.

## By the clock

| On the module | Does |
| --- | --- |
| `.round(Round::every(std::time::Duration::from_secs(60), "name", work))` | first at once, then again and again; not a `SignedDuration`, as elsewhere |
| `.round(Round::at(When::Daily(time), "name", work))` | by the calendar; also `When::WorkingDays`, `When::Weekly`, `When::Monthly` |
| `.round(Round::at(…).each_missed(31))` | each of its times by itself and in order, also up to 31 that were missed: what belongs to its day. One that goes wrong is tried until it goes well, or somebody passes over it (`POST /api/rounds/{name}/skip`); without it, the last of those missed makes up for all |
| `.round(Round::every(…).always("why"))` | done too while the system as a whole [may only be looked at](settings.md#while-it-may-only-be-looked-at); the others rest then |
| `.round(Round::every(…).never_waits("why"))` | nobody has it wait, nor done at other times: what tells people that something is wrong |
| `.round(Round::every(…).at_least_every(std::time::Duration::from_mins(5)))` | others wait for what it does: whoever runs the system may have it done less often, but no less often than this. Without it that is once a day |
| `.goes_warm(Order::placed_at, &WARM_AFTER, \|\| rule)` | has what is old put aside ([what is old](warm.md)) |
| `.goes_cold(Order::placed_at, &COLD_AFTER)` | has what is older still pressed ([cold](cold.md)) |

Those times are the usual ones: whoever holds `tasks.manage` has it done at others (`POST /api/rounds/{name}/set-when`, back by `…/usual-when`), and all instances go by that from
the next time on. Every so long stays so, between a minute and a day or what you say; by the calendar stays by the calendar, and one with `each_missed` keeps its day, week or month,
each of which is still done once. So `work` goes by `due`, never by the hour the program says.

An instance does four of a system's at once, and beside them two of Roka's own, which none of these keeps waiting. What takes more than a minute is told in the log: it belongs into a task that the
round puts in (`tx.enqueue`).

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
