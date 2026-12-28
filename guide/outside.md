# Other systems: asked, Kafka and RabbitMQ

## Other systems

| Where it is | By |
| --- | --- |
| at an address the deployment sets | `roka::partners`: from a `Job`, or from a `Visit` where somebody waits for the answer; from a `Tx` or a `Reader` it does not compile |
| at an address a person typed | `roka::calls::Outgoing` ([deployment](deployment.md#calls-to-addresses-people-type)) |
| behind a client or a protocol of its own | `roka::calls::Side` around each call, kept by `App::share`, and `job.call(&side, twice, …)` (`partners::Asks` has the same for a `Visit`) |

```rust
const CARRIER_URL: EnvSetting = EnvSetting::new("CARRIER_URL", "Where the carrier is called").optional();
const CARRIER_POLL_URL: EnvSetting = EnvSetting::new("CARRIER_POLL_URL", "Where it is asked what became of a parcel").optional();
const CARRIER_KEY: EnvSetting = EnvSetting::new("CARRIER_KEY", "What it knows us by").secret().optional();
const CARRIER: Partner = Partner::new("carrier", CARRIER_URL).key(CARRIER_KEY);

roka::partners::post(&job, &CARRIER, "/labels", &parcel, &body).await?
```

- `App::partner(CARRIER)` puts it in, its settings with it. `.key_in("x-api-key", KEY)` sends the key in that header; `.signs_by(KEY)` never sends it,
  and `partners::access(&job, &CARRIER).await?.key()` gives it to what signs. `.within(duration)`, `.most(bytes)`.
- Another host of the same one: `.also(&[("poll", CARRIER_POLL_URL)])`; a request goes there by its whole address, from `access(…).await?.at("poll")?`.
- Where it is [simulated](develop.md#services-outside), what `App::simulates("carrier", …)` says answers; `at` and `key` give made-up ones then. `.before_sign_in()` where it is met before anybody has signed in.
- Any request made by something else: `partners::ask(&job, &CARRIER, twice, request, read)`, with a `Request` of the crate `http`. The body is bytes or a stream (`partners::Body`); `read` gets the whole
  answer and gives what it is, or `No::Refused`, `No::NotDone` (for sure), `No::Unknown`. `partners::usual` reads it by its status.
- One that speaks gRPC: `roka::grpc::ask(&visit, &CARRIER, twice, method, &message)` ([grpc](grpc.md#asking-another-system)).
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

## Kafka and RabbitMQ

Features `kafka`, `rabbitmq`. `tx.say(topic, key, json)` tells with the commit; it is an error where the deployment tells nobody, so ask `roka::streams::on(tx)` first where that may
be. To hear: `App::hear(Ear::new(topic, group, |tx, messages| async move { … }))`. In tests one in memory: `App::streams(roka::streams::Kept::default())`.
