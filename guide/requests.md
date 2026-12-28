# What a request brings: once, tried, some fields only, what has to be filled in

What a route is, and what is sent to it: [interface](interface.md). The headers, for who asks: [calling](calling.md#what-is-sent-with-a-request).

## Once, however often it comes

- What a `Tx` does is done once for each `Idempotency-Key`: the key, the change and the answer are committed together, and the same key again gets the same answer. Nothing to write.
- What a `Visit` does is done each time it comes, so a `post` or `patch` of it has to say why that is no harm: `.repeatable("why")`.
- Who asked may be gone before it is done: what changes something is brought to its end all the same, what only reads stops.
- A request has a minute. What takes longer is a [task](tasks.md), and he is told when it is done.
- A key is kept for a day. What must never be there twice needs a unique constraint of its own.

## Tried, and nothing left behind

`.can_be_tried()` on a route with a `Tx`: with the header `try: true` all is checked and run as it would be, and then taken back. 204, or why not. Another route may
try it for whoever asks, `orders.tries(body).await?` ([a route](interface.md#a-route)), for many rows before the first is done.

## Some fields only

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
- `not_now(PlaceOrder::store_id, store, "store_closed")`: this one of them cannot be chosen now. It is told with the code (`WhyNot::new("full").telling("until", day)`
  tells something along), so that the page shows it with its reason, and sent all the same it is `not_among`. What he may never have is left out of `among` and `one_of`.
- `tx.fits` or `tx.lock_for`, one of both has to be there: without it nothing is done, and it is a 500.
- `#[form(answered_for)]` at a field somebody answers for: money, rights, who is to decide something, what cannot be taken back. The page is told, and chooses nothing there
  beforehand, not even where there is only one to choose. `usual` of such a field is a 500; to change what a record has already, the page begins with the record as it stands.
- `form.given(field)`: what stands in another field so far. The page is told to ask again when it changes.
- A `check(…)?` in it says why it cannot be done now: `can` is false with the code. What the operation needs is told by itself, and fields of
  `only("field", rule)` are not asked of whom they are not for, nor taken from him: `given` need not be said.
- The record is as he sees it where the form is asked, and all of it where it is done: a bound worked out of a field he does not see is kept, and he is not told it.
- What hangs on several fields together, or is another for each row, is a `check` in the code that does it.
