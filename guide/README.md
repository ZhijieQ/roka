# How a system is written on Roka

`use roka::prelude::*;` brings what most code needs. What a call takes and promises stands in its doc comment (`cargo doc --no-deps -p roka -p roka-core -p roka-web`, from the system's own folder, with `-p roka-tasks` and the like for more); here is which one to take.
`examples/shop/src/orders.rs` is a whole module, `examples/readings` one with nested places, live answers and messages told to others.

| To do | Read |
| --- | --- |
| a kind of record, its fields, who sees it; read, change, count; rows, numbers, money, files, migrations | [data](data.md) |
| a route, its input, its refusals, what may be done; lists, search, live answers; what other systems send; tools for assistants | [interface](interface.md) |
| how the interface is asked from outside: its description, headers, lists, refusal codes | [calling](calling.md) |
| permissions, places, roles; accounts, grants and shares by code; other ways to sign in | [people](people.md) |
| tasks, the clock, asking and telling between modules, calling other systems, Kafka and RabbitMQ, caches | [background](background.md) |
| settings of the deployment and while it runs, commands, addresses people type | [settings](settings.md) |
| the audit, notices, mail, words in several languages | [traces](traces.md) |

## A system

```rust
pub fn app() -> App {
    App::new("shop", env!("CARGO_PKG_VERSION"))
        .migrations(migrations!("migrations"))
        .module(stores::module())
        .module(orders::module())
        .words("en", ENGLISH)
}

fn main() -> std::process::ExitCode {
    shop::app().run()
}
```

Its `Cargo.toml`, in a repository of its own:

```toml
[package]
name = "shop"
version = "0.1.0"
edition = "2024"

[dependencies]
roka = { git = "https://github.com/ZhijieQ/roka" }
serde = { version = "1", features = ["derive"] }

[dev-dependencies]
roka-testing = { git = "https://github.com/ZhijieQ/roka" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }

[profile.dev.package."*"]
opt-level = 1
debug = false
```

- Begin with Roka's `Cargo.lock` beside it: then all is in the versions Roka is tested with. `jiff` and `tokio` are put in where the system names
  them itself, in the version of Roka: another `jiff` has other days.
- Features: `mail`, `files`, `cache`, `passkeys`, `oidc`, `hooks` are on; `kafka`, `rabbitmq`, `redis`, `assistants`, `programs`, `profiling` are
  asked for.

A module has its file, and one function that says all it brings:

```rust
pub fn module() -> Module {
    Module::new("orders")
        .resource::<Order>()
        .part::<Line>()
        .routes([…])
        .task::<SendReceipt>()
        .setting(&MOST_ITEMS)
}
```

## In what order

1. The migration: the tables with their constraints, an index for each filter, order and search. Or the struct first: then
   `tables <kind>` prints a draft of them.
2. The struct, its `Resource`, who sees it; permissions and roles.
3. Operations: who, when, refused by which code.
4. Routes and their functions: lock, `check`, change, `save`.
5. The module into `app()`; `check` says what does not fit.
6. A test of it from outside, as below.

## A database to look at

`.seed("demo", demo::demo)` in the system, and `seed demo` on the command line fills a new database. It does what people would have done, by the
interface and as they would: the permissions hold, the numbers run on, the history says who.

```rust
pub async fn demo(seed: Seeding) -> Result<()> {
    seed.at(seed.now() - SignedDuration::from_hours(30 * 24)); // it has a past
    let ann = seed.person("ann@example.com").await?;
    let store = ann.post("/api/stores", json!({"name": "Corner"})).await?;
    seed.later(SignedDuration::from_hours(24));
    …
    seed.work().await?; // the rounds and tasks that have come due
    Ok(())
}
```

- `seed.admin()` may do all, `seed.grant(&ann, "clerk", Some(("store", &store["id"])))` gives a role. Where a module makes the account itself,
  `seed.who(&id, "ann")` is the one it is of. What is refused ends the seed and says who asked for what.
- Each has a password, the same for all, which the command says at the end; it comes out of the keys of the deployment.
- Done once: again it does nothing. One that broke off begins on a new database.
- Never in production, and not where people have accounts that no seed made. Mail is not sent.
- A test runs it too, so that it follows the system: `app.program.seed("demo").await`.

## Tests

`roka-testing` puts the system together on a database of its own, with a clock that stands until it is turned. The database is made on the server at
`APP_TEST_DATABASE_URL`, by a login that may make databases and logins. What it needs stands under `[dev-dependencies]` above.

```rust
#[tokio::test(flavor = "multi_thread")]
async fn an_order_is_refunded_once() {
    let app = TestApp::start(shop::app(), &[]).await;
    let ann = app.person("ann").await;
    app.grant(&ann.account().await, "store_manager", Some(("store", &store))).await;
    ann.post(&format!("/api/orders/{order}/refund"), json!({})).await.ok();
    ann.post(&format!("/api/orders/{order}/refund"), json!({})).await.refused(422, "order_not_paid");
}
```

`use roka_testing::{Client, SignedDuration, TestApp, json};`. Whoever asks is a `Client`; what comes back is an `Answer` with `status`, `headers`, `body`.

| To | Call |
| --- | --- |
| be somebody | `app.person(login)`, by a name or a mail address; `app.anyone()`, not signed in; `app.sign_up(email)`, where anyone may sign up; `app.program(name)` gives a client and its account; `app.admin()` lends one: `.clone()` keeps it |
| ask | `get`, `post`, `put`, `patch`, `delete`, `upload`, `live`; `post_with_key(path, body, key)` for the same request again; of the answer `ok()` gives the JSON, `refused(status, code)` holds it to that, `code()` |
| let time pass | `app.now()`; `app.later(SignedDuration::from_mins(45))`, which waits for nothing; then `app.rounds().await` for what the clock does and `app.work().await` for the tasks |
| see what went out | `app.mails()`, `app.link_to(address)`; `Receiver` stands for another system, `Company` for a login elsewhere, `Device` for passkeys |
| look into the database | `app.sql(sql, &[])`; `app.trips()` counts the trips to it |
| ask every route as a stranger | `app.strangers(…)`, below |
| go on from one state many times | `app.leave()`, then `again` on what it gives |

Every module with an address that names a record has a test in which somebody without any right asks them all:

```rust
let found = app
    .strangers(
        &stranger,
        &[&order, &store],                                                       // ids: each is put into every address
        &[("PUT", "/api/orders/{id}/address", json!({"address": "9 Road"}))],    // bodies that pass the checks; else {}
        &["1 High Street"],                                                      // texts of the records no answer may hold
    )
    .await;
assert_eq!(found.let_in, ["GET /api/stores/{id} 200"]);
assert!(found.not_reached.is_empty(), "{:?}", found.not_reached);
```

- `let_in` holds what did as asked or told of the record: exactly what everybody may, named in the test; empty where there is none.
- `not_reached` was refused before anything was learnt (400, 422, 409, 500): empty; give those a body that is right.
- `not_given` are the tables no record was given of. The answers about them say nothing: give one, or say in the test why not.
