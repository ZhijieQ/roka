# What a field holds: types, ids, days, numbers, money

## Fields

| What | Type | Column |
| --- | --- | --- |
| text, yes or no | `String`, `bool` | text, boolean |
| a number somebody else gave: of a bill, a contract, a lot | `Serial` | text |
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

- `Serial` is kept and shown as it was written, "aB-12" or "PO 12", and two are the same however they were: in capitals, without blanks, narrow, every dash a
  hyphen. So ` f-1` and `F–1` are one for `==`, a rule, a filter, a sort, a group, `insert_or_lock` and `?search=`. In the database that is `roka.serial(…)`, and every index of it
  goes by that: `CREATE UNIQUE INDEX … ON orders.bill (roka.serial(their_no))`, and of what is searched `roka.letter_pairs(roka.serial(their_no))`. `UNIQUE` on the column
  itself would let both in: the program does not start with it. SQL of your own compares with `roka.serial` on both sides. Where small and capital letters are two things, use a `String`.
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

## Ids, days, numbers

- What day it is: `tx.today()`, by the clock of the system (`APP_TIME_ZONE`); by that of a place the day of `tx.calendar(Some(STORE.at(id))).await?.there(tx.now())`.
- Those made after a moment: compare the id with `roka_values::least(moment)`.
- A number that may skip: `CREATE SEQUENCE` in a migration, `tx.sequence_number("shop.order_number").await?`.
- One that may skip and begins anew per segment, a company or a month: `tx.running_number("shop.order", format!("{shop}/2026-12")).await?`. The first asked for is
  1, with nothing made for the segment before; however many ask at once, nobody waits for another's transaction. They are not unbroken, and not in the
  order of the commits: who has 7 may be there before who has 6. Fifty at once had theirs and were done in 4 ms, and in 50 by the next two; with 20 ms of work after it in 26 ms, and in 1.1 s. For orders, returns, receipts; what the law wants unbroken takes the next two.
- One without gaps: `tx.gapless_number(order.id, Order::number, "shop.invoice", "2026")?` fills the field when the transaction
  commits. The last part is the range it counts in, `""` for one range. Only for a record made here, once for a field.
- One without gaps that is needed at once: `let n = tx.gapless_number_now("shop.invoice", "2026").await?`, then `invoice.number = Some(n)` and `save`. Whoever
  numbers in the same range waits until this transaction ends: take it last, with nothing after it but writing. Never leave it unwritten.
- A file with the number on it is made after the record is there: a task that is queued with it reads the record, makes the file and attaches it. No number has to be at once for that.
- In a migration: `SELECT roka.numbering_start('shop.invoice', '2026', last)` goes on after a number counted before;
  `roka.numbering_last('shop.invoice')` gives how far one without gaps is, to `setval` a sequence.
  `roka.running_start('shop.order', '…/2026-12', last)` does the same for a running number. None of them goes back.

## Money and amounts

- A currency is one there is (ISO 4217): `"ZZZ"` is refused. How much is let in is said at the field, of the amount: `#[check(range = 0..=1_000_000)]`.
- `Money::new(1250, "EUR")`; `add`, `sub`, `Money::sum`, `over` refuse two currencies; `times(num, den)` for a share or a rate, `by(&decimal)` for a
  weight, `split(&weights)` never loses a cent, `rounded(step)`, `converted(&rate, "USD")` with `Rate` read from text; `text()` is 12.50.
- `Quantity::new(amount, "kg")` refuses two units the same way; `times(&many, places)`, `is_whole()`. `Units::new(&[Same { this, is }])` is a table of units,
  refused where two of them disagree; `units.turn(&quantity, "case", 0, Rounding::Up)` turns by it, rounding once, at the end (`Rounding::Nearest`,
  `Rounding::Up`, `Rounding::Down`).
- A setting for each currency is a `Setting<Each>`, read by `tx.setting_in(…)` ([settings](settings.md)).
