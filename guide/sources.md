# Databases of others

The business data of a system lies in its own PostgreSQL. Beside it a system can look into databases of others, and write to them where that is said: the tables of a system a firm has already, or
the data of one module that is to lie elsewhere. Features `sources` (another PostgreSQL) and `mysql` (MySQL and MariaDB, too; tried with MySQL 8.4 and MariaDB 10.11); both are off unless asked for.

What stays in the system's own database always: accounts, rights, the audit, tasks, notices. There is no transaction over two databases, and nothing here pretends to be one.

## Putting one in

```rust
pub const STOCK: Source<MayWrite> = Source::postgres("stock", "STOCK_URL", "The database of the warehouse").may_write();
pub const BOOKS: Source = Source::mysql("books", "BOOKS_URL", "The books of the firm, only looked at");

App::new("shop", "1.0.0")
    .source(Joined::of(STOCK).records(&goods(), || vec![/* made up, for a system for trying */]))
    .source(BOOKS)
```

- The address is a secret setting of the deployment: `postgres://…`, or `mysql://login:password@host:3306/database` for both of the others. The way there is encrypted, and the certificate has to be one
  the machine trusts; `sslmode=disable` or `?tls=off` says otherwise, and `check` shows it.
- `.most(5)` connections of each instance, `.within(10 s)` for one trip, `.needed()` where the whole system can do nothing without it: then `/readyz` is 503 while it is away.
- Without `.may_write()` what writes does not compile, and each connection is one that only reads, which the other database holds to.
- In a system for trying one is [simulated](develop.md#services-outside) until its host stands in `APP_TEST_ACCOUNTS` and somebody has made it real.

## Records

```rust
#[derive(Clone, Serialize, Schema, Elsewhere)]
#[elsewhere(kind = "goods", table = "wms.goods")]
pub struct Goods {
    #[elsewhere(id)]
    pub id: i64,
    #[elsewhere(column = "sku_code")]
    pub code: String,
    pub price: Decimal,
    pub site: i32,
    #[elsewhere(version)]
    pub version: i32,
}

pub const SEE_GOODS: Permission = Permission::new("goods.see", "See the goods of a store").in_places(&[STORE]);
pub const KEEP_GOODS: Permission = Permission::new("goods.keep", "Alter the goods of a store").in_places(&[STORE]);

pub fn goods() -> Records<Goods, MayWrite> {
    Records::of(STOCK)
        .seen_by(Sight::within(Goods::site, SEE_GOODS, STORE, numbers_of))
        .changed_by(Sight::within(Goods::site, KEEP_GOODS, STORE, numbers_of))
        .filter(Goods::code)
        .sort_by([Goods::price.up()])
        .search(Goods::code)
}

goods().list("/api/goods", SEE_GOODS)
```

| Who sees it, who may change it | |
| --- | --- |
| `Sight::everybody()` | whoever holds the permission of the route everywhere |
| `Sight::his(field, find)` | `find` reads here by which numbers he is known there |
| `Sight::within(field, permission, place, find)` | `find` is given the places he holds the permission in, with all within, and says their numbers there |
| `Sight::only(field, value)` | those of which this is so |
| `.and(…)`, `.or(…)` | both, either |

- Where nothing is said nobody sees any, and nobody may change any. No more than 10000 numbers go along: 422 `source_too_wide`.
- The condition goes into the statement sent there. `goods().one(&visit, &id)` is 404 for what is not there and for what is not his alike.
- The list is asked and answered as [any other](lists.md): pages, `limit` with a cursor, filters, orders, search. How texts are ordered, whether capitals count and where the empty ones stand is as the
  other database has it. The columns of a filter, an order and the condition want an index there; whoever runs that database makes it.
- Not there: groups, views, exports, live answers, files, shares, fields only some see, history, the bin.

## Writing

```rust
goods().add(&job, Twice::InIt, |new| { new.set(Goods::code, code.clone()).set(Goods::site, 3); }).await?;
goods().alter(&visit, Twice::Harmless, &id, |was, edit| { edit.set(Goods::price, was.price + rise); Ok(()) }).await?;
goods().remove(&visit, Twice::Harmless, &id).await?;
```

- The audit has a line `<action>.begun` before anything goes there, and nothing goes there where that line cannot be written; then one with how it ended, with what each field was and is. A first line without a second: nobody
  knows whether it was done, and somebody looks there.
- The record is locked there, then it is looked at whether he may; as it is afterwards it has to be one he may change still.
- With a version column each change makes it one more, and `If-Match` is held to it. Without one `If-Match` is 400 `if_match_unchecked`. A program of others that writes there does not look at it.
- What has to follow, or changes something in both: change your own in a `Tx` and enqueue a task with it; the task writes there. Never the other way round.
- A route that takes a `Visit` is done again where the request comes twice, so it says `.repeatable("why")`. What may be done only once goes by a task.

## Statements of your own

```rust
let seen = goods().seen(&visit.reader().await?).await?;
let (and, with) = seen.behind(values![limit]);
let sql = format!("SELECT id, count FROM wms.goods WHERE count < $1 AND {and}");
let few: Vec<(i64, i64)> = look(&visit, STOCK, |there| {
    let (sql, with) = (&sql, &with);
    async move { there.all(sql, with.clone()).await }
}).await?;
```

- `look(from, STOCK, …)` and `change(from, STOCK, twice, …)` go there from a `Job` or a `Visit`; from a `Tx` or a `Reader` it does not compile. Read here first what is needed for it.
- All statements of one `look` see the same moment. All of one `change` are kept or none; two that wait for each other are begun anew, three times at most, so what is in it may run more than once.
- They are in the language of that database, `$1` or `?`; values never stand in them. The condition of `seen` comes after all other values. Rows are read into a tuple by their order, or into an `Elsewhere` by the names of its fields.
- Simulated, `Joined::answers(|asked| …)` answers them; what it does not know is 422 `<source>_not_simulated`.

## When it does not go well

| Code | | |
| --- | --- | --- |
| `source_away` | 503 | not reached, no answer in time, no connection free, or not asked just now since it was away |
| `source_unfit` | 502 | a table or a column is not there, or not ours to use |
| `source_write_unknown` | 502 | it broke off at the very end, with `Twice::Double` |

Each has the name of the source. A task that finds one away tries again later; the other two stop it. `already_exists`, `reference_unknown` and `input_invalid` are what the other database refuses for.
Whoever looks after the system is [told](watch.md) after five minutes, and at once where the tables put in are not as they were; `check` says how each stands.
