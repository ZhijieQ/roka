# Several instances: telling that something changed, what is kept for a while, one after another

## Telling that something changed

`insert`, `save`, `delete` tell it. After SQL of your own: `tx.changed(topic)`. Something small in this process after the commit, that may be lost: `tx.after_commit(…)`.

## What counts from the next request on

Each instance has in its memory what is set, the working days that were filled in, which place is within which, what a role lets one do, and
what the system as a whole may be used for. What is altered of it counts from the next request on, in every instance, whether the word above
has reached it or not: each has a mark in the database that becomes another in the same transaction, and a request reads the marks in the
statement that says who asks, before anything is answered from memory. There is nothing to do for it but to say `tx.places_moved()` after
SQL of your own that moved places, and `tx.changed(Topic::new(BOUNDS_CHANGED))` where the system has a `Bounds`. What is altered with SQL beside the program counts after five minutes
at the latest, but for the roles and who holds what: the database has the mark of those become another by itself. A migration that moves places says `SELECT roka.places_moved()`.

`db.trees().await?` is which place is within which: `within("site", id)`, `above(SITE.at(id))`; in a transaction with what it moved itself. What a `Bounds` found
and shows on a page of its own it finds by `db.mark_of(Memory::Bounds).await?`, the mark this request goes by.

## Kept for a while

What is kept like this is old for a moment in the other instances, and for five minutes where one was killed right after a commit. What has to
be as it is now is read from the database.

```rust
struct Published;
impl Cached for Published { type Value = i64; const NAME: &'static str = "stores.published"; }

let n = db.cached::<Published, _, _>(&store.to_string(), || async { … }).await?;
tx.forget::<Published>(&store.to_string())?;      // with every change; "" forgets all of it
```

`MOST` is how many are kept, `SHARED_FOR` keeps them in the service beside the instances too. Put into the key whatever the value depends on: language, store, currency.

## One after another

A new version comes, or other settings, and nobody notices: begin a new instance, wait until its `/readyz` answers, then tell an old one to hand over with `SIGUSR1`.
It says that it is not ready, takes no more tasks and answers for `APP_DRAIN` more; then it finishes the requests and the tasks it has in hand, however long they
take, and ends. `SIGTERM` is the other way to stop: what is not done 20 seconds after `APP_DRAIN` is left, and another instance begins that again. With programs beside it there are 15 seconds more, for them to end, and with a collector up to 5 more for the [last traces](traces.md#logs-traces-and-metrics).

- Whether the old program can work beside the new one says the old one itself, asked on the new tables: [`fits`](database.md#before-a-version-comes-and-before-one-goes-back).
- A page that was open before asks for parts of the version it came from. Keep the `assets/` of the versions before in a folder each, and say where in `APP_WEB_OTHERS`.
- A proxy may send a request once more where it did not reach an instance. Where it did, and no answer came, only a `GET`, or a request with an `Idempotency-Key`: such a one is done once however often it
  comes.

## What each machine does

Every machine runs the same whole program. `APP_DOES` is what it begins with; from then on whoever holds `machines.manage` sees all of them at `GET /api/machines` and alters each at once, without a restart
(`POST /api/machines/{name}/does`; `…/usual` for what it began with): whether it takes requests, whether it does the rounds, how many tasks of each lane and of each kind, how many of each
[program beside it](beside.md) (`GET /api/programs` tells how each runs). What is altered belongs to the name of the machine, `APP_MACHINE`, else the name of the host: where that is another after each start, set it.

- `APP_DOES` says what a machine begins with, what is altered counts over it: that one thing, for that name, through restarts, new versions and another `APP_DOES`, until it is altered back or the name was not
  seen for thirty days.
- An instance that takes over goes by the name of the one before. Before instances are changed, `machines <name>=<APP_DOES>… --without <name>…` writes as JSON which of these are there, what is altered of them,
  and whether requests or rounds would be left to nobody. `serve --tried` shows whether a new version stands: it answers, does nothing by itself, and is not among the machines.
- The last machine that takes requests, and the last that does the rounds, cannot be taken off it: `last_for_requests`, `last_for_rounds`.
- One that is taken off requests says `requests_off` at `/readyz`, for the proxy to send none; what comes all the same is answered.
- What is under way is finished; what is not begun is taken by another.
- One that is not heard of for 30 seconds is `gone`.

Tried until now with several instances on one machine, not on two.
