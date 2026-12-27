# Other systems: asked, sending here, Kafka and RabbitMQ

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

## What other systems send

`App::inbound(Inbound::new("payments", Verify::StandardWebhooks, paid))`, where `paid(tx: Tx, got: Received)` does it in one transaction as the account
chosen for the source; `got.json()` reads the body. `Inbound`, `Verify` and `Received` are of `roka::hooks`.

- `Verify`: `StandardWebhooks`, `BodyHmac`, `Token`; for any other way a function of your own in its place, from what `Arrived` has (method, headers, query,
  body as it came, secret, sender, time, `shared::<T>()`) to an `Arrival`:

```rust
fn from_the_bank(got: &Arrived<'_>) -> Arrival {
    match opened(got) {
        None => Arrival::NotFromThere,
        Some(Said::Asks(word)) => Arrival::Hello(Answer::text(word)),
        Some(Said::Paid { id, body }) => Arrival::Message(Message::new(id, body).answered(Answer::text("success"))),
    }
}
```

- What it gives as the body is what is kept and what the task gets: what comes encrypted is opened there. `.dated()` where a signed time was looked at.
  Another answer to one of the usual ways: call `Verify::….judge(got)` and change what it gives.
- `.needs(&[…])` the permissions its account has to hold; `.about("/order/id")` where the body says which one it is; `.keeps(&["x-event"])` headers the
  task wants, no other is kept; `.sealed()` keeps the body encrypted; `.stopped(…)` tells your module of one that waits for a person.
- The same message (one id) is taken once, however often it is sent, for a year. What it says may come again under another id, late, or before what it is about:

| Comes | Do |
| --- | --- |
| said already, in another message or here by hand | `lock` by the permission alone (`may(TAKE_PAYMENT)`), look at the state, and give back `tx.unchanged(&order)`: nothing new is no refusal |
| older than what is known | the same, by the time or the version in the body: messages are done in no order |
| of a record that is not there yet | `return Err(got.not_yet("the order"))`: tried again after 1 and 5 minutes, half an hour, 2 and 8 hours, each up to half as long again; then it stops |
| what cannot be right (paid, and it was cancelled) | refuse: it stops at once |

- A refusal, a 404 of `find` and `lock` too, is not tried again by itself: the message stops, stands under `GET /api/inbound/stuck` for who holds `hooks.manage`, and `.stopped(…)` hears of it. He has it done
  again, or drops it and says why.
- Several modules, one source: one says `Inbound::by_type(name, verify, "type")`, each `Inbound::types(name, &["payment.succeeded"], take)`.

## Kafka and RabbitMQ

Features `kafka`, `rabbitmq`. `tx.say(topic, key, json)` tells with the commit; it is an error where the deployment tells nobody, so ask `roka::streams::on(tx)` first where that may
be. To hear: `App::hear(Ear::new(topic, group, |tx, messages| async move { … }))`. In tests one in memory: `App::streams(roka::streams::Kept::default())`.
