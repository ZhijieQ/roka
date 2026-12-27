# A system for trying

A deployment is one of two: the real one, or one in which all is made up and nothing is lost. `APP_SYSTEM` says which: `main`, where nothing is said, or `develop`. Both
run the same program; the second has more to it:

- it is filled with what is made up (`seed <name>`),
- who may sits in the seats of the people who came with that,
- it is emptied, and begins anew (`reset`, `POST /api/system/reset`),
- somebody is handed a password there without a letter (`password` of `POST /api/accounts` and `PUT /api/accounts/{id}/password`, for a person too).

In the real one none of these addresses is there, nor the two permissions `system.try_out` and `system.reset`, nor a role of yours that has one of them.
`GET /api/system`, for anybody, says which it is, so that a page can show it all the while.

## The database knows it too

When the tables of a new database are made it is written down in it of which system it is, and it stays that. A program goes to no database of the other: neither
`migrate` nor `serve` nor any command does anything in it. One from before there were two is real. What empties a database is only put into one that is made for
trying, and looks there again at what it says of itself. A backup of one is not put back into the other.

So three things have to be wrong at once before anything real is emptied: what the deployment is set to, what the database says of itself, and that the function is there.

## Filling it

A seed is one of two kinds; both are done once by `seed <name>`, and only where there are no records. A test runs it too, so that it follows the system:
`TestApp::start(app, &[("APP_SYSTEM", "develop")])`, then `app.program.seed("demo").await`.

**By what its people do.** `App::seed("demo", demo::demo)`. It does what people would have done, by the interface and as they would: the permissions hold, the numbers
run on, the history says who.

```rust
pub async fn demo(seed: Seeding) -> Result<()> {
    seed.at(seed.now() - SignedDuration::from_hours(30 * 24)); // it has a past
    let ann = seed.person("ann").await?;
    let store = ann.post("/api/stores", json!({"name": "Corner"})).await?;
    seed.later(SignedDuration::from_hours(24));
    …
    seed.work().await?; // the rounds and tasks that have come due
    Ok(())
}
```

- `seed.admin()` may do all, `seed.grant(&ann, "clerk", Some(("store", &store["id"])))` gives a role. Where a module makes the account itself,
  `seed.who(&id, "ann")` is the one it is of. What is refused ends the seed and says who asked for what.
- What is due by the clock counts from the earliest moment `seed.at` went to: a round of every night has all the nights since, by the command and in a
  test alike. Mail is not sent.
- One that broke off begins again once the system is reset. After a reset the command does it anew.

**By what is written down.** `App::prepared("demo", now, seeds::orders)`. The records go in as they are given, with the ids they have: for data that is in use
elsewhere as well, in a demonstration that runs in the browser alone, where both have to know one by the same id. All of it in one transaction, and nobody is told
anything. When the system is reset it is put in anew by itself.

```rust
pub async fn orders(put: Putting) -> Result<()> {
    let all: Written = put.read(include_str!("written.json"))?;
    put.person(all.ann, "ann", &[(&CLERK, Some(STORE.at(all.store)))]).await?;
    put.records(all.orders).await?;
    put.goes_on("shop.order_number", 57).await
}
```

- `now` is the moment it is written for. All of it is moved by whole weeks to the week it is put in, so that a Monday stays one: `put.read` does it to whatever is a
  day or a moment in the JSON, and `{year:2027-03-01}` in it is the year of that day then; `put.day` and `put.moment` do it to one.
- `put.records` takes what a `Resource` is. Rules that hold by what an operation does are not asked: what is written has to be such as they would have let it come to.
- What follows by itself where people do it is said here: a sequence goes on (`put.goes_on`), a deadline begins (`put.tx().deadline::<…>(id).start(…)`).
- A module put in later gives a role to those of an earlier one by `put.grant`. None of them may be given what manages the system, or lets try it.

For both: several modules may each have a part of one seed, done in the order the modules were put in; `keep(…)` hands on what one made, by its type, and `kept()` takes
it up. Where there is no administrator yet the command makes one, `admin`, and says the password. One name is of one kind.

## Seats

The people a seed made are made up: nobody signs in as one of them, and no link or password is made for them. Whoever holds `system.try_out` over everything sits in
the seat of one and goes on as him, in his own session:

| | |
| --- | --- |
| `GET /api/seats` | who there is: his account, his username, his roles; what he is called and where he works, his `place`, where a module says it (`Module::seats_by`) |
| `POST /api/seats/{id}` | sits there; from one seat into another as well |
| `GET /api/seats/now` | live, for everybody: in whose seat he sits, who he is himself and what he may, and since when the data is there. A page learns from it that it changed, in another tab or by a reset |
| `POST /api/seats/leave` | is himself again |

- `db.account()?` is whom he sits as, `db.caller().acting` is he himself, and both are in the audit. What others let that one do in their stead does not count
  meanwhile: of three nobody could say who let it be done.
- What stays when the system is reset he does not change from there: accounts, grants, settings, and the tables your modules keep. It is refused with 403 `not_allowed`
  and the reason `seated`, by the database as well, so a handler has nothing to ask. A route that is about himself in whichever seat he sits says `.as_himself()`,
  for a router of your own `Module::axum_as_himself`.
- Taken from him, the permission is gone at once, and he is himself again. A key, a program and an assistant sit nowhere.

Give it by a role of yours: `Role::new("tryer", "Tries it", &[roka::TRY_OUT, roka::RESET])`.

## Emptying it

`reset` says what would go and what would stay, `reset --yes` does it; `GET` and `POST /api/system/reset` are the same for a page, for whoever holds `system.reset` and has
just shown that it is he.

- All records of the modules go, with their files, what is unfinished of them, what is old of them wherever it lies, their history, tasks, notices and deadlines. Their
  sequences begin again. What was written down is put in anew.
- Who may come in, what he may and how the system is set stays. So does what a module says: `Module::keeps(&["staff.unit", "staff.person"])`, tables that are about
  those who try it. What is made up in them is again as it was written. A table that stays and points to one that goes is told by `check`.
- Where a migration was written anew that only this system had run, make its database anew: `reset --stays` writes the tables to bring along, one a line; `migrate` an empty
  database, give it those, and then `reset --yes`.
- It is all or nothing, in one transaction that waits for whoever is at something: ten seconds, then that is broken off. Pages that are open look again.
- It is written down who did it (`system.reset`), and `GET /api/system/reset` says when it was done last, and who did something in the last ten minutes.
