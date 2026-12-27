# What changed

What a system on Roka has to change in its code when it takes a newer commit, and what is new to it; the newest first. Nothing is released yet, so each part has a
date and no version.

## 2026-12-27

### New

- `PUT /api/accounts/{id}/username`, `/email`, `/number`: who manages accounts puts right what another signs in by. An account says `number_verified` beside its `number`.
- A `Message` that a `Deliver` of your own gets says `by` whom, and there is one more `What`, `AddressGiven`.

## 2026-12-26

### New

- `Resource::apart`: two steps of a record that one person does not both do, such as `("payment", "refund")` or `(MADE, "approve")`; refused with 403 `done_by_the_same`.
- `Module::reminder`: whoever may do something is reminded for as long as it is to be done, at `GET /api/me/reminders` and outside; again after so long, and others too when nobody did it.
- `who_may(db, id, approving())` takes an operation too: all of it has to hold.

## 2026-12-25

### To change

| Was | Is |
| --- | --- |
| `who_holds(db, REFUND)` | `who_holds(db, REFUND, Scope::Everything)`; also in a place, `STORE.at(store)`, and by a role, `&MANAGER` |
| `a.add(&b)`, `a.sub(&b)` of a `Decimal`, an `Option` | `a + b`, `a - b`: exact, and a panic beyond 28 digits. `Money` and `Quantity` are as they were |
| `a.times(&b, 2)`, `a.over(&b, 4)` of a `Decimal` | `a.times(b, 2)`, `a.over(b, 4)` |
| a type of one's own in a column, by `ToSql`, `FromSql` and an empty `impl Single` | `#[derive(Single)]` with `#[single(as = Decimal)]`, and `ordered` in it where one is more than another |
| a kind in `Deadline::OVER`, where which record it will be is not known at the start | the kind in `Deadline::FINDS`. Of one in `OVER` each record that is changed is given by `.also(…)`, or it is told in development as it is reached |
| a field called by a word of SQL, `limit` or `order` | another name, for the field and its column: it does not compile |

The tables of `roka-accounts` and `roka-permissions` are made with a column and a type more, by the migrations they always had: a database made before is made anew.

### New

- `Words::moment`, `hour`, `day` and `money`, of `roka::words`: written as in a text, for what is no text of a key: a sheet, a table.
- `program.check(|line| …)`: what the command `check` says, for a test of the whole system.
- `tx.confirmed_for_this().await?`: he shows for this one thing that it is he, for what has to be meant each time.
- `nobody_holds(APPROVE, [Order::made_by.into()])`: a rule that holds where nobody is there who may, so that another may in his place.
- A `Happening` that says by `about()` of which record it is may be told of another within itself, at most sixteen deep.
- `Module::asks_maybe` and `db.ask_maybe(…)`: a question that no module of the system need answer.
- `Code::forbidden("not_your_store")` in `when` and `needs`: a refusal of one's own with 403.
- `.does(paying())` of a route: it does an operation its address does not name, and has its codes.
- `tx.insert_by(&order, placing())`: making one is an operation as others are, asked before it is there.
- `before`, `days_before` and `hours_before` of a `Calendar`: counted back from a moment.
- A list goes by a `hidden` field, as each sees it.
- Two modules at one address: the program that does not start says which two.
- A `TestApp` that is dropped no longer listens to its database.
