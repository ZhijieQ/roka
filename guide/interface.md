# The interface: routes, answers, lists, live answers, glances

How it is asked from outside, with all codes: [calling](calling.md). What other systems send and what is asked of them: [outside](outside.md).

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
| `.confirmed()` | he has shown in the last ten minutes that it is he; for some of it only: `tx.confirmed()?`. For what he has to mean each time, as money that goes out, not this but `tx.confirmed_for_this().await?` in the handler: what he showed anew in the last two minutes is good for that one transaction, and that he just signed in is not enough; what he showed for a `.confirmed()` route just before is good too, once. Both answer 401 `confirmation_required`, for which the generated client asks him and sends the same again |
| `.before_second_factor()` | also for who has yet to set one up |
| `.shown_once()` | a secret in the answer is not given again |
| `.live()` | a `get` that is answered again when it changes |
| `.asks::<PlaceOrder>()` | what has to be filled in for it is asked at its address with `/form` behind it (below) |
| `.for_assistants("when to use it")` | a tool for AI assistants (feature `assistants`); not with `.confirmed()` nor an `Upload`, nor where it asks `tx.confirmed_for_this()`: nobody shows an assistant that it is he |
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
text, `items` for a list, `range` for a number and for the amount of a `Money`, `format` for a text of a known form. One that says nothing of its
type does not compile. A field that is not known is refused.
Each field that is not right is told in `faults`, with the bound it did not keep: `{"field": "lines.0.quantity", "code": "too_large", "values": {"most": 1000}}`.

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

## What has to be filled in

What a page has to know before it is done, what there is to choose from and how much at most, is said beside what is sent, once: the page asks for it by a
`get` of the address with `/form` behind it ([calling](calling.md)), and what comes is checked by the same.

```rust
#[derive(Serialize, Deserialize, Schema, Fields)]
struct PlaceOrder {
    store_id: Id<Store>,
    #[check(items = 1..=100)]
    lines: Vec<WantedLine>,
    #[check(length = 1..=500)]
    address: String,
}

impl Asks for PlaceOrder {
    type Of = New;                                      // it makes something
    async fn form(form: &mut Form<Self>, _: &New, db: &Reader) -> Result<()> {
        form.among(PlaceOrder::store_id, anyone());
        let Some(store) = form.given(PlaceOrder::store_id) else { … };
        let most = db.setting(&MOST_ITEMS, Some(STORE.at(store))).await?;
        form.each(PlaceOrder::lines, |line| {
            line.among(WantedLine::product_id, Product::store_id.is(store).and(Product::published.is(true)))
                .most(WantedLine::quantity, most)
                .usual(WantedLine::quantity, 1);
        });
        Ok(())
    }
}

post("/api/orders", SIGNED_IN, place).asks::<PlaceOrder>()

async fn place(tx: Tx, Json(input): Json<PlaceOrder>) -> Result<Created<OrderWithLines>> {
    tx.fits(&input).await?;                             // checks what came by the form
    …
}
```

- Of something that is done to a record: `type Of = Order;` and `fn operation() -> Operation<Order> { refunding() }`; `form` is given the order, for bounds such as
  `.most(…, order.total.amount)`, and `let mut order = tx.lock_for(id, &input).await?;` locks it for the operation and checks what came.
- Its fields, their kinds, whether they are needed, their `#[check]`s and the words of a `Choice` follow from the struct. The form adds only what is another
  each time: `among` (records by a rule, and only those he sees), `one_of`, `least`, `most`, `count`, `required`, `not_asked`, `usual`, and `each` for the rows of a list.
- `tx.fits` or `tx.lock_for`, one of both has to be there: without it nothing is done, and it is a 500.
- `form.given(field)`: what stands in another field so far. The page is told to ask again when it changes.
- A `check(…)?` in it says why it cannot be done now: `can` is false with the code. What the operation needs is told by itself, and fields of
  `only("field", rule)` are not asked of whom they are not for, nor taken from him: `given` need not be said.
- The record is as he sees it where the form is asked, and all of it where it is done: a bound worked out of a field he does not see is kept, and he is not told it.
- What hangs on several fields together, or is another for each row, is a `check` in the code that does it.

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
- `.takes_files(&["application/pdf"])`: files are put to the record by it, of these types ([files](files.md)). `can` tells the page which and how large, `"takes": {"types": […], "largest": …}`,
  and the codes for it are the route's.
- Two of them that one person does not both do with the same record are said by `Resource::apart` ([two steps by two people](rights.md#two-steps-by-two-people)).
- `Resource::operations` names them all, and a lock for one it does not name is an error while the system is made; `db.open(id)` gives an `Opened<Order>`: beside the fields of the record
  `"can": [{"name": "cancel"}, {"name": "refund", "code": "order_not_paid"}]`. With a code, and its `values`, it cannot be done yet; what is not named is not for him; `without` names fields that are not.
  An act answers with `tx.open(id)`: that has `by` as well ([by which grant](rights.md#by-which-grant-and-on-which-day)). What may be out of his sight by then: `tx.open_maybe(id)`.
- Each of them has an address, else a page would show a button that leads nowhere: in development the log says so and what to write, `check` refuses it, and in production the program does not start. It is the one of `operation(…)`, any whose last part is its name, or a route that says
  `.does(refunding())`; where only code does it, or a router of your own, the operation says `.unaddressed()`.

## Lists

`Listing::<Order>::new()` with `.filter(field)`, `.filter_part(Line::product)` (a field of its rows), `.sort(field)`, `.search(field)`, and
`.search_also(|typed| …)` where people say it another way than it is kept. Each needs an index, which `check` asks for:

| For | Index |
| --- | --- |
| a filter or an order | the field, then `id`; money by its currency first |
| `.sort_by([Order::status.up(), Order::placed_at.down()])`, asked by `sort=status,-placed_at` or all of it the other way | `(status, placed_at DESC, id DESC)`: the `id` as the last |
| the search | `USING gin (roka.letter_pairs(name))`, of several `roka.letter_pairs(coalesce(a, '') \|\| ' ' \|\| coalesce(b, ''))` |

It gives the fields of its own table, and names what else belongs there by its id: the page asks for those once for all it shows (`GET /api/products?id=…,…`), each list by its own rule, so nobody
is told a name by a list he would not be told by its own.

`.can(["approve", "pay"])` lets it be asked for those he can do one of these with now, by the names of the `Operation`s of the kind: `can=approve,pay`. It is the operation itself that is
asked, who, `when` and `needs`: what is on such a list he can do, and what he can do is on it. It is for "what waits for me"; what the operations look at needs an index, which `check` asks for.
By the same names a row may say what he can do with it, for buttons in the list: with `tells=can` each has its `can` as an opened record does. That is one statement more for the page,
over its rows alone; who does not ask for it pays nothing.

`.view("waiting", rule, [Order::placed_at.up()])` gives some of the list a name: `view=waiting`. What "waiting", "late", "mine" are, and in which order they come, is then written here
once, not in each page. The rule is one as in `visible()`, and narrows what he sees; the order is `[]` for the newest first, and gives way to a `sort` that is asked for. It goes with every
filter, the search, `can`, every way of reading on and the file. One view at a time; a name the list does not have is a 400, never all of it. Each needs an index, which `check` asks for:

| The rule | Index |
| --- | --- |
| holds a field to one value (`Order::status.is(Status::Placed)`, `owned()`) | that field, then the order: `(status, placed_at, id)`. By `(placed_at, id)` alone the oldest that wait are found behind all that are done |
| looks at others only (`Order::paid_at.has_passed()`) | one of them; and one for the order |
| looks at records that name it (`named_by(…)`, `having(…)`) | one of what it asks of those |
| is SQL of your own (`Rule::new`) | what it says with `.looks_up(table, column)`; without that it is refused as the list is made |

A view may look at a `hidden` field of its kind: those of which one does not see it are not in it for him ([rights](rights.md#fields-only-some-see)). What it asks of records of another
kind it asks as you wrote it, whether he sees those or not. One that moves with the clock (`has_passed`) is asked anew at least every five minutes by who has it open live.

`.group(Order::customer_id)` lets it be asked in groups, `group=customer_id&each=5`: the group with the newest order first, of each the first five and how many there are, all of it of what he
sees. The field is one of the filters, no moment, amount or quantity; the index is `(customer_id, id)`, also where it is one of a few words. What stands in a field he does not see, or
names one he does not see, is in the group without a value. What was put aside as old is in none.

`.exported("orders", 10_000)` gives all of it as a file (CSV) to who asks for `text/csv`, up to so many rows: every column of the table the
caller sees, moments by his clock, amounts in whole units, a `Ref` by its label; the audit keeps who took it. What has to be told in other words, or has more rows,
is a route with a `Report` or a task.

A list of your own by `db.list(&listing, &query)` takes no condition beside: what always holds stands in `visible()`, any other is a filter, or
`db.find_all(rule)` without the pages. A day of a moment is asked by its two ends ([calling](calling.md)).

## Live answers

A route with `.live()` is answered again when a record it opened or listed changes. What it read by SQL of its own: `db.watch(topic)`, and whoever
changes that says `tx.changed(topic)`. A topic is a kind of record or one of them, a place, or a name of the module's own, told once by `Module::topics(&["ticks"])`; another
name is an error. A route with `.live()` takes a `Reader`: a `Visit` does not start. Forgotten is told where the SQL is over the table of a kind (`unchecked`), or where nothing at
all is watched; a table of no kind read beside something that is watched is not, so watch it. An answer put together of several things, of
which only what has changed is to be worked out again, is made of glances.

## Glances

What a page shows of many things at once: how many wait, the five that are due first. A module says each once, by a name with whose it is before a point:

```rust
Module::new("orders")
    .glance(Glance::count("orders.unpaid", SIGNED_IN, listing(), "view=unpaid"))
    .glance(Glance::first("orders.oldest", VIEW, listing(), "view=unpaid", 5))
    .glance(Glance::new("orders.taken", VIEW, async |db: Reader| { … }))
```

| Made by | Its value |
| --- | --- |
| `Glance::count(name, who, listing, asked)` | `{"total": 12, "total_is_capped": false}`: how many of the list he sees, counted to 10000 |
| `Glance::first(name, who, listing, asked, 5)` | `{"data": […], "more": true}`: the first of it, 200 at most |
| `Glance::new(name, who, async fn(Reader) -> Result<T>)` | `T`, for a sum or something of several kinds. It says over what its permission is held as any route does, and `db.watch(topic)` for what it reads by SQL of its own |

`asked` is written as behind the address of the list (`view=…&store_id=…&sort=…&can=…`), without the pages; best by a view, so that the number and the list one goes on to are the
same rule. A name the list does not have stops the program as it is put together; two glances of one name, or one whose list lacks an index, do not start.

`GET /api/glances?names=…,…` answers with those asked for, 50 at most, also live. It is there as soon as there is one glance. Each has `value` and `code`, one of them null:

```json
{"glances": {"orders.unpaid": {"value": {"total": 12, "total_is_capped": false}, "code": null}, "orders.oldest": {"value": null, "code": "not_allowed"}}}
```

| Code | When |
| --- | --- |
| `not_allowed` | he has not the permission, or what it opens is not for him (its handler refused with 401, 403 or 404). Nothing is told of why |
| `took_too_long` | not worked out within two seconds, or the database was too busy; it may be the next time |
| `failed` | anything else that went wrong: the log says it, with the name |
| `unknown` | there is no such glance: a page older or newer than the program |

One without a value leaves the others. Each reads in a transaction of its own, the number and the first of a list in one trip, several beside each other. So that slow ones do not keep the connections from
all other requests, no more than a third of `APP_DB_MAX_CONNS` works on glances at once, and no more than half of that on the same one, one at least each; what is not done in time is
ended in the database too. With fewer than six connections glances are worked out one after the other: give a page with many of them more. `app.glances.duration` counts them by name and outcome.

Live, a glance is worked out again when what it hangs on has changed, and the others stay as they were; all of them when what he may do is another, and every five minutes, which is how late one may be that
moves with the clock alone (`has_passed`). One that came to nothing is tried again after half a minute, or as soon as what it read has changed.
