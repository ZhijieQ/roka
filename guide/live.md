# Pages that are open: live answers, glances

What a route is: [interface](interface.md).

## Live answers

A route with `.live()` is answered again when a record it opened or listed changes, when any record changes of a kind whose table is written in its own SQL,
and of one that a rule of his looks at (`through`, `along`, a `Rule::new` that reads another table): what he sees may be another though nothing was done to it.
`db.watch(topic)` is for the rest: `db.watch(id)` to go by that one of the kind and by no other, for what a function or a view of the database reads, and for a table of no
kind; whoever changes that says `tx.changed(topic)`. An answer that watches a name of the module's own goes by that name instead of by the kinds in its SQL. A topic is a kind of record or one of them, a place, or a name of the module's own, told once by `Module::topics(&["ticks"])`; another
name is an error. A route with `.live()` takes a `Reader`: a `Visit` does not start. It is an error where there is SQL and nothing at
all is watched; a table of no kind read beside something that is watched is not, so watch it. An answer put together of several things, of
which only what has changed is to be worked out again, is made of glances. One that is another by the clock alone says until when it holds, `db.holds_until(at)`,
and is asked again then.

Before each answer who asks is recognised and judged as with a new request, and at once where what he may do is another, his session is ended, his account is shut
or his time is over: then the answer ends with why, in every instance.

A page hears all of them over one WebSocket, `/api/live`, which is there by itself; a program that wants one sends `Accept: text/event-stream` ([calling](calling.md#many-live-answers-over-one-line)).

Who else has the same record open is there for every kind that is registered, with nothing to write ([calling](calling.md#who-else-has-it-open)).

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

Roka has some of its own, for a desktop or a bar at the side to say that somebody has to look:

| Name | For who holds | Its value |
| --- | --- | --- |
| `tasks.unwell` | `tasks.manage` | `stopped`, what waits for a person, and `failing`, what is tried again and has not gone well for half an hour |
| `watch.wrong` | `watch.look_after` | what is wrong now, by the [watch](watch.md) |
| `hooks.stuck` | `hooks.manage` | how many messages of others wait for a person, by where they came from |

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
