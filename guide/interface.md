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
    tx.save(&order).await?;
    Ok(Json(order))
}
```

- `get`, `post`, `put`, `patch`, `delete`, `list` take an address, who it is for (`PUBLIC`, `SIGNED_IN` or a `Permission`) and what answers.
- What answers takes first what it is: `Reader` (most of what is a `get`), `Report`, `Tx` (never a `get`), or `Visit`, which opens its own
  (`visit.reader()`, `visit.transaction(…)`) for what asks another system in between, and is done twice when it comes twice.
- Then what it needs: `Path`, `Query`, `Json`; `ListQuery` for a list of your own by `db.list(&listing, &query)`; `roka::web::Upload` for bytes
  as they come.
- It gives `Json<…>`, or `Created<…>` for 201.
- A route with a permission also has to say over what it is held: by `lock` or `find` with a rule, or `tx.require(REFUND, place)`; for what is
  in no place `tx.require_everywhere(MANAGE)`, for what hangs on no data `tx.require_anywhere(MANAGE)`. Without it only who holds it over everything passes.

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
| `.body_limit(bytes)` | instead of two megabytes |

- Plain axum: `Module::axum(access, router)`. Its handlers can take a `Visit`; checks of the input, the key, the audit and the description
  are theirs to do.
- To try a route and keep nothing, only of a `post` with a `Tx` that is not `repeatable`:

```rust
async fn tries(visit: Visit, Json(body): Json<Value>) -> Result<()> {
    let served: Arc<roka::web::Served> = visit.context().shared()?;
    let server = served.server().ok_or_else(|| refuse("not_there"))?;
    let one = server.endpoints().iter().find(|e| e.is_post_to("/api/orders"));
    let one = one.ok_or_else(|| refuse("not_there"))?;
    let asked = roka::web::Asked { body: Some(body), ..Default::default() };
    one.tries(&server, visit.caller().clone(), &asked).await
}
```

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

- `check(holds, "code")?` or `Err(refuse("code"))`: 422 with the code. Another status: `Refusal::new(409, "code")`.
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
| the search | `USING gin (roka.letter_pairs(name))`, of several `roka.letter_pairs(coalesce(a, '') \|\| ' ' \|\| coalesce(b, ''))` |

A list of your own by `db.list(&listing, &query)` takes no condition beside: what always holds stands in `visible()`, any other is a filter, or
`db.find_all(rule)` without the pages. A day of a moment is asked by its two ends ([calling](calling.md)).

## Live answers

A route with `.live()` is answered again when a record it opened or listed changes. What it read by SQL of its own: `db.watch(topic)`, and whoever
changes that says `tx.changed(topic)`.

## What other systems send

`App::inbound(Inbound::new("payments", Verify::StandardWebhooks, paid))`, where `paid(tx: Tx, got: Received)` does it in one transaction as the account
chosen for the source; `got.json()` reads the body. `Inbound`, `Verify` and `Received` are of `roka::hooks`.

- `Verify`: `StandardWebhooks`, `BodyHmac`, `Token`, or `Own` for anything else, which gives the id of the message where it is from the source.
- `.needs(&[…])` the permissions its account has to hold; `.about("/order/id")` where the body says which one it is; `.stopped(…)` tells your module
  of one that waits for a person; `.thanks(type, words)` where it wants to hear certain words; `.greets(…)` where it asks first whether the
  address is ours.
- Several modules, one source: each `Inbound::events(name, verify, "type", &["payment.succeeded"], take)`.
