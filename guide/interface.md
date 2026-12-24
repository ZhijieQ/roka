# The interface: routes, answers, lists, live answers, what comes in, tools for assistants

How it is asked from outside, with all codes: [calling](calling.md).

## A route

```rust
Module::new("orders").routes([
    list("/api/orders", SIGNED_IN, Listing::<Order>::new().filter(Order::status).sort(Order::placed_at)),
    get("/api/orders/{id}", SIGNED_IN, read),
    post("/api/orders/{id}/refund", REFUND, refund),
])

async fn refund(tx: Tx, Path(id): Path<Id<Order>>) -> Result<Json<Order>> {
    let mut order = tx.lock(id, refunding()).await?;
    order.status = Status::Refunded;
    tx.save(&mut order).await?;
    Ok(Json(order))
}
```

- `get`, `post`, `put`, `patch`, `delete`, `list` take an address, who it is for (`PUBLIC`, `SIGNED_IN` or a `Permission`) and what answers.
- What answers takes first what it is: `Reader` (most of what is a `get`), `Report`, `Tx` (never a `get`), or `Visit`, which opens its own
  (`visit.reader()`, `visit.transaction(…)`) for what asks another system in between, and is done twice when it comes twice.
- Another system is asked by `visit.aside(ask()).await`, with no reader or transaction open: meanwhile the place among the requests under way
  is another's, so that a slow one does not keep all others out.
- What goes into a transaction need not be cloned: `let (order, input) = (&order, &input); visit.transaction(|tx| async move { … })`.
- Then what it needs: `Path`, `Query`, `Json`; `ListQuery` for a list of your own by `db.list(&listing, &query)`; `roka::web::Upload` for bytes
  as they come.
- It gives `Json<…>`, or `Created<…>` for 201.
- A route with a permission also has to say over what it is held: by `lock` or `find` with a rule, or `tx.require(REFUND, place)`; for what is
  in no place `tx.require_everywhere(MANAGE)`, for what hangs on no data `tx.require_anywhere(MANAGE)`. Without it only who holds it over everything passes, and what takes a `Visit` lets nobody else in to begin with: see `.scoped()`.

| Added to a route | Says |
| --- | --- |
| `.named("refund")` | its name in the audit and the description, `orders.refund`; without it made of the method and the address |
| `.repeatable("why")` | done twice without harm: no `Idempotency-Key` needed. Without it no `post` or `patch` with a `Visit` starts, and nothing but a `get` with an `Upload` |
| `.unaudited("why")` | what goes well is not in the audit |
| `.confirmed()` | he has shown in the last ten minutes that it is he; for some of it only: `tx.confirmed()?` |
| `.before_second_factor()` | also for who has yet to set one up |
| `.shown_once()` | a secret in the answer is not given again |
| `.live()` | a `get` that is answered again when it changes |
| `.for_assistants("when to use it")` | a tool for AI assistants (feature `assistants`); not with `.confirmed()` nor an `Upload` |
| `.refuses(&["nothing_ordered"])` | the codes of its own it is refused with: not those any address may answer (`not_allowed`, `input_invalid`, `not_found`, …), nor those of the operation it does to a record (below). Outside of production one that was not said is a 500 that names it |
| `.deprecated("2027-06-01", "/api/orders/{id}")` | it goes on that day, for what is there instead: headers `Sunset` and `Link`, the description says it, and the metric `app.http.deprecated` counts who still asks |
| `.scoped()` | what takes a `Visit` and needs a permission says itself over what (`visit.reader().await?.require(REFUND, place)?`), before it does anything: who holds it in one place is let in. Never asked, its answer is not given |
| `.can_be_tried()` | with the header `try: true` it says what would come of it and leaves nothing behind: 204, or why not. Not where a secret could be guessed by it: no refusal of a try is written down |
| `.body_limit(bytes)` | instead of two megabytes |
| `.at_most(5, SignedDuration::from_hours(1))` | each caller, who is not signed in by his network, so often within any such time; counted in the database, over all instances. Refused or wrongly filled in does not count |

- Plain axum: `Module::axum(access, router)`; with a permission for who holds it over everything, or `Module::axum_scoped(REFUND, router)`
  where its handlers say over what, as with `.scoped()`. They can take a `Visit`; checks of the input, the key and the audit
  are theirs to do; `.describes("GET /files/{id}", json!({…}))` puts what OpenAPI is to say of an address in the description.
- Another route, asked from here for whoever asks, with all its checks:

```rust
let orders = visit.route("POST /api/orders").ok_or_else(|| refuse("not_there"))?;
orders.tries(body).await?;                       // what would come of it; it has to say `.can_be_tried()`
let came = orders.run(body, Some(&key)).await?;  // done, once for the key; `came.body` is what it answers
```

- A connection that goes on as another (a WebSocket) is plain axum; `visit.stopping().await` says when the program stops, for it to say goodbye.

## What is sent

A struct with `#[derive(Deserialize, Schema)]`; its limits stand at the field and are in the description too: `#[check(length = 1..=300)]` for a
text, `items` for a list, `range` for a number, `format` for a text of a known form. A field that is not known is refused.

To change some fields only, what is left out has to be told from what is emptied:

```rust
#[derive(Deserialize, Schema)]
struct Change {
    name: Option<String>,        // cannot be empty: left out and null both leave it
    #[serde(default)]
    boss: Edit<Id<Person>>,      // left out: stays; null: emptied
}
change.boss.onto(&mut person.boss);     // `onto_text` for a String that is kept empty
```

`Edit` without `#[serde(default)]` does not compile: left out would be emptied.

## Refusals

- `check(holds, "code")?` or `Err(refuse("code"))`: 422 with the code. Another status: `Refusal::new(409, "code")`. The route says it: `.refuses(&["code"])`; what another part refuses with stands with it (`roka::files::ATTACHING`).
- `.at_field("mobile")` says at which field, `.given(value)` what was there, for who does not see what was sent.
- `both(one, other)?` looks at two fields and tells both, where each says its field (`.at_field`); else the first alone.
- Any other error by `?` is the program's: 500, with what happened in the log only. `.doing(|| …)` says what was being done.

## What may be done with a record

One `Operation` says who may do it and when; the lock asks it, and the opened record tells the page.

```rust
fn refunding() -> Operation<Order> {
    Operation::new("refund", may(REFUND)).needs(Order::status.is(Status::Paid), "order_not_paid")
}
```

- The name is the last part of the address; `change` for a `put` of the record, `remove` for a `delete`.
- `when`: elsewhere the page does not hear of it. `needs`: it does, with the code of why not yet.
- Several may follow each other: the first that does not hold is told.
- `only("field", rule)`: a field that is only for some; the lock is asked with `refunding().given(…)`, the fields that were sent.
- `Resource::operations` names them all; `db.open(id)` gives an `Opened<Order>`: beside the fields of the record
  `"can": [{"name": "cancel"}, {"name": "refund", "code": "order_not_paid"}]`. With a code it cannot be done yet; what is not named is not for him; `without` names fields that are not.

## Lists

`Listing::<Order>::new()` with `.filter(field)`, `.filter_part(Line::product_id)` (a field of its rows), `.sort(field)`, `.search(field)`, and
`.search_also(|typed| …)` where people say it another way than it is kept. Each needs an index, which `check` asks for:

| For | Index |
| --- | --- |
| a filter or an order | the field, then `id`; money by its currency first |
| `.sort_by([Order::status.up(), Order::placed_at.down()])`, asked by `sort=status,-placed_at` or all of it the other way | `(status, placed_at DESC, id DESC)`: the `id` as the last |
| the search | `USING gin (roka.letter_pairs(name))`, of several `roka.letter_pairs(coalesce(a, '') \|\| ' ' \|\| coalesce(b, ''))` |

`.can(["approve", "pay"])` lets it be asked for those he can do one of these with now, by the names of the `Operation`s of the kind: `can=approve,pay`. It is the operation itself that is
asked, who, `when` and `needs`: what is on such a list he can do, and what he can do is on it. It is for "what waits for me"; what the operations look at needs an index, which `check` asks for.

`.exported("orders", 10_000)` gives all of it as a file (CSV) to who asks for `text/csv`, up to so many rows: every column of the table the
caller sees, moments by his clock, amounts in whole units; the audit keeps who took it. What has to be told in other words, or has more rows,
is a route with a `Report` or a task.

A list of your own by `db.list(&listing, &query)` takes no condition beside: what always holds stands in `visible()`, any other is a filter, or
`db.find_all(rule)` without the pages. A day of a moment is asked by its two ends ([calling](calling.md)).

## Live answers

A route with `.live()` is answered again when a record it opened or listed changes. What it read by SQL of its own: `db.watch(topic)`, and whoever
changes that says `tx.changed(topic)`.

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
- Several modules, one source: one says `Inbound::by_type(name, verify, "type")`, each `Inbound::types(name, &["payment.succeeded"], take)`.
