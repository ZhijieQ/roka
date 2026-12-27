<p align="center"><img src="guide/figures/hero.svg" alt="Roka: say what your system is about. The rest of the backend is already there." width="100%"></p>

<div align="center">

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
![Rust 1.100+](https://img.shields.io/badge/Rust-1.100%2B-orange.svg)
![PostgreSQL 16+](https://img.shields.io/badge/PostgreSQL-16%2B-336791.svg)

English | [简体中文](README.zh-CN.md)

</div>

## What is Roka?

Roka is a backend framework in Rust, on PostgreSQL, for systems of any kind. You say what data your system has, what may be done with it, and by whom.
Signing in, permissions, the history of changes, live pages, background work, webhooks and the rest are done once, for all systems, and work together from the
first day.

- **Safe by default**: a route that does not say who may call it does not compile, and one rule decides who sees a record wherever it is read.
- **Nothing half done**: the change, its history, its tasks and its answer are one transaction. A request sent twice with the same key is done once.
- **One thing to install**: PostgreSQL. No queue, no cache, no identity service until you want one.
- **One way to do one thing**: less to choose, less to learn, and code that looks the same everywhere.
- **Mistakes told early**: by the compiler, at the start, or in tests, with the place and what is missing.

![One program on one database](guide/figures/overview.svg)

## What it does

### Routes

An address, who it is for, and the function that answers. The rest comes with it. [How it is written](guide/interface.md#a-route)

![Routes](guide/figures/route.svg)

### The way of a request

What was changed, its history, the tasks it leads to and the answer are committed together. [How it is written](guide/calling.md)

![The way of a request](guide/figures/request.svg)

### Who sees what

Written once at the kind of record, in Rust, and turned into SQL for every way of reading it. [How it is written](guide/data.md#rules)

![Who sees what](guide/figures/rule.svg)

### Permissions

Roles are data, not code: an administrator changes them while the system runs. [How it is written](guide/rights.md)

![Permissions](guide/figures/grants.svg)

### Accounts and signing in

Passwords are always there, each other way when it is set up; codes by text need a sender of your own. The sign-in page itself is yours to draw. [How it is written](guide/accounts.md)

![Accounts and signing in](guide/figures/signin.svg)

### A request sent twice

`POST` and `PATCH` carry an `Idempotency-Key`. The answer is kept for a day, in the same transaction as the change. [How it is written](guide/calling.md)

![A request sent twice](guide/figures/twice.svg)

### Live answers

The page gets the whole answer again over server-sent events, and only while it is still allowed to see it. [How it is written](guide/interface.md#live-answers)

![Live answers](guide/figures/live.svg)

### History

Who, by what way, by which grant, each field before and after. A field marked secret is only said to have changed; of a sealed one, only that it was filled or emptied. [How it is written](guide/traces.md)

![History](guide/figures/history.svg)

### Background work

Tasks, batches and what is done by the clock live in PostgreSQL, with the data they are about. [How it is written](guide/tasks.md)

![Background work](guide/figures/tasks.svg)

### Calling other systems

Deadlines and breakers are there for each system you name. Each call says whether it may be sent twice; one that may not is never sent again by itself. [How it is written](guide/outside.md#other-systems)

![Calling other systems](guide/figures/partner.svg)

### Overload

How many requests, and how fast, are settings, counted by each instance; a single costly route can have a limit of its own. [How it is written](guide/deployment.md#of-the-deployment)

![Overload](guide/figures/busy.svg)

### Webhooks, messages, assistants

A tool for assistants is a route you marked for them. Kafka, RabbitMQ, a shared Redis and these tools are Cargo features, off until you ask for them. [How it is written](guide/outside.md#what-other-systems-send)

![Webhooks, messages, assistants](guide/figures/outside.svg)

### More instances

What all of them must know lies in the database; what each keeps in memory is dropped when it changes. Files go to a bucket then. [How it is written](guide/background.md)

![More instances](guide/figures/instances.svg)

### Mistakes

Run `check`: it tells what does not fit in the settings, the routes and the tables, all of a kind at once. [How it is written](guide/README.md#what-says-that-something-is-written-wrongly)

![Mistakes](guide/figures/early.svg)

## Quick start

A system for notes, where everybody sees their own. You need Rust 1.100 or newer, and Docker for the database.

**1. Begin**

```sh
cargo new notes && cd notes && mkdir migrations files
curl -sfO https://raw.githubusercontent.com/ZhijieQ/roka/main/Cargo.lock   # the versions Roka is tested with
docker run -d --name notes-db -e POSTGRES_PASSWORD=dev -p 5432:5432 postgres:18
```

**2. Write three files**

`Cargo.toml`

```toml
[package]
name = "notes"
version = "0.1.0"
edition = "2024"

[dependencies]
roka = { git = "https://github.com/ZhijieQ/roka" }
serde = { version = "1", features = ["derive"] }
```

`migrations/20260105090000_notes.sql`

```sql
CREATE SCHEMA notes;

CREATE TABLE notes.notes (
  id         uuid PRIMARY KEY,
  owner_id   uuid NOT NULL REFERENCES roka_accounts.account,
  text       text NOT NULL,
  done       boolean NOT NULL,
  written_at timestamptz NOT NULL
);
CREATE INDEX notes_owner ON notes.notes (owner_id, id);
```

`src/main.rs`

```rust
use roka::prelude::*;

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Note {
    id: Id<Note>,
    owner_id: Id<Account>,
    text: String,
    done: bool,
    written_at: Timestamp,
}

impl Resource for Note {
    const NAME: &'static str = "note";
    const TABLE: &'static str = "notes.notes";

    /// Everybody sees their own. One, a list, a count, an export: all go by this line.
    fn visible() -> Rule<Self> {
        owned()
    }
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Note::owner_id.into())
    }
}

#[derive(Deserialize, Schema)]
struct Write {
    #[check(length = 1..=500)]
    text: String,
}

async fn write(tx: Tx, Json(input): Json<Write>) -> Result<Created<Note>> {
    let note = Note {
        id: tx.new_id(),
        owner_id: tx.account()?,
        text: input.text,
        done: false,
        written_at: tx.now(),
    };
    tx.insert(&note).await?;
    Ok(Created(note))
}

async fn finish(tx: Tx, Path(id): Path<Id<Note>>) -> Result<Json<Note>> {
    let mut note = tx.lock(id, owned()).await?;
    check(!note.done, "done_already")?;
    note.done = true;
    tx.save(&mut note).await?;
    Ok(Json(note))
}

fn main() -> std::process::ExitCode {
    let notes = Module::new("notes").resource::<Note>().routes([
        list("/api/notes", SIGNED_IN, Listing::<Note>::new()),
        post("/api/notes", SIGNED_IN, write),
        post("/api/notes/{id}/finish", SIGNED_IN, finish).refuses(&["done_already"]),
    ]);
    App::new("notes", env!("CARGO_PKG_VERSION"))
        .migrations(migrations!("migrations"))
        .module(notes)
        .run()
}
```

**3. Run it**

```sh
cargo run -- env > .env          # every setting, explained, with new keys
echo 'APP_DATABASE_URL_ADMIN=postgres://postgres:dev@127.0.0.1:5432/postgres' >> .env
cargo run -- prepare             # makes the login and the database
cargo run -- migrate
echo 'a long password' | cargo run -- admin ann@example.com
cargo run -- serve
```

**4. Ask it**, from another terminal. The sign-in answers nothing but a cookie.

```sh
api=http://localhost:8080/api json='Content-Type: application/json'

curl -c jar $api/auth/login -H "$json" -H 'Idempotency-Key: k1' -d '{"login":"ann@example.com","password":"a long password"}'
curl -b jar $api/notes -H "$json" -H 'Idempotency-Key: k2' -d '{"text":"Buy milk"}'
curl -b jar $api/notes -H "$json" -H 'Idempotency-Key: k2' -d '{"text":"Buy milk"}'   # again: the same note, not a second one
curl -b jar $api/notes -H "$json" -H 'Idempotency-Key: k3' -d '{"text":""}'
curl $api/notes
curl -b jar $api/notes
curl -b jar $api/audit
```

```json
{"id":"01a2…","owner_id":"01a2…","text":"Buy milk","done":false,"written_at":"2026-12-24T16:24:37.405299Z"}
{"id":"01a2…","owner_id":"01a2…","text":"Buy milk","done":false,"written_at":"2026-12-24T16:24:37.405299Z"}
{"status":422,"code":"input_invalid","faults":[{"field":"text","code":"required"}], …}
{"status":401,"code":"not_signed_in", …}
{"data":[{"text":"Buy milk", …}],"page":1,"page_size":50,"total":1, …}
{"data":[{"action":"notes.post_notes","account":"ann@example.com","op":"insert", …}, …], …}
```

Three routes are yours. `cargo run -- openapi` describes all the operations of the program, over a hundred, and `cargo run -- client` writes a client for
them in TypeScript. Some wait for a setting: a mail server, a bucket for uploads that go straight to it.

Next: [how a system is written](guide/README.md), and two whole ones: [a shop](examples/shop), and [sites with their sensors](examples/readings).

## One program, a few commands

| Command | Does |
| --- | --- |
| `serve` | answers requests and does what is due |
| `prepare`, `migrate`, `admin` | the logins and the database; its tables; the first administrator |
| `check` | whether the settings and the database are as the program needs them |
| `files try` | does once all that is asked of the place files are kept in, a folder or a bucket, and says what to change |
| `tables` | a draft of the migration for a kind of record |
| `openapi`, `client`, `parts` | the description of the interface; a client in TypeScript; what the system is made of |
| `seed` | fills [a system for trying](guide/develop.md) by a seed you wrote |
| `reset` | says what goes when a system for trying is emptied, or does it (`--yes`) |
| `rounds`, `tasks` | what is done by the clock, and what waits for a person |
| `env`, `keys rewrap`, `ready` | all settings with new keys; seal anew after a change of keys; a health check |

## Written by AI, or with it

Much of what makes code hard to get right for an assistant is that nothing says it is wrong. Here something does. Point yours to the guide, for example
in `AGENTS.md`:

```md
This system stands on Roka. Before writing, read https://github.com/ZhijieQ/roka/blob/main/guide/README.md and the page it names for the task.
After writing, run `cargo run -- check` and the tests.
```

## What it leaves out

| Not there | Instead |
| --- | --- |
| Pages, an admin site | yours to draw; the interface for them is there |
| Another database | PostgreSQL only: its transactions, locks and notifications carry much of the above |
| An organisation chart, approvals | your modules; places within places carry the permissions for them |
| Many tenants in one database | one deployment for each |
| GraphQL, gRPC | HTTP with JSON |
| WebSockets | live answers go one way; a WebSocket of your own is plain axum, mounted in a module |
| Service discovery, a mesh | one program, started as often as needed |

## Documentation

| Read | For |
| --- | --- |
| [Guide](guide/README.md) | how a system is written, and which page to read for what |
| [Data](guide/data.md), [files](guide/files.md), [interface](guide/interface.md) | records and rules; what people send; routes, lists and live answers |
| [Accounts](guide/accounts.md), [rights](guide/rights.md) | who somebody is; what he may do and see |
| [Tasks](guide/tasks.md), [outside](guide/outside.md), [background](guide/background.md) | what is not done at once; other systems; between modules and instances |
| [A system for trying](guide/develop.md) | filled with what is made up, seen from every seat, emptied at any time |
| [Traces](guide/traces.md), [settings](guide/settings.md), [deployment](guide/deployment.md) | history, notices and mail; what is changed while it runs; what a deployment sets |
| [Calling](guide/calling.md) | whoever writes a page or a program that asks a system on Roka |

<details>
<summary>The crates</summary>

A system depends on `roka` alone, and on `roka-testing` for its tests.

| Crate | What it is |
| --- | --- |
| `roka` | a system put together, its commands and its settings |
| `roka-core` | records, rules that become SQL, permissions, transactions, the audit, retention |
| `roka-web`, `roka-schema` | routes and modules, live answers, OpenAPI; what a value looks like as JSON |
| `roka-accounts`, `roka-oidc`, `roka-permissions` | accounts, second factors, sessions, keys; sign-in elsewhere; roles, grants, shares |
| `roka-tasks`, `roka-calls`, `roka-streams`, `roka-hooks` | background work; calls to others; Kafka and RabbitMQ; webhooks |
| `roka-mcp` | tools for AI assistants |
| `roka-files`, `roka-cache` | files; what is kept for a while |
| `roka-mail`, `roka-notices`, `roka-words` | letters; an inbox, reminders and their ways out; texts in several languages |
| `roka-database`, `roka-guard`, `roka-values`, `roka-telemetry` | PostgreSQL; keys and sealing; money, units and the clock; traces and metrics |
| `roka-macros`, `roka-testing` | the derives; a system on a database of its own for each test |

</details>

## Working on Roka

`cargo nextest run --workspace`, with a PostgreSQL at `APP_TEST_DATABASE_URL` (by default `postgres://postgres:dev@127.0.0.1:54339/postgres`), a Redis or
Valkey at `APP_TEST_CACHE_URL` and an S3 at `APP_TEST_S3_URL` for the tests of those.

## Status

Roka is young. Nothing is released yet: name a commit (`rev = "…"`) in your `Cargo.toml`, and expect to change code when you take a newer one.
What to change, and what is new: [CHANGELOG.md](CHANGELOG.md).

## License

[Apache-2.0](LICENSE)
