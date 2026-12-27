# Data: kinds, fields, rules, changes, migrations

The whole of it in use: `examples/shop/src/orders.rs`. What each call takes stands in its doc comment.

## Requests and transactions

A handler takes `Tx` when it changes something, `Reader` when it only looks, `Report` when it is a report or an export: that one reads
the copy of the database where there is one. `Ok` commits, an error takes everything back; there is no begin or commit to write.
A `Tx` does all a `Reader` does.

- The handler may run up to three times (two transactions stopped each other): leave no trace outside the transaction.
- Call no other system in it: `tx.enqueue(task)` ([tasks](tasks.md)).
- `tx.now()` and `tx.new_id()` give the moment and new ids: take neither from the machine.
- Nothing to lock, and yet one after another (count his loans, then add one): `tx.one_at_a_time(&format!("loans of {account}")).await?`
  before counting. Where two want the same thing (a room at an hour), lock the thing and then look whether it is free: the second waits, and
  finds what the first made. That is an operation of the room, `POST /api/rooms/{id}/book`.
- `.if_exists("code")` after an insert names the refusal of a unique constraint, a 409; `.if_missing("code")` after a find turns 404 into
  422 with that code.
- In a task, long counting reads the copy by `job.report()`.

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

No record is deleted by the system itself. `Module::goes_warm(Order::placed_at, &WARM_AFTER, || rule)` lets old ones be put aside, where they are only looked at
([what is old](warm.md)).

### Fields

| What | Type | Column |
| --- | --- | --- |
| text, yes or no | `String`, `bool` | text, boolean |
| whole numbers | `i16`, `i32`, `i64` | smallint, integer, bigint |
| nearly exact | `f32`, `f64` | real, double precision |
| money | `Money` | two: `x` bigint, `x_currency` text |
| exact, with a point | `Decimal` | numeric |
| amount with a unit | `Quantity` | two: `x` numeric, `x_unit` text |
| day, time of day, moment | `Date`, `Time`, `Timestamp` | date, time, timestamptz |
| day and time without a zone | `jiff::civil::DateTime` | timestamp |
| a record | `Id<Store>`; `Ref<Store>` to be answered with what it is called | uuid |
| an account | `Id<Account>` | uuid, which may say `REFERENCES roka_accounts.account`: an account that is closed stays there as a row |
| a file of its own | `Id<File>` | uuid, without a foreign key: Roka looks whether it is there and whose it is, and moves and clears it with its record |
| one of several | an enum with `#[derive(Choice)]` | text with a CHECK |
| sealed | `Option<Sealed>` | bytea, may be null |
| sealed, found by all of it | `Option<Marked>` | two of bytea: `x`, and `x_mark`, which may be UNIQUE |
| several texts, several ids | `Vec<String>`, `Vec<Uuid>` | text[], uuid[] |
| of no fixed shape | `serde_json::Value` | jsonb |
| bytes, an address of the network | `Vec<u8>`, `IpAddr` | bytea, inet |
| may be empty | `Option` of any of them | may be null |

- `#[record(secret)]`: the audit says only that it changed. `#[record(personal)]`: goes with the one `subject()` names; only on an
  `Option` or a `String`. It is emptied then: no CHECK that a text has a letter.
- A field is called as its column is. One that would be a word of SQL (`limit`, `order`, `end`) does not compile: it would have to be quoted in every statement anybody writes.
- No serde renaming of a field, and in a `Resource` no `skip` or `with`: neither compiles, for changes are told from the JSON.
- A type of your own that one column holds can be a field. It says as what it is kept, one of the types above; what is read is made by `try_from`, so what may not
  be in it cannot come out of the table either. `ordered` where more of one is more of the other: then rules say `at_least`, and a filter `from..to`.

```rust
/// A share of a whole: 0.25.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Single)]
#[serde(try_from = "Decimal", into = "Decimal")]
#[single(as = Decimal, ordered)]
pub struct Share(Decimal);

impl From<Share> for Decimal { fn from(share: Share) -> Self { share.0 } }
impl TryFrom<Decimal> for Share {
    type Error = &'static str;
    fn try_from(n: Decimal) -> Result<Self, Self::Error> {
        if n < Decimal::ZERO || n > Decimal::from(1) { return Err("a share is from 0 to 1"); }
        Ok(Self(n))
    }
}
impl Schema for Share { fn schema() -> Value { Decimal::schema() } }
```

- Of a `Decimal` `a + b`, `a - b`, `-a`, `+=`, `-=`, `.iter().sum()` and `max()` are exact; what would have more than 28 digits panics, as an integer does that grows too
  large: a 500, and nothing is kept. A product and a quotient say how many decimals they keep, the half away from zero: `a.times(b, 2)`, `a.over(b, 4)`, none over zero.
- `sum()` of a bigint is numeric in PostgreSQL: write `sum(x)::bigint` to read an `i64`.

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
| `may_anywhere(VIEW)` | he has it in some place |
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

One that hangs on a permission asks `asked.reach(REFUND)` for it, and not the caller: he may be standing in for another, whose right is being asked.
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
`.part::<Line>()`.

- Read: `db.parts_of::<Line>(id)`, `db.parts_of_all::<Line>(&ids)`.
- Change: `tx.replace_parts(id, &all_of_them)` writes only what differs; `tx.insert_parts(&more)` adds. The record is locked or new.
- With `const KEY: &'static [&'static str] = &["line_no"]` a row whose key is there already is changed where it is, and what points at it
  by a foreign key stays. Without a key it is taken away and put in anew.
- They go with it by `ON DELETE CASCADE`, written in the migration.

## Records that go with another

A kind of its own that is nothing without the record one of its fields names: `.goes_with(Remark::order_id)` in the module, beside its `.resource::<Remark>()`.

- It goes when that record is deleted or kept no longer, in the same transaction, with its files, its shares and what goes with it in turn. The audit has a
  line of each that it is gone, without what it said.
- The field needs an index that begins with it. In a circle, or with a kind there is not: the program does not start.
- Who sees it says its own rule, mostly `along(Remark::order_id)`.
- `cx.kinds.with("order")` gives all that goes with a kind, each with its table and that field, for whoever takes a record elsewhere with all there is of it.
- Rows of no `Resource` that name records of any kind, by its name and the id: `.along(Along { name: "readings", sql: "DELETE FROM shop.reading WHERE kind = $1 AND
  record_id = ANY ($2)" })`.

Kinds that are alike in every column and differ only in which kind they go with may lie in one table: each says `const AMONG: Option<(&'static str, &'static
str)> = Some(("under", "order"))`, the column and what it says of its own, and its `visible()` begins with the same. Past every rule too it is only its own
that it reads and changes, and a row that says something else is not written (500).

## Ids, days, numbers

- What day it is: `tx.today()`, by the clock of the system (`APP_TIME_ZONE`); by that of a place the day of `tx.calendar(Some(STORE.at(id))).await?.there(tx.now())`.
- Those made after a moment: compare the id with `roka_values::least(moment)`.
- A number that may skip: `CREATE SEQUENCE` in a migration, `tx.sequence_number("shop.order_number").await?`.
- One without gaps: `tx.gapless_number(order.id, Order::number, "shop.invoice", "2026")?` fills the field when the transaction
  commits. The last part is the range it counts in, `""` for one range. Only for a record made here, once for a field.
- One without gaps that is needed at once: `let n = tx.gapless_number_now("shop.invoice", "2026").await?`, then `invoice.number = Some(n)` and `save`. Whoever
  numbers in the same range waits until this transaction ends: take it last, with nothing after it but writing. Never leave it unwritten.
- In a migration: `SELECT roka.numbering_start('shop.invoice', '2026', last)` goes on after a number counted before;
  `roka.numbering_last('shop.invoice')` gives how far one without gaps is, to `setval` a sequence.

## Money and amounts

- A currency is one there is (ISO 4217): `"ZZZ"` is refused. How much is let in is said at the field, of the amount: `#[check(range = 0..=1_000_000)]`.
- `Money::new(1250, "EUR")`; `add`, `sub`, `Money::sum`, `over` refuse two currencies; `times(num, den)` for a share or a rate, `by(&decimal)` for a
  weight, `split(&weights)` never loses a cent, `rounded(step)`, `converted(&rate, "USD")` with `Rate` read from text; `text()` is 12.50.
- `Quantity::new(amount, "kg")` refuses two units the same way; `times(&many, places)`, `is_whole()`. `Units::new(&[Same { this, is }])` is a table of units,
  refused where two of them disagree; `units.turn(&quantity, "case", 0, Rounding::Up)` turns by it, rounding once, at the end (`Rounding::Nearest`,
  `Rounding::Up`, `Rounding::Down`).
- A setting for each currency is a `Setting<Each>`, read by `tx.setting_in(…)` ([settings](settings.md)).

## Migrations

The command `tables <kind>` prints the tables of a kind as a migration would make them, with the CHECK of each `Choice`, the key and the
indexes its lists and rules ask for: fill in what the ids refer to, and the limits. `check`, and the start, compare tables and records and
say all that does not fit at once (`shop.orders.paid_at may not be empty, the field may`); nothing changes a table but a migration.

`migrations/` in each module, files by name, taken in by `roka::migrations!`; `App::migrations` in the order they need each other. Named by the time they
are written, in UTC (`20260114093000_paid.sql`, `date -u +%Y%m%d%H%M%S`), two people who write at once do not take the same number. `migrate` runs each that a database
has not run yet, in the order of the names: one that comes in late with an earlier name runs after the later one where that has run, and before it in a new database. So
what is not installed anywhere takes the time of now when it is put to files with later names. What cannot
run in a transaction stands alone in a file whose first line is `-- no transaction`. `roka.letter_pairs(column)` is the function of an index a
search needs: `USING gin (roka.letter_pairs(name))`.

Of the tables of Roka a system names one: a foreign key may point to the primary key of `roka_accounts.account`, which stays as it is, and so does the row of an account that is closed. The others change with Roka.

What Roka keeps for a system is changed in a migration by its functions, never by its tables:

| `SELECT …` | When |
| --- | --- |
| `roka_tasks.alter_input('shop.print', $$ input \|\| '{"copies": 1}' $$)` | a task is given something else: those that wait, stopped ones too, are changed by that expression over `input` |
| `roka_tasks.rename_task('shop.print', 'shop.label')` | a task has another name |
| `roka_tasks.rename_deadline(…)`, `roka_tasks.drop_deadline(…)` | a deadline has another name, or is gone |
| `roka.step_was_done(…)`, `roka.steps_from_audit(…)`, `roka.rename_step(…)` | two steps are kept apart from now on, or one has another name ([rights](rights.md)) |
| `roka_permissions.also('shop.refund', 'shop.pay_out')` | one permission becomes two: each role the firm has with the first gets the second. Those that code brings follow the code |
| `roka.numbering_start(…)`, `roka.numbering_last(…)` | a number that was counted elsewhere |

Once a version is installed somewhere, a test says so: `roka_testing::migrations_block_nobody(&app(), &["shop/00004_paid.sql"]).await`, the last
file of each module that went out. It runs all files and looks at what the database did: a later file that writes a table of before anew, or reads
one whole while nobody may write to it, is told. Then: a constraint `NOT VALID`, and `VALIDATE` in the next file; an index `CONCURRENTLY`, alone.
For a table that stays small, a line `-- may lock shop.kinds: why` in the file.

## Beside the system

A tool beside it asks Roka and reads none of its tables: `roka::accounts::beside` (`standing`, `logins`, `by_login`, `lived_in`,
`closed_since`, `close_again`, `end_all_sessions`) and `roka::files::beside` (`kept`, `still`, `small_name`).
