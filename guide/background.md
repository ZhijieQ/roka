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

- change the database in `job.transaction(|tx| async move { … })`; what is kept of a try that came to nothing, in `job.in_vain(…)`: the audit has that as failed;
- give another system `job.id()` as the key: it is the same at every try; `job.tries()` counts them;
- long work goes by steps: `job.step(done, parts, &so_far)`, and at the beginning `job.so_far()`;
- look at much by `job.report()`.

A refusal (`check`, `refuse`) is not tried again. `roka::tasks::not_called(&error)` tells that another system was not asked at all.

## By the clock

| On the module | Does |
| --- | --- |
| `.every(std::time::Duration::from_secs(60), "name", work)` | first at once, then again and again; not a `SignedDuration`, as elsewhere |
| `.at(When::Daily(time), "name", work)` | by the calendar; also `When::WorkingDays`, `When::Weekly`, `When::Monthly` |
| `.keep(Order::placed_at, &KEEP_CANCELLED, \|\| rule)` | lets records go that are old enough; `KEEP_CANCELLED` is a `Setting<Option<i64>>` |

`work` takes a `Context` and is done as the system, by one instance. It opens its own transaction, under the name the audit has:

```rust
async fn close_old(cx: Context) -> Result<()> {
    cx.transaction(&Caller::system("orders.close_old"), &Action::new("orders.close_old"), |tx| async move {
        for mut order in tx.lock_all(Order::status.is(Status::Placed).first(500), may(MANAGE)).await? {
            order.status = Status::Cancelled;
            tx.save(&order).await?;
        }
        Ok(())
    })
    .await
}
```

Working days: `db.is_working(day, place)`, `db.working_days_after(day, n, place)`; for many days
`db.calendar(place)` once, then `works` and `after`.

## Between modules

What a lower module cannot know it asks, or tells. It defines the type:

```rust
pub struct Ordered { pub product: Id<Product> }
impl Question for Ordered { type Answer = bool; const NAME: &'static str = "products.ordered"; }
```

- To ask: `.asks::<Ordered>()` on its module and `db.ask(Ordered { product }).await?`; the other module `.answers(ordered)`, an
  `async fn(Reader, Arc<Ordered>) -> Result<bool>`.
- To tell: a `Happening`, `.tells::<Received>()`, `tx.tell(Received { … }).await?`; the others `.hears(received)`, an `async fn(Tx, Arc<Received>) -> Result<()>`.
  An error of theirs undoes all.

## Telling that something changed

`insert`, `save`, `delete` tell it. After SQL of your own: `tx.changed(topic)`. Something small in this process after the commit, that may be lost: `tx.after_commit(…)`.

## Other systems

| Where it is | By |
| --- | --- |
| at an address the deployment sets | `roka::partners`, in a task |
| at an address a person typed | `roka::calls::Outgoing` ([settings](settings.md)) |
| behind a client or a protocol of its own | `roka::calls::Side` around each call, kept by `App::share`, and `job.call(&side, …)` |

```rust
const CARRIER_URL: EnvSetting = EnvSetting::new("CARRIER_URL", "Where the carrier is called").optional();
const CARRIER_KEY: EnvSetting = EnvSetting::new("CARRIER_KEY", "What it knows us by").secret().optional();
const CARRIER: Partner = Partner::new("carrier", CARRIER_URL).key(CARRIER_KEY);

roka::partners::post(&job, &CARRIER, "/labels", &parcel, &body).await?
```

- `App::partner(CARRIER)` puts it in, its settings with it. `.key_in("x-api-key", KEY)` sends the key in that header; `.signs_by(KEY)` never sends it,
  and `partners::access(&job, &CARRIER)` gives it to what signs. `.within(duration)`, `.most(bytes)`.
- Any request made by something else: `partners::ask(&job, &CARRIER, Some(key), request, read)`, with a `Request` of the crate `http`. The body is bytes or a stream (`partners::Body`); `read` gets the whole
  answer and gives what it is, `No::Refused` or `No::Broken`. `partners::usual` reads it by its status.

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
