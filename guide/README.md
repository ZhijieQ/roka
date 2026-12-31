# How a system is written on Roka

`use roka::prelude::*;` brings what most code needs. What a call takes and promises stands in its doc comment (`cargo doc --no-deps -p roka -p roka-core -p roka-web`, from the system's own folder, with `-p roka-tasks` and the like for more); here is which one to take.
`examples/shop/src/orders.rs` is a whole module, `examples/readings` one with nested places, live answers and messages told to others.

| To do | Read |
| --- | --- |
| a kind of record, who sees it; read, change, count; rows, records that go with another | [data](data.md) |
| what a field can hold; ids, days, numbers, money | [values](values.md) |
| transactions, reports, migrations | [database](database.md) |
| files sent by people or made by the system | [uploads](uploads.md) |
| where files lie, and how they are moved | [files](files.md) |
| files looked at for viruses | [virus](virus.md) |
| a route, its input, its refusals, what may be done; tools for assistants | [interface](interface.md) |
| a request that comes twice, or is only tried; what has to be filled in, with what there is to choose from; to change some fields only | [requests](requests.md) |
| lists: filters, orders, views, search | [lists](lists.md) |
| live answers, glances | [live](live.md) |
| how the interface is asked from outside: its description, headers, lists, refusal codes | [calling](calling.md) |
| several addresses in one question, each with the fields that are wanted | [graphql](graphql.md) |
| programs of others call it, by a client made of a `.proto` | [grpc](grpc.md) |
| permissions, places, roles; two steps by two people; fields only some see | [rights](rights.md) |
| roles and shares given by code, held back for a time; by which grant; standing in for somebody | [grants](grants.md) |
| accounts by code; guests; what is known of somebody, and forgetting him; what pages remember for him | [accounts](accounts.md) |
| who may sign up, and by what one signs in; looking as somebody else | [login](login.md) |
| other systems that sign people in by their accounts here | [provider](provider.md) |
| keys that others have | [passes](passes.md) |
| what was deleted: taken back, cleared | [the bin](bin.md) |
| what is old: put aside, looked at, brought back | [warm](warm.md) |
| what is older still: pressed into blocks, and read as ever | [cold](cold.md) |
| a system for trying: filled with what is made up, seen from every seat, emptied at any time | [a system for trying](develop.md) |
| tasks, times that are over, the clock, running a program | [tasks](tasks.md) |
| a program that stays there beside this one, and is asked by tasks | [beside](beside.md) |
| what follows as soon as a condition holds; asking and telling between modules | [follows](follows.md) |
| calling other systems, Kafka and RabbitMQ | [outside](outside.md) |
| databases of others: looked at, written to | [sources](sources.md) |
| what other systems send here | [hooks](hooks.md) |
| the people of a firm as its own directory has them, SCIM 2.0 | [directory](directory.md) |
| telling that something changed, caches; several machines, and what each does | [instances](instances.md) |
| settings that are changed while it runs, a system that may only be looked at, the calendar of who works | [settings](settings.md) |
| settings of the deployment, what is held off by itself, addresses people type | [deployment](deployment.md) |
| what the program does beside serving: its commands | [commands](commands.md) |
| the audit, logs, traces and metrics, where time and memory go | [traces](traces.md) |
| notices, reminders, mail, words in several languages | [notices](notices.md) |
| that something is wrong with the system, and who is told | [watch](watch.md) |

## A system

```rust
pub fn app() -> App {
    App::new("shop", env!("CARGO_PKG_VERSION"))
        .module(stores::module())
        .module(orders::module())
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

[build-dependencies]
roka-build = { git = "https://github.com/ZhijieQ/roka" }

[dev-dependencies]
roka-testing = { git = "https://github.com/ZhijieQ/roka" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }

[profile.dev.package."*"]
opt-level = 1
debug = false
```

- Begin with Roka's `Cargo.lock` beside it: then all is in the versions Roka is tested with. `jiff` and `tokio` are put in where the system names
  them itself, in the version of Roka: another `jiff` has other days.
- Features: `mail`, `files`, `cache`, `passkeys`, `oidc`, `hooks` are on; `kafka`, `rabbitmq`, `redis`, `sources`, `mysql`, `assistants`, `graphql`, `grpc`,
  `provider`, `directory`, `programs`, `profiling` are asked for.

A module has its file, and one function that says all it brings:

```rust
pub fn module() -> Module {
    Module::new("orders")
        .resource::<Order>()
        .part::<Line>()
        .routes([…])
        .task::<SendReceipt>()
        .setting(&MOST_ITEMS)
        .with_app(|app| {
            app.migrations(migrations!("migrations"))
                .words(WORDS)
                .setting(FORWARD)
                .seed("demo", demo)
        })
}
```

What a module needs of the system it is put into, whatever `App` takes (its tables, its texts, a command), stands in `.with_app`: then the system names the module once, and nothing
else of it. Modules are put in after those they use. Two that bring a command, a setting of the deployment or a text of one name do not start.

## In what order

1. The migration: the tables with their constraints, an index for each filter, order and search. Or the struct first: then
   `tables <kind>` prints a draft of them.
2. The struct, its `Resource`, who sees it; permissions and roles.
3. Operations: who, when, refused by which code.
4. Routes and their functions: lock, `check`, change, `save`.
5. The module into `app()`; `check` says what does not fit.
6. A test of it from outside, as below.

## What says that something is written wrongly

What would go wrong in silence is told as early as it can be: by the compiler; at the start, all at once, with what is lacking (`check` and every test
say it too); else where it is done, by a request that fails (500, with the reason under `cause` and in the log) and leaves nothing behind. This last is
looked for in development and in tests only: production loses no time on it, and goes on.

| Written wrongly | Told where |
| --- | --- |
| a setting is read that no module names | it is read, in production too |
| a notice or a letter without a text in one of the languages | it is sent; of a notice at the start, where another language has it |
| a lock for an operation the kind does not name | it is locked |
| a record is locked, and neither saved nor deleted nor said to be `tx.unchanged(&it)` | before it is committed: what was changed of it would be lost |
| a record of a kind with `places()` is made, and nobody asked whether the caller may in that place | it is made. A permission held in no place, asked by the route or by `require_…`, is asked for all. Not where he is its `owner()`, nor what follows by itself (`whenever`, `hears`), nor what is the place itself |
| a `.live()` answer reads by SQL of your own in which no kind is written, and watches nothing | whoever asks gets 500, also where he asks once; the page that listens gets the error as `end` |
| `watch` or `changed` of a name that is no kind, no place and in no `Module::topics` | the same; `changed` where it is said |
| a deadline changes a record it was not started over with `.also(…)`, of a kind that is not in its `FINDS` either | where it is reached |

## While you write

Nothing here builds and starts again by itself when a file changes: `watchexec -r -e rs,toml -- cargo run -- serve` does, or
`bacon`.

## A system to look at

`APP_SYSTEM=develop` makes it one for trying: `seed <name>` fills it with what is made up, who may sits in the seats of the people in it, and it is emptied at any time.
How it is filled, by what its people do or by what is written down, and what the real one never has of it: [a system for trying](develop.md).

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
| let time pass | `app.now()`; `app.later(SignedDuration::from_mins(45))`, which waits for nothing and leaves everybody signed in, his password shown as lately as before; `app.away(…)`, where nobody was there: sessions end, and a password shown before is asked for again; then `app.rounds().await` for what the clock does and `app.work().await` for the tasks |
| see what went out | `app.mails()`, `app.link_to(address)`; `Receiver` stands for another system, `Company` for a login elsewhere, `Device` for passkeys |
| be another system that sends here (`Verify::StandardWebhooks`) | `let bank = app.source("payments", &["cashier"]).await`, whose account holds these roles; `bank.says("msg_1", json!({"order": id})).await`, then `app.work().await`. In one place only: `app.grant(&bank.account.to_string(), …)` |
| look into the database | `app.sql(sql, &[])`; `app.trips()` counts the trips to it |
| ask every route as a stranger | `app.strangers(…)`, below |
| ask every address that is read | `app.reads(…)`, below |
| go on from one state many times | `app.leave()`, then `again` on what it gives |

With `ROKA_TESTS_DID=<folder>` in the environment the tests write down there, a file for each process, which operations the modules of the system have
(`there <name> <method> <path> <function>`) and which were asked for and answered with a 2xx (`did <name>`). Compare the two once all have run: what never came to its
end in any test is mostly what nobody has seen fail. The function is named only where it was written once and stands in several modules, each with a type of its own:
done in one of them, it is done. This costs each request something: a test that counts what one costs calls `writes_nothing_down()` before its
system is started.

`app.program.check(|line| …)` looks at all that the command `check` looks at, the modules' own checks with it.

The log goes to where a failed test shows it; with RUST_LOG set to warn what went well is left out. `cargo doc -p roka-testing` runs in a clone of this repository, not in the system's own folder.

Every module with an address that names a record, or a route that is sent ids of records, has a test in which somebody without any right asks them all:

```rust
let found = app
    .strangers(
        &stranger,
        &[&order, &store],                                     // ids: each is put into every address and every body that has one of its kind, or does not say of which
        &[("PUT", "/api/products/{id}", json!({"sku": "A-1"}))], // what of a body cannot be made from its description
        &["1 High Street"],                                                      // texts of the records no answer may hold
    )
    .await;
assert_eq!(found.let_in, ["GET /api/stores/{id} 200", "POST /api/orders 201"]);
assert!(found.not_reached.is_empty(), "{:?}", found.not_reached);
```

- `let_in` holds what did as asked or told of the record: exactly what everybody may, named in the test; empty where there is none.
- `not_reached` was refused before anything was learnt (400, 422, 409, 500): empty; give those a body that is right.
- Not asked: ids after a `?`, and an address of his own with somebody else's record in the body. A route with such has a test of its own.
- `not_given` are the tables no record was given of. The answers about them say nothing: give one, or say in the test why not.

A system has one test in which every address that is read is asked, on data that is like its own:

```rust
app.program.seed("demo").await?;
let found = app
    .reads(
        &ann,                                                   // given every permission that can be held in the place, there alone
        ("store", &store),
        &["/api/sales?from=2027-01-01&store_id={store}"],       // what the description does not say; {store} is one that is there
    )
    .await;
assert!(found.is_empty(), "{found}");
```

- It is asked twice: by the administrator, and by `ann`. He sees all, so what is wrong in a rule of a record shows with her alone.
- `broken` holds each that answered 500, with who asked and why. All of them are told at once.
- The rest is of the system's own modules alone: `not_told` answered neither of them with what was asked for, `no_record` is about a record of which there is none
  (make one, or name it in the test where another test asks it), `for_nothing` was given and is no address there is.
- Not asked: whether it is right, each filter and order of a list, and what is read by a `POST`.

## The crates

A system depends on `roka` alone, on `roka-build` to be built, and on `roka-testing` for its tests.

| Crate | What it is |
| --- | --- |
| `roka` | a system put together, its commands and its settings |
| `roka-core` | records, rules that become SQL, permissions, transactions, the audit, what is old |
| `roka-web`, `roka-schema` | routes and modules, live answers, OpenAPI; what a value looks like as JSON |
| `roka-accounts`, `roka-oidc`, `roka-permissions` | accounts, second factors, sessions, keys; sign-in elsewhere; roles, grants, shares |
| `roka-tasks`, `roka-calls`, `roka-streams`, `roka-hooks`, `roka-sources` | background work; calls to others; Kafka and RabbitMQ; webhooks; databases of others |
| `roka-directory` | the people of a firm as its own directory has them; SCIM 2.0 |
| `roka-mcp`, `roka-oauth` | tools for AI assistants; letting them in, and other systems that sign people in by their accounts here |
| `roka-graphql`, `roka-grpc` | several addresses asked in one question; the addresses called in gRPC |
| `roka-files`, `roka-cache` | files; what is kept for a while |
| `roka-mail`, `roka-notices`, `roka-words` | letters; an inbox, reminders and their ways out; texts in several languages |
| `roka-database`, `roka-guard`, `roka-values`, `roka-telemetry` | PostgreSQL; keys and sealing; money, units and the clock; traces and metrics |
| `roka-macros`, `roka-build`, `roka-testing` | the derives; what a `build.rs` says of its folders; a system on a database of its own for each test |
