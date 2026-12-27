# What is old

The system deletes no data by itself. What has been done with for long can be put aside: into a table beside its own, in the same database, `roka_warm."shop.orders"` beside
`shop.orders`. The table people work with stays small, and so do its indexes, the lists read from it, and what a backup of every day has to take. What was put aside is found and
opened as ever, by whoever may see it, and only looked at; it is worked with again once it is brought back.

It is off until somebody says otherwise, and then there is no table more.

## Of what kinds

```rust
pub const WARM_AFTER: Setting<Option<i64>> =
    Setting::new("orders.warm_after_days", "Days until an order is put aside", || None).least(1).most(36_500).for_all();

Module::new("orders")
    .resource::<Order>()
    .setting(&WARM_AFTER)
    .goes_warm(Order::placed_at, &WARM_AFTER, || not(Order::status.is(Status::Placed)))
```

| Said | Is |
| --- | --- |
| the field | the moment from which it counts; a record where it is empty is not done with |
| the setting | after how many days; `None` for never. It is `.for_all()` |
| the rule | which of them may go. Those with a deadline that runs, and those somebody is still reminded of, stay anyway |

- A record goes with its parts and with what goes with it (`Module::goes_with`), and comes back with them.
- One that something else points to stays, and keeps back no other; it goes once that has gone. Where a table that is no part and goes with nothing points to it, it never does:
  `GET /api/old` says which table, and how many are held.
- The migration has an index that begins with the field, or the program does not start; and `migrate` runs again when the kinds, or what goes with them, are others than before.
- What is always in use, an account, a product, is never done with: say nothing of it.
- `Module::warm(GoesWarm::rows(("kind", "schema.table"), "at", &WARM_AFTER, "sql"))` is the same for a table of no `Resource`, with an `id`.

Roka does so with the audit (`audit.warm_after_days`), what people were told and have read (`notices.warm_after_days`), and what went between the system and others and came to its end
(`hooks.warm_after_days`).

## What the code sees

| Where | What is old |
| --- | --- |
| `db.find`, `db.open`, `parts_of`, names of records | there, as any other; opened, it has `old`: `since`, and `may_bring_back` |
| `can` of an opened record | what could be done to it, each with `record_is_old` |
| `tx.lock`, `save`, `delete`, `attach`, a part or a record put under it | 422 `record_is_old` |
| a new record that names it, by a foreign key | 422 `reference_unknown` |
| a `Listing` | by the time that is asked for: where a date narrows it, what is old is there too, and else it is left out and `old` of the answer says that there is some ([calling](calling.md)). What is named by its id, or searched for by the whole of its number, is always there. From a day on, both ways (`around`), what is old stands among the rest in its place |
| a statement of one's own that reads | there: sums and reports go on being right, and nothing has to be written for it |
| a statement of one's own that changes | the program's mistake (500), and nothing of it is done; with `hot_side("shop.orders")` in place of the table it leaves the old alone |
| `tx.unchecked("why").empties(account, "shop.remark", "by_id = $1", &[("words", "''")])`, `.removes(account, table, is)` | takes somebody who goes out of a table, out of what is old and what is pressed too: only where `#[record(personal)]` does not reach it |

`roka::core::hot_side(table)` is the one way to say "without what is old", so that whoever wants to know what leaves it out finds all of it by that name.

A unique constraint holds for both sides together: a number that an old order has is taken.

## Who runs it

| Setting | |
| --- | --- |
| `warm.on` | whether anything is put aside; off at first |
| `old.hours` | between which hours, such as 01:00 to 05:00; the same twice is all day |
| `old.database_most` | how many GB the database may become, where the program does not see its disk |
| the one of each kind | after how many days |

- Where one of them is missing, or there is less room than twice what is to be moved, nothing is: `GET /api/old` and the command `check` say what is lacking. `APP_DATABASE_DISK` names a folder on the disk
  of the database, where the program can look how much room there is.
- All can be changed at any time. Fewer days: more goes. More days: what is not old enough any more comes back by itself. `GET /api/old/would?setting=…&value=…` says how many before it is saved.
- Off, all stays where it is and is looked at as before; nothing more goes. `POST /api/old/bring-back-all` brings all of it back, and then the tables beside are gone.
- `POST /api/old/bring-back` with `kind` and `id` brings back one, with what it points to; its days are counted anew from then.
- `old.manage` is the permission for these; it holds for everything or not at all.

Two hundred at most are moved in one transaction: locked, looked at once more, written there, compared column by column, and only then taken away here. Broken off at any point, all of them are where they were. It is
one function of the database that does it, and the login of the running program can do nothing else to what is old.

What was moved leaves its room to the table it was in, and the disk has none more for it.

## Its files

They stay where all are, unless `APP_FILES_COLD` names a second place, said as `APP_FILES` is: a cheaper disk, or a bucket. Then they go there once their record is so old that it would be pressed
([what is older still](cold.md)), where it is registered for that, and come back once it is brought back. One goes at a time: written
there, read again whole and compared, and taken away here only a round later, once it is still there. They are given to people as ever, from where they are. Where the second place does not answer, or is not the disk it was,
nothing is moved, and those that are there are a 503 `file_away` until it is back; `GET /api/old` says so. What is pressed goes to the same place, [in packs](cold.md#in-a-cheaper-place).

## Migrations

- What a migration says of a table counts for both: a column more, another name, a check, rows that are changed. Say nothing of the table beside.
- Indexes, unique constraints and foreign keys of it are made like those of the first when `migrate` is at its end.
- A table is dropped with cascade, and what is old of it with it; without, the migration stops.
