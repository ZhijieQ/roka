# The interface: routes, refusals, operations

How it is asked from outside, with all codes: [calling](calling.md). What a request brings: once, tried, some fields only, its form: [requests](requests.md). Many of a kind: [lists](lists.md); what comes again as it changes: [live](live.md). What other systems send: [Webhooks](hooks.md); what is asked of them: [outside](outside.md).

## A route

```rust
Module::new("orders").routes([
    list("/api/orders", SIGNED_IN, Listing::<Order>::new().filter(Order::status).sort(Order::placed_at)),
    get("/api/orders/{id}", SIGNED_IN, read),
    operation("/api/orders/{id}", refunding, refund),
])

async fn refund(_: &Tx, order: &mut Order) -> Result<()> {
    order.status = Status::Refunded;
    Ok(())
}
```

- `operation` does an [operation](#what-may-be-done-with-a-record) to the record at the address: it locks it for that, has the function change it, saves it and answers
  with it opened. The rest follows from the operation: its name is the last part of the address (`change` is a `put` of the record) and stands in the audit, `orders.order.refund`;
  its codes are the route's, and who may do it it says: a permission without which nobody may, `may(REFUND)`, is what the address needs, else it is `SIGNED_IN`. What is sent for it is a third argument, `async fn change(tx: &Tx, order: &mut Order, input: Change)`.
- What is not that is a route of its own, that does by hand as much of it as it needs: it answers with something else, asks a form (`.asks`), locks something else first, takes the
  record away or out of his sight:

```rust
delete("/api/orders/{id}", SIGNED_IN, remove),

async fn remove(tx: Tx, Path(id): Path<Id<Order>>) -> Result<()> {
    let order = tx.lock(id, cancelling()).await?;
    tx.delete(&order).await
}
```

- `get`, `post`, `put`, `patch`, `delete`, `list` take an address, who it is for (`PUBLIC`, `SIGNED_IN` or a `Permission`) and what answers.
- `ask` is a `post` that only reads: for what is asked with more than an address holds. It needs no `Idempotency-Key`, and is in the audit only where it is refused.
- What answers takes first what it is: `Reader` (most of what is a `get`), `Report`, `Tx` (never a `get`), or `Visit`, which opens its own
  (`visit.reader()`, `visit.transaction(…)`) for what asks another system in between, and is done twice when it comes twice.
- Another system is asked by `visit.aside(ask()).await`, with no reader or transaction open: meanwhile the place among the requests under way
  is another's, so that a slow one does not keep all others out.
- What goes into a transaction need not be cloned: `let (order, input) = (&order, &input); visit.transaction(|tx| async move { … })`.
- Then what it needs: `Path`, `Query`, `Json`; `ListQuery` for a list of your own by `db.list(&listing, &query)`; `roka::web::Upload` for bytes
  as they come.
- It gives `Json<…>`, or `Created<…>` for 201.
- A route with a permission also has to say over what it is held: by `lock` or `find` with a rule that asks it of the record or of one it names (`along`), or `tx.require(REFUND, place)`; for what is
  in no place `tx.require_everywhere(MANAGE)`, for what hangs on no data `tx.require_anywhere(MANAGE)`. Without it only who holds it over everything passes, and what takes a `Visit` lets nobody else in to begin with: see `.scoped()`.

| Added to a route | Says |
| --- | --- |
| `.named("refund")` | its name in the audit and the description, `orders.refund`; without it made of the method and the address |
| `.repeatable("why")` | done twice without harm: no `Idempotency-Key` needed. Without it no `post` or `patch` with a `Visit` starts, and nothing but a `get` with an `Upload` |
| `.unaudited("why")` | what goes well is not in the audit |
| `.confirmed()` | he has shown in the last ten minutes that it is he; for some of it only: `tx.confirmed()?`. For what he has to mean each time, as money that goes out, not this but `tx.confirmed_for_this().await?` in the handler: what he showed anew in the last two minutes is good for that one transaction, and that he just signed in is not enough; what he showed for a `.confirmed()` route just before is good too, once. Both answer 401 `confirmation_required`, for which the generated client asks him and sends the same again |
| `.before_second_factor()` | also for who has yet to set one up |
| `.shown_once()` | a secret in the answer is not given again |
| `.live()` | a `get` that is answered again when it changes |
| `.asks::<PlaceOrder>()` | what has to be filled in for it is asked at its address with `/form` behind it ([how](requests.md#what-has-to-be-filled-in)) |
| `.for_assistants("when to use it")` | a tool for AI assistants (feature `assistants`); not with `.confirmed()` nor an `Upload`, nor where it asks `tx.confirmed_for_this()`: nobody shows an assistant that it is he |
| `.refuses(&["nothing_ordered"])` | the codes of its own it is refused with: not those any address may answer (`not_allowed`, `input_invalid`, `not_found`, …), nor those of the operation it does to a record (below). Outside of production one that was not said is a 500 that names it |
| `.deprecated("2027-06-01", "/api/orders/{id}")` | it goes on that day, for what is there instead: headers `Sunset` and `Link`, the description says it, and the metric `app.http.deprecated` counts who still asks |
| `.scoped()` | what takes a `Visit` and needs a permission says itself over what (`visit.reader().await?.require(REFUND, place)?`), before it does anything: who holds it in one place is let in. Never asked, its answer is not given |
| `.can_be_tried()` | with the header `try: true` it says what would come of it and leaves nothing behind: 204, or why not. Not where a secret could be guessed by it: no refusal of a try is written down |
| `.body_limit(bytes)` | instead of two megabytes |
| `.always("why")` | done too while the system as a whole [may only be looked at](settings.md#while-it-may-only-be-looked-at) |
| `.at_most(5, SignedDuration::from_hours(1))` | each caller, who is not signed in by his network, so often within any such time; counted in the database, over all instances. Refused or wrongly filled in does not count |

- Plain axum: `Module::axum(access, router)`; with a permission for who holds it over everything, or `Module::axum_scoped(REFUND, router)`
  where its handlers say over what, as with `.scoped()`. They can take a `Visit`; checks of the input, the key and the audit
  are theirs to do; `.describes("GET /files/{id}", json!({…}))` puts what OpenAPI is to say of an address in the description.
  `Module::axum_always(access, router, "why")` as with `.always()`.
- Another route, asked from here for whoever asks, with all its checks:

```rust
let orders = visit.route("POST /api/orders").ok_or_else(|| refuse("not_there"))?;
orders.tries(body).await?;                       // what would come of it; it has to say `.can_be_tried()`
let came = orders.run(body, Some(&key)).await?;  // done, once for the key; `came.body` is what it answers
```

- Several that read, asked for one answer: a handler that takes `InParts` has `parts.part(&endpoint, &asked).await?`, the bytes as that address answers them, for whoever asks,
  found out once; `parts.counts(n)` counts them as his. [GraphQL](graphql.md) is made of it.
- A connection that goes on as another (a WebSocket) is plain axum; `visit.stopping().await` says when the program stops, for it to say goodbye.

## What is sent

A struct with `#[derive(Deserialize, Schema)]`; its limits stand at the field and are in the description too: `#[check(length = 1..=300)]` for a
text, `items` for a list, `range` for a number and for the amount of a `Money`, `format` for a text of a known form. One that says nothing of its
type does not compile. A field that is not known is refused.
Each field that is not right is told in `faults`, with the bound it did not keep: `{"field": "lines.0.quantity", "code": "too_large", "values": {"most": 1000}}`.

To change some fields only, and to say what has to be filled in: [what a request brings](requests.md).

## Refusals

- `check(holds, "code")?` or `Err(refuse("code"))`: 422 with the code. Another status: `Refusal::new(409, "code")`. The route says it: `.refuses(&["code"])`; what another part refuses with stands with it (`roka::files::ATTACHING`).
- What a page needs for its words is told with the code: `check(asked <= left, "over_the_limit").with("left", left)?` answers `"values": {"left": 5}`. The
  route says what it is, `.refuses(&[Code::new("over_the_limit").tells::<i64>("left")])`: one that is missing, or was not said, is a 500 outside of production.
  Whoever is refused reads it: nothing he does not see.
- `.at_field("mobile")` says at which field, `.given(value)` what was there, for who does not see what was sent. They stand on the `Result`: `check(n <= most, "too_many").at_field("quantity").given(most)?`, `return Err(refuse("too_many")).at_field("quantity").given(most);`.
- `both(one, other)?` looks at two fields and tells both, where each says its field (`.at_field`); else the first alone.
- Any other error by `?` is the program's: 500, with what happened in the log only. `.doing(|| …)` says what was being done.

## What may be done with a record

One `Operation` says who may do it and when; the lock asks it, and the opened record tells the page.

```rust
fn refunding() -> Operation<Order> {
    Operation::new("refund", may(REFUND)).needs(Order::status.is(Status::Paid), "order_not_paid")
}
```

- `.when(at_his_store, Code::forbidden("not_your_store"))` is refused with 403, for what is not his whatever its state; a code alone is a 422, not now.
- The name is the last part of the address; `change` for a `put` of the record, `remove` for a `delete`.
- `when`: elsewhere the page does not hear of it. `needs`: it does, with the code of why not yet.
- Several may follow each other: the first that does not hold is told.
- An address that does something to a record of another kind says so, and has its codes by it: `post("/api/orders/{id}/pay", SIGNED_IN, pay).does(paying())`.
- To make one may be an operation too, asked of the record as it would stand there, before it does:

  ```rust
  pub const PLACE: Permission = Permission::new("orders.place", "Place orders").in_places(&[STORE]);

  fn placing() -> Operation<Order> {
      Operation::new("place", may(PLACE)).needs(along_only(Order::store_id, Store::open.is(true)), "store_closed")
  }
  post("/api/orders", SIGNED_IN, place).asks::<PlaceOrder>().does(placing())
  tx.insert_by(&order, placing()).await?;               // in place of tx.require(…) and tx.insert(&order)
  ```

  Its lines are not there yet: a condition that looks at them (`having`) finds none. Who holds the permission over his own only may make what is to be his own, in any
  place, as `may` says of one that is there.
  It is not among `Resource::operations`, which are done with one that is there. Where he may place one a page has from
  `GET /api/me/permissions`; what else is in the way, the `form` of what is sent says by its own `check`.
- What is told with the code follows its condition, and is asked in the same statement: `.tells("total", Order::total)`, a field, `null` to whom does not
  see it whole; or worked out, `.tells("lines", Told::new::<i64, _>(|asked| [format!("(SELECT count(*) FROM shop.order_lines WHERE order_id = {}id)", asked.prefix)]))`,
  of the very type the value has (`5::bigint`). It is in `can` as it is in the refusal, and the route need not say it.
- Who may do it by his own right and in place of somebody else is told why not by the one by which he comes furthest; `others` has why not by the rest,
  where that is something else.
- `only("field", rule)`: a field that is only for some; the lock is asked with `refunding().given(…)`, the fields that were sent.
- `.signed()`: who did it, and when, is kept with the record and told of it, the last time of each step: `Opened` has `"done": [{"name": "approve", "account_id": "…", "at": "…"}]` for
  everybody who sees the record (and `acting_id`, where somebody did it in his place), and code reads the same of many at once by `db.done(&[order.id])`. So its table has no columns for who approved it and when.
  A list does not have it: where one is to be narrowed or ordered by it, it is a field.
- `.undoes(["approve"])`: by this those steps come to nothing, as what goes back to be written anew was approved by nobody: `done` has them no more, and `apart` holds nobody back for them. The history still tells of them.
- `.takes_files(&["application/pdf"])`: files are put to the record by it, of these types ([files](uploads.md)). `can` tells the page which and how large, `"takes": {"types": […], "largest": …}`,
  and the codes for it are the route's.
- Two of them that one person does not both do with the same record are said by `Resource::apart` ([two steps by two people](rights.md#two-steps-by-two-people)).
- `Resource::operations` names them all, and a lock for one it does not name is an error while the system is made; `db.open(id)` gives an `Opened<Order>`: beside the fields of the record
  `"can": [{"name": "cancel"}, {"name": "refund", "code": "order_not_paid"}]`. With a code, and its `values`, it cannot be done yet; what is not named is not for him; `without` names fields that are not.
  An act answers with `tx.open(id)`: that has `by` as well ([by which grant](grants.md#by-which-grant-and-on-which-day)). What may be out of his sight by then: `tx.open_maybe(id)`.
- Each of them has an address, else a page would show a button that leads nowhere: in development the log says so and what to write, `check` refuses it, and in production the program does not start. It is the one of `operation(…)`, any whose last part is its name, or a route that says
  `.does(refunding())`; where only code does it, or a router of your own, the operation says `.unaddressed()`.
