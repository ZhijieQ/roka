# Data: kinds, rules, changes

What its fields can hold: [values](values.md). Transactions and migrations: [the database](database.md).

The whole of it in use: `examples/shop/src/orders.rs`. What each call takes stands in its doc comment.

## A kind of record

A table is a struct with `#[derive(Record)]`: the field's name is that of the column, of the audit and of the JSON. One that is a
thing of its own, with an id, implements `Resource` too, and the module says `.resource::<Order>()`.

```rust
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub struct Order {
    pub id: Id<Order>,
    pub customer_id: Id<Account>,
    pub store_id: Id<Store>,
    pub status: Status,
    pub total: Money,
    #[record(personal)]
    pub address: String,
    pub version: i64,
}

impl Resource for Order {
    const NAME: &'static str = "order";
    const TABLE: &'static str = "shop.orders";
    fn visible() -> Rule<Self> { owned().or(may(VIEW)) }
    fn owner() -> Option<OwnerColumn<Self>> { Some(Order::customer_id.into()) }
    fn places() -> Vec<PlaceColumn<Self>> { vec![STORE.in_column(Order::store_id)] }
    fn version() -> Option<Column<Self, i64>> { Some(Order::version) }
}
```

| Part of `Resource` | Says |
| --- | --- |
| `NAME`, `TABLE`, `visible()` | needed; two kinds of one name do not start |
| `owner()` | whose it is: `owned()` and grants over "his own" go by it. With `owned()` in `visible()` the column needs an index that begins with it, and so has a column with `.is_caller()` there: without one it does not start |
| `places()` | which place it belongs to: grants in one place go by it |
| `subject()` | whom it is about, not always the owner: his fields go when he goes |
| `label()` | what it is called where another names it ([below](#records-that-name-others)) |
| `fields_seen()` | `hidden(field, unless)` shows nothing, of an `Option`; `covered(field, unless)` the first letter and dots, of a `String` |
| `version()` | the field that counts the saves, for `If-Match` |
| `operations()`, `history()` | what may be done with one ([interface](interface.md)); who sees what was done |
| `SHAREABLE` | one record can be shared; the module says `.shareable::<Order>()` too |
| `SHOWN_ONLY` | another look at the table of another kind, with fewer fields. Writing one does not compile |

No record is deleted by the system itself, and what `delete` takes away can be taken back ([what was deleted](bin.md)); `const NO_BIN` says why a kind has that not. `Module::goes_warm(Order::placed_at, &WARM_AFTER, || rule)` lets old ones be put aside, where they are only looked at
([what is old](warm.md)).

### Records that name others

A field `store: Ref<Store>` is answered as `{"id": "…", "label": "North"}`, so that no page asks for names by ids. What it is called is said once,
by the kind that is named: `fn label() -> Option<Label<Self>> { Some(Store::name.into()) }`, of two fields `Label::of(Person::number).and(Person::name)`.

- All an answer names, of whatever kinds, costs one trip to the database; an answer that names nothing costs none.
- Who does not see the one that is named (its `visible()`) gets `null`, as where nothing is named: neither the id nor how many name the same.
  A list finds nothing for him by it, the history of the record and the file of a list do not tell it either. He himself is always told: a
  `Ref` to the record that has the id of his account.
- A kind whose id is that of an account, as a person who works here, says so by `impl IsAccount for Person {}`. A field `Id<Person>` then does for
  `owner()`, for `.is_caller()` and for `nobody_holds`; `Id::of(account)` makes one of an account, `.into()` an account of it.
- A label keeps to `fields_seen()` of its kind. A live answer comes again when what is named is called otherwise.
- `store.id` is the `Id<Store>`; `store_id.into()` makes the `Ref`. What is sent in takes an `Id`. In the table, in the audit and in JSON you make
  yourself it is the id alone.
- `check` and the start refuse an answer with a `Ref` to a kind without a label. A list cannot be ordered by one.

## Which ones, and who sees them

One value says which: an id, several ids, or a rule, with an order and a most.

```rust
let latest = db
    .find_all(Order::status.is(Status::Placed).and(Order::store_id.is(store)).sort_down(Order::placed_at).first(20))
    .await?;
```

`.sort(field)` has the smallest first, `.sort_down` the largest; without either they come as they were made. `.first(n)` takes a `u32`, with an order or without.

| Do | One | Many |
| --- | --- | --- |
| open | `find`, `find_maybe`; with what he may do, `open` | `find_all` |
| count | | `count`, `exists` |
| keep it as it is till the end | `hold` | `hold_all` |
| open to change | `lock(which, rule or operation)` | `lock_all` |
| make, save, take away | `insert`, `save`, `delete` | `insert_all`, `save_all`, `delete_all` |
| make, or lock the one there | `insert_or_lock(&it, key, rule)` | `insert_or_lock_all` |

- `find` with a rule that two fit is a mistake (500), unless it has an order.
- `lock` before `save` or `delete`; what this transaction made needs none. What is locked is saved or deleted: `save` writes nothing where nothing is another. Locked only to keep
  others from it, or for the operation to be asked, say `tx.unchanged(&it)?` (`unchanged_all`): forgotten, it is an error while the system is made, for a change that is not saved is
  answered and lost.
- Before `insert`, `tx.require(REFUND, place)`; of a kind that is in no place `tx.require_everywhere(MANAGE)`. What everybody may make in a place:
  `tx.unchecked("why").insert(&it)`; what is his own needs neither.
- Many at once: `tx.lock_all(Order::status.is(Status::Placed).first(500), may(MANAGE)).await?`, change each, `tx.save_all(&mut them)`.
- The key of `insert_or_lock` is the fields that together are of one record only, `(T::store_id, T::product_id)`; they need a
  unique constraint.
- Tables of no `Resource` are read and written by SQL as they are, without `unchecked`: `db.all`, `maybe`, `one` into a struct with
  `#[derive(Record)]`, `db.scalar` for one value, `tx.execute`; values by `$1`. Many rows: `tx.insert_rows(table, &rows)`; `tx.insert_missing(table, &rows)` leaves those there and gives how many
  were new.
- Sums, groups, joins, several kinds in one list: `db.all_visible::<Row>("SELECT … FROM shop.orders WHERE {visible:order} …", &[])`: by the `NAME` of
  the kind, with `{visible:order o}` where its table goes by `o` there. Each kind whose table it names has to have one. It does not cover the fields of
  `fields_seen`.
- A sealed field: `order.phone = Some(tx.seal(Order::phone, order.id, &text)?)` and save it; `tx.reveal(Order::phone, id, rule).await?` gives an
  `Option<String>`, and the audit keeps who looked. One that is `Marked` is found by all of what was sealed, whatever blanks and capitals it is typed
  with: `db.find_sealed(Person::passport, &typed, may(SEE_PASSPORTS))`, for whom the rule lets see it. Until `keys rewrap` is through, an
  old and a new key make two marks of the same: only then does the UNIQUE catch every double.

### Rules

A rule becomes SQL, the same for one, a list, a count and an export.

| Rule, or of a field | Holds |
| --- | --- |
| `owned()` | it is his (`owner()`) |
| `may(VIEW)` | he has the permission over this one: all, his own, its place, or shared with him |
| `may_anywhere(VIEW)` | he has it in some place; not what was shared with him, which is that one record |
| `.is(v)`, `.is_one_of([…])` | equal; an empty field equals nothing |
| `at_least`, `more_than`, `at_most`, `less_than` | compared; only of types that have an order |
| `.is_within(from..to)` | with its beginning, without its end; a day is `day_in(day, &zone)` or `db.day(day)` |
| `.is_caller()` | the field is himself |
| `.is_missing()`, `.is_there()` | empty, filled in |
| `.has_passed()`, `.is_to_come()` | a moment gone by, still to come |
| `along(Order::store_id)` | he sees the record the field points to |
| `through(Order::customer_id)` | he sees some record of the other kind that points here; the field needs an index that begins with it |
| `named_by(Order::customer_id, rule)` | a record of another kind that points here fits the rule, whether he sees that or not; the field needs an index that begins with it |
| `having(rule of a part)` | one of its rows fits |
| `not(rule)`, `anyone()`, `nobody()` | |
| `.or()`, `.and()`, `any([…])`, `all([…])` | put together |

- `along_only` and `through_only` take a rule more, which can only narrow.
- `unshared(rule)`: the same without what holds only because that one record was shared with him by itself.
- For the system (tasks, what is done by the clock) `may` always holds, `owned` and `is_caller` never: a kind a task reads needs a
  `may` in its rule.
- What none of these says, in SQL of your own, `asked.prefix` before each column (within `along` there are two tables) and each value by
  `asked.params`:

```rust
Rule::new(vec![], move |asked| {
    let least = asked.params.add(least);
    format!("{}total > {least}", asked.prefix)
})
```

One that hangs on who asks says it by `asked.me()`, `asked.places(REFUND, STORE)` and `asked.everywhere(REFUND)`: he may be standing in for another, whose right is being
asked, and one statement may ask it for many. `asked.caller()` and `asked.reach(REFUND)` give the same answer to him, but each has to ask for himself: whoever has his
[reminders](notices.md#reminders) open looks again at all of that sort whenever something of it changes.
One that looks something up in another table says by what, `.looks_up("shop.deputy", "by_id")`: `check` then asks for the index.
Write it as `{}account_id = ANY (ARRAY(SELECT for_id FROM shop.deputy WHERE …))`: a subquery behind `in` beside
an `or` has the database go through all there are.

### Past who sees what

`db.unchecked("why")` reads whatever is there: after it the same calls (`find_all`, `count`, `exists`, `parts_of`, `lock_all`,
`insert_or_lock` …), and SQL of your own by `all`, `maybe`, `one`, `scalar`, `execute`. `lock` and
`insert_or_lock` take no rule there. A record locked so is saved as any other, and the reason stands in its line of the audit. SQL sent with the commit: `tx.with_commit(|batch| …)`, over tables of a kind
`tx.unchecked("why").with_commit(…)`. The reason is a text written there, not one put together. Lock another module's records by a
function of that module.

## Rows of a record

Lines of an order: `impl Part for Line` with `TABLE`, `OF` (the column that points to it), `ORDER_BY` and `type Of = Order`; the module says
`.part::<Line>()`, or `.part_of_each::<Line>("lines")` where whoever sees the order sees all of them: then a [question](graphql.md) has them with it.

- Read: `db.parts_of::<Line>(id)`, `db.parts_of_all::<Line>(&ids)`.
- Change: `tx.replace_parts(id, &all_of_them)` writes only what differs; `tx.insert_parts(&more)` adds. The record is locked or new.
- With `const KEY: &'static [&'static str] = &["line_no"]` a row whose key is there already is changed where it is, and what points at it
  by a foreign key stays. Without a key it is taken away and put in anew.
- They go with it by `ON DELETE CASCADE`, written in the migration.

## Records that go with another

A kind of its own that is nothing without the record one of its fields names: `.goes_with(Remark::order_id)` in the module, beside its `.resource::<Remark>()`.

- It goes when that record is deleted or kept no longer, and comes back with it from [the bin](bin.md), in the same transaction, with its files, its shares and what goes with it in turn. The audit has a
  line of each that it is gone, without what it said.
- The field needs an index that begins with it. In a circle, or with a kind there is not: the program does not start.
- Who sees it says its own rule, mostly `along(Remark::order_id)`.
- `cx.kinds.with("order")` gives all that goes with a kind, each with its table and that field, for whoever takes a record elsewhere with all there is of it.
- Rows of no `Resource` that name records of any kind, by its name and the id, go into the bin and come back with them too: `.along(Along { name: "readings", table: "shop.reading",
  kind: "kind", record: "record_id", lets_go: None })`. `lets_go` is for rows that stay while the record is in the bin: the statement that lets them go once it is gone for good.

Kinds that are alike in every column and differ only in which kind they go with may lie in one table: each says `const AMONG: Option<(&'static str, &'static
str)> = Some(("under", "order"))`, the column and what it says of its own, and its `visible()` begins with the same. Past every rule too it is only its own
that it reads and changes, and a row that says something else is not written (500).
