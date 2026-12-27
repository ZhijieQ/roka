# What is older still

What was put aside ([what is old](warm.md)) can be pressed once it is older still: some hundred records with all that is theirs lie together in one block, in the same database, in a fraction of the room.
They are found, opened and listed as ever, by whoever may see them; opening one takes some milliseconds more. Nothing is deleted.

It is off until somebody says otherwise, and presses only what was put aside.

## What may be pressed

```rust
pub const COLD_AFTER: Setting<Option<i64>> =
    Setting::new("orders.cold_after_days", "Days until an order is pressed", || None).least(1).most(36_500).for_all();

Module::new("orders")
    .resource::<Order>()
    .part::<Line>()
    .goes_warm(Order::placed_at, &WARM_AFTER, is_over)
    .goes_cold(Order::placed_at, &COLD_AFTER)
    .may_be_pressed("shop.orders", "reports go no further back than what is put aside")
    .may_be_pressed("shop.order_line", "sums are kept in the order")
```

| Said | Is |
| --- | --- |
| the date | by which its records are mostly looked for: those near each other lie in one block, so that a month is found in a few |
| the setting | after how many days, from the moment that `goes_warm` counts from |
| `may_be_pressed` | table by table, and why nobody counts by what is old in it: a sum, a report, whether there ever was one |

- What is not said stays as it is. Where only the lines are, the order itself stays, and is counted, narrowed and sorted as before.
- No other table may point to rows that go with a record. Rows of the same table may, as an answer to a note does, while both are of one record; a record of which that is not so stays as it is.
- An order may be pressed only where all that goes with it may; and with nothing said, only its files go to their second place.
- Of a record that is pressed a small row stays: its id, its unique columns, when it was done with, and in which block it is. A number stays taken, and a foreign key to it holds.
- **A statement of one's own over such a table does not find what is pressed**, and is not told so. Read by `find`, `parts_of`, a `Listing`: these look into the blocks by themselves.

Roka presses the audit (`audit.cold_after_days`), notices (`notices.cold_after_days`), and what went between the system and others (`hooks.cold_after_days`).

## Who runs it

| Setting | |
| --- | --- |
| `cold.on` | whether anything is pressed; off at first |
| the one of each kind | after how many days; not said is never |

- It is done within `old.hours`, one block to a transaction: read back out of the database, undone and compared cell by cell with what went in, and only then taken away. What does not come out as it went in
  stays as it was, and `GET /api/old` says how many.
- Fewer days: more is pressed. More days: what is pressed stays so.
- `POST /api/old/bring-back` brings back one, as with all that is old.
- From a day on, both ways (`around`), the blocks near it are opened, some eight for one answer: a page may be short, or empty, and its cursor goes on all the same. `query_invalid` where more than 400 of them lie over the one date.
- `POST /api/old/unpack-all`, once `cold.on` is off, takes all out of the blocks again; it is old then, and no more. `POST /api/old/bring-back-all` does that first by itself.

## When a table changes

What is in blocks no migration touches. A block is read as it was written, and becomes what the table is now; within `old.hours` it is written anew so.

| The migration | What is pressed |
| --- | --- |
| adds a column, takes one away, gives one another name | is seen: there is nothing to say. What a constant default put into the rows that were there stands in the pressed ones too |
| gives a column another type, adds one that must have something in it and says no constant, or has an `UPDATE`, `DELETE` or `MERGE` of that table | has to be said in the same file, or it does not run |
| gives the table another name or takes it away; gives another type to a column that no two may have alike, or makes one so that was not | does not run while any of it is pressed: `POST /api/old/unpack-all` first |

```sql
ALTER TABLE shop.orders ALTER total TYPE bigint USING (total * 100)::bigint;
SELECT roka.pressed_becomes('shop.orders', '{"total": "(old.total * 100)::bigint"}');
```

`old` is the row as it was; a column that is not said stays what it was, and `'{}'` says that all do. Before the file is through, the first and the last block of each kind of row are tried by it.

## Whoever leaves, and other keys

- Whoever closes his account is out of what is pressed at once, for everybody who looks. The blocks themselves are written without him by the next rounds, at any hour, and whether or not `cold.on` is; `GET /api/old`
  (`leaving`) and `check` say how many are still to go. A backup from before has him until it is deleted, as always.
- A sealed field is seen in a block as ever (`reveal`). A table that is looked for by one (`Marked`) may not be pressed: nothing in a block is found by its mark, and the program does not start.
- `keys rewrap` writes the blocks anew that have something sealed by another key than the first. Until it is through the old key has to stay.

## In a cheaper place

Where `APP_FILES_COLD` names a second place, blocks go there too, many of a kind in one pack of some 16 MB; in the database stays what is known of each beside it, so that what is asked for is found there and only its
block is fetched. Nothing else changes: it is listed and opened as ever, a little later.

1. A pack is written down in `roka_cold.pack`, written there, and read back whole.
2. Once a backup has it ([`packs_carried`](../crates/roka-core/src/cold/pack.rs)), and it is still there, its blocks are taken out of the database. Without backups that say so nothing goes there: `backup_not_set`.
3. Once a day it is seen whether all are there; and each is read whole every 90 days. Of what is wrong whoever has `old.manage` is told, and `check` says it.

- One that is missing or spoiled is a 503 `old_damaged`, and a place that does not answer, or is not the disk it was, a 503 `old_away`. Neither is ever taken for "not needed": what is written down stays, until a
  backup puts it right (`mend_pack`).
- A pack goes only where the database says that nothing in it is needed, no backup that is kept has it, and that is 90 days ago; at once where something in it is of somebody who left. One that the database does not know is counted by `check`, and left.
- When something in it changes, because somebody left, a key was changed or a table is another, all of it is written again under the same name.
- Where the second place becomes another (`files copy APP_FILES_COLD`, [how](files.md)), the packs go along, and are read from the one before until that is cleared.
- `cold.on` off, and `POST /api/old/unpack-all`, brings everything back out of the packs too.

A backup has to carry the packs beside the database: `packs_kept` says which, `packs_in_copies` which the kept ones have; `unpack_into` puts them into a database that has no second place.

## What a block is

A list of its records, and table by table each column with its values, as JSON, pressed by zstd: whoever has both can read it without this program. Beside it in `roka_cold.block` stand from when to when its
dates are, whom it names, and a digest of what is in it. A block that is broken is a 503 `old_damaged`, and never "there is none".
