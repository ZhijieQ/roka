# What was deleted

Few records are deleted at all: what others refer to is ended, closed or switched off, and stays. What `tx.delete` takes away goes into the bin, whole and in the same
transaction, and comes back as it was. Its own table has nothing left of it: no list, count or report has to leave it out.

Every kind has this by itself; a module writes nothing for it.

## What goes in

| With the record | How |
| --- | --- |
| its parts, and other rows of tables that go with it by `ON DELETE CASCADE` | found by the foreign keys to an `id` |
| the records that go with it, and what is theirs | `Module::goes_with` |
| its shares, its deadlines, who did which step of it | by themselves |
| rows of no `Resource` that name records of any kind | `Module::along` |
| its files | they stay where they are, and nobody opens them; they are let go once the record is gone from the bin |

- Not in it: what one transaction made and deleted, what goes as an account is closed, what a statement of your own deletes, and what a reset takes away.
- The record is deleted by the operation or the rule it was locked for. That is kept with it, for who may take it back.
- One id lies in it once: made again by the same id and deleted again, it is the later that is there.

A kind of which nothing is to be kept says why at its `impl Resource`, and what is deleted of it is gone for good:

```rust
const NO_BIN: Option<&'static str> = Some("a draft is thrown away, and its words with it");
```

## Taken back

| Address | Who | Does |
| --- | --- | --- |
| `GET /api/bin` | whoever is signed in | what he may take back, the last deleted first; all of it for whoever has `bin.manage`, without the `label` where he would not see the record: its `kind` and `record_id`, the `label` of its kind, `at`, `by`, `may_take_back`. `?kind=order` for one kind, `limit` and `cursor` as of a list. It can be heard live. With `bin.manage` also the `count` of all |
| `POST /api/bin/take-back` | whoever may delete it | puts it back with all that went with it: the same id, number and version |
| `POST /api/bin/take-back/himself` | the same | in a system for trying: by who he is himself, in whichever [seat](develop.md) he sits. What a route deleted `.as_himself()` is taken back so |
| `POST /api/bin/clear` | `bin.manage` | one is gone for good; he shows again that it is he |
| `POST /api/bin/clear-all` | `bin.manage` | all of it, what he does not see too |

- Whether he would see the record is asked by its `visible()` over the record as it was deleted, with his rights of now. Who does not see it is told 404 when he takes it back.
- Whether he may take it back is asked by what it was deleted for: the operation, where it had a name; else the permissions of the rule. Where the rule let one's own
  (`owned()`), or asked for no permission, whoever deleted it may.
- The answer to what put it into the bin has a header `In-Bin: order/0197…`, one after another where there are several, and none above 50 (`order/0197…;himself` where it was deleted by himself in the seat of another): a page offers at once to undo it. The generated
  client tells it to `around.deleted`.
- Nothing is done anew as it comes back: no number is drawn, no notice sent, no hook of a module called. A deadline that is over by then is due at once.
- Its history has a line, `bin.take_back`, by whom and when. Live answers, `GET /api/changes` and webhooks tell of it as of one that was made (`insert`, `order.created`).

It comes back whole or not at all, and what stands in the way is said:

| Status | Code | When |
| --- | --- | --- |
| 409 | `bin_taken` | another has its number by now, or something else of which there may be only one: the `field`, and the `value` where it is a column of its own that is hidden from nobody |
| 409 | `bin_points_to_gone` | what it goes with, or points to, is not there any more: the `field` |
| 409 | `bin_altered` | a migration altered a `table` of it since, and does not say what the old rows are now |
| 422 | `record_is_old` | what it goes with was [put aside](warm.md) meanwhile: that comes back first |

## When a table changes

What lies in the bin follows the migrations as [what is pressed](cold.md) does, by the same means: a column that is added, dropped or renamed needs nothing, and
`SELECT roka.pressed_becomes(…)` says the rest. Where a migration says nothing it runs all the same; what was deleted before cannot come back then. Only who deleted it and who holds
`bin.manage` are told that it is there, and not what it was called.

## Gone for good

- The system never clears it by itself.
- Once an account is closed, his personal data in it is emptied in the same transaction, and does not come back with the record. A record that cannot be brought to the tables of now and may
  name him goes whole. What he is given of himself (`POST /api/me/known`) has what lies here, but for those.
- What is sealed in it is sealed anew with the rest when a key is changed, and a backup has it.
