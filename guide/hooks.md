# Webhooks: what other systems send here

How another system is told of changes: [calling](calling.md).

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
