# Between modules and instances, and what is kept for a while

## Between modules

What a lower module cannot know it asks, or tells. It defines the type:

```rust
pub struct Ordered { pub product: Id<Product> }
impl Question for Ordered { type Answer = bool; const NAME: &'static str = "products.ordered"; }
```

- To ask: `.asks::<Ordered>()` on its module and `db.ask(Ordered { product }).await?`; the other module `.answers(ordered)`, an
  `async fn(Reader, Arc<Ordered>) -> Result<bool>`. What no module answers does not start; what goes on without says `.asks_maybe::<Ordered>()`, and
  `db.ask_maybe(…).await?` is none then.
- To tell: a `Happening`, `.tells::<Received>()`, `tx.tell(Received { … }).await?`; the others `.hears(received)`, an `async fn(Tx, Arc<Received>) -> Result<()>`.
- Whoever hears it may do what has the same told of another record, which holds back a third: then `fn about(&self) -> Option<Uuid> { Some(self.order.uuid()) }` of the `Happening`
  says of which it is told. Told again of one it is still being told of, or without `about` told within itself at all, it is refused as a mistake that names the way, and so is
  what goes on more than sixteen deep: that is a task for each.
  An error of theirs undoes all; the codes they refuse with they say on their module: `.hears(received).refuses(&["store_counting"])`.

## The moment something holds

What goes on by itself as soon as a condition holds of a record, whatever made it so: said once, and not behind each thing that may make it so.

```rust
Module::new("stock").whenever(
    Whenever::new("stock.send_paid", Order::status.is(Status::Paid), |tx: Tx, order: Order| async move { send(&tx, order.id).await })
        .or_else(|tx: Tx, mut order: Order, no: Refusal| async move {
            order.stuck = Some(no.code);
            tx.save(&mut order).await
        }),
)
```

- It is done in the transaction that made it hold, before that is committed, with the record locked: both or neither. It is done as whoever called, asks for no right of
  his, and the audit names it.
- The module of the record need not know: this is how one that knows nothing of others hands on what it has brought about.
- Where it refuses, all is refused so and nothing has changed: `.refuses(&["nothing_there"])` says the codes, which then stand in the description of the interface. With `.or_else(…)` only what it did itself is undone, what made the condition hold stays, and this puts the refusal
  where a person sees it.
- It is done where the condition did not hold before the transaction and does at its end; one that holds already is left alone. What it does may make another condition hold, which goes on
  in the same transaction.
- The condition may ask for rows of the record (`having`). Where it asks for records of another kind that name this one, `.by(Order::customer_id)` says so: of two orders of a customer at once the
  second sees the first. It asks nothing of who calls or of the clock: what comes with time is a deadline.
- What a statement of your own writes (`execute`) is not noticed.

## Telling that something changed

`insert`, `save`, `delete` tell it. After SQL of your own: `tx.changed(topic)`. Something small in this process after the commit, that may be lost: `tx.after_commit(…)`.

## Kept for a while

```rust
struct Published;
impl Cached for Published { type Value = i64; const NAME: &'static str = "stores.published"; }

let n = db.cached::<Published, _, _>(&store.to_string(), || async { … }).await?;
tx.forget::<Published>(&store.to_string())?;      // with every change; "" forgets all of it
```

`MOST` is how many are kept, `SHARED_FOR` keeps them in the service beside the instances too. Put into the key whatever the value depends on: language, store, currency.
