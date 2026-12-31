<p align="center"><img src="guide/figures/hero.svg" alt="Roka: say what your system is about. The rest of the backend is already there." width="100%"></p>

<div align="center">

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
![Rust 1.100+](https://img.shields.io/badge/Rust-1.100%2B-orange.svg)
![PostgreSQL 16+](https://img.shields.io/badge/PostgreSQL-16%2B-336791.svg)

English | [简体中文](README.zh-CN.md)

</div>

## What is Roka?

Roka is a backend framework in Rust, on PostgreSQL. You say what data your system has, what may be done with it, and by whom; signing in, permissions, the
history of changes, files, live pages, background work and the rest are there, made once for all systems and made to work together.

**It is for** systems in which people with different rights work on the same records: a shop, a booking, a back office, the tools of a firm. **Look elsewhere** for
another main database than PostgreSQL, many tenants in one database, or something settled: Roka is young, and [nothing is released yet](#status).

What it has beyond a web framework:

- **Safe by default**: a route that does not say who may call it does not compile, and one rule decides who sees a record wherever it is read.
- **Nothing half done**: the change, its history, its tasks and its answer are one transaction. A request sent twice with the same key is done once.
- **One service to run to begin with**: PostgreSQL, 16 or newer. No queue, no cache, no identity service until you want one.
- **One way to do one thing**: less to choose, less to learn, and code that looks the same everywhere.
- **Mistakes told early**: by the compiler, at the start, or in tests, with the place and what is missing.

![One program on one database](guide/figures/overview.svg)

## At a glance

Marked ◦: a Cargo feature, off until you ask for it.

| Looking for | Here |
| --- | --- |
| **Requests** | |
| REST, JSON, OpenAPI, a TypeScript client | [Routes](#routes-rest-and-openapi) |
| Transactions, input checks, error codes | [The way of a request](#the-way-of-a-request) |
| Idempotency keys, safe retries | [A request sent twice](#a-request-sent-twice) |
| Filters, sorting, pages, search, reports, CSV export | [Lists and search](#lists-search-and-export) |
| Forms, dry runs, optimistic locking | [Forms](#forms-dry-runs-and-edits-that-collide) |
| GraphQL ◦, gRPC ◦ | [GraphQL and gRPC](#graphql-and-grpc) |
| **People and rights** | |
| Passwords, passkeys, 2FA, sessions, API keys, guests | [Accounts](#accounts-and-signing-in) |
| SSO, OpenID Connect, SCIM ◦, being the identity provider ◦ | [SSO and SCIM](#sso-scim-and-the-other-systems-of-a-firm) |
| RBAC, roles, scopes, sharing, two people for two steps | [Permissions](#permissions-and-roles) |
| Row-level security | [Who sees what](#who-sees-what) |
| Hidden and encrypted fields, GDPR export and erasure | [Personal data](#personal-and-secret-data) |
| **Data and files** | |
| Several data sources: another PostgreSQL ◦, MySQL ◦, MariaDB ◦ | [Several databases](#several-databases-data-sources) |
| Audit log, tamper evidence | [History](#history-the-audit-log) |
| Undo a delete, recycle bin | [Recycle bin](#recycle-bin-what-was-deleted) |
| File upload, S3, thumbnails, virus scan | [Files](#files-and-uploads) |
| Archiving old data | [Old records](#old-records) |
| Money, units, numbers without gaps, working days | [Fields](guide/values.md), [calendar](guide/settings.md#by-the-calendar-of-who-works) |
| **Background and live** | |
| Task queue, retries, scheduled jobs, deadlines | [Tasks and schedules](#tasks-and-schedules) |
| Real-time updates, WebSocket, SSE, presence | [Live answers](#live-answers) |
| Mail, notifications, reminders, several languages | [Notices](#notices-mail-and-languages) |
| **Integrations** | |
| Webhooks in and out, calling partners, Kafka ◦, RabbitMQ ◦ | [Webhooks and messages](#webhooks-partners-kafka-and-rabbitmq) |
| Tools for AI assistants, MCP ◦ | [AI assistants](#tools-for-ai-assistants-mcp) |
| **Running it** | |
| Scaling out, a shared cache in Redis ◦, a program kept beside it ◦ | [More instances](#more-instances) |
| Zero-downtime updates, migrations | [A new version](#a-new-version-without-downtime) |
| Monitoring, alerts, logs, OpenTelemetry, profiling ◦ | [Monitoring](#monitoring-logs-and-metrics) |
| Rate limits, CSRF, SSRF, circuit breakers | [Attacks and overload](#attacks-and-overload) |
| A sandbox to show, teach and test in | [A system for trying](#a-system-for-trying-the-sandbox) |
| **While you write** | |
| Checks, tests, working with AI | [Mistakes](#mistakes-told-early), [tests](#tests), [AI](#written-by-ai-or-with-it) |

Not in it: [what it leaves out](#what-it-leaves-out).

## Quick start

A system for notes, where everybody sees their own. You need Rust 1.100 or newer, and Docker for the database.

**1. Begin**

```sh
cargo new notes && cd notes && mkdir migrations files
curl -sfO https://raw.githubusercontent.com/ZhijieQ/roka/main/Cargo.lock   # the versions Roka is tested with
docker run -d --name notes-db -e POSTGRES_PASSWORD=dev -p 5432:5432 postgres:18
```

**2. Write four files**

`Cargo.toml`

```toml
[package]
name = "notes"
version = "0.1.0"
edition = "2024"

[dependencies]
roka = { git = "https://github.com/ZhijieQ/roka" }
serde = { version = "1", features = ["derive"] }

[build-dependencies]
roka-build = { git = "https://github.com/ZhijieQ/roka" }
```

`build.rs`, by which Cargo sees a new migration

```rust
fn main() {
    roka_build::embeds(["migrations"]);
}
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

Before you go on: keep `.env` out of git, for it holds keys. `files` is the folder uploads go to. Your `Cargo.lock` keeps the commit of Roka you began with, until
you update it.

Next: [how a system is written](guide/README.md), and two whole ones: [a shop](examples/shop), and [sites with their sensors](examples/readings).

## Requests

### Routes, REST and OpenAPI

An address, who it is for, and the function that answers: the checks, an OpenAPI 3.1 description and a client in TypeScript come with it. `openapi --since` fails where a change would break those who call. [How it is written](guide/interface.md#a-route)

![Routes](guide/figures/route.svg)

### The way of a request

What was changed, its history, the tasks it leads to and the answer are committed together, in one transaction. Input is checked before, a refusal has a code that programs can read. How fast and how many at once is limited from the start. [What a caller meets](guide/calling.md)

![The way of a request](guide/figures/request.svg)

### A request sent twice

`POST` and `PATCH` are idempotent: they need an `Idempotency-Key` (400 without it), and the same key gets the same answer for a day, for it is kept in the transaction of the change. A few that harm nothing twice go without. [How it is written](guide/requests.md)

![A request sent twice](guide/figures/twice.svg)

### Lists, search and export

Filters, sorting, pages, search and a CSV file are said once for a list, with no SQL to write; reports and exports are read from a replica of the database where there is one. [How it is written](guide/lists.md)

![Lists, search and export](guide/figures/lists.svg)

### Forms, dry runs, and edits that collide

A page can ask what has to be filled in, try something without doing it, and never writes over what somebody else changed meanwhile (optimistic locking). [How it is written](guide/requests.md#what-has-to-be-filled-in)

![Forms, dry runs, and edits that collide](guide/figures/forms.svg)

### GraphQL and gRPC

In [GraphQL](guide/graphql.md) one question asks several addresses, of each only the fields that are wanted. It only reads, and what would be too much is refused before the database is asked. With [gRPC](guide/grpc.md) other programs call the same routes in ordinary protobuf, by a client generated from a `.proto` that the command `proto` writes from your routes; only files do not go that way. Cargo features `graphql` and `grpc`; gRPC was [tried with a client in Rust alone](#status).

![GraphQL and gRPC](guide/figures/ways.svg)

## People and rights

### Accounts and signing in

Passwords, passkeys and a second factor (2FA) are there from the start; links by mail, codes by text and sign-in elsewhere when they are set up. So are sessions each sees and ends himself, keys for programs, guests who get to a few routes only, and seeing the system as somebody else does. The sign-in page is yours to draw. [How it is set up](guide/login.md)

![Accounts and signing in](guide/figures/signin.svg)

### SSO, SCIM, and the other systems of a firm

Single sign-on works both ways: people come in by [the company's login](guide/login.md#what-is-there-by-itself), and its other systems [sign people in](guide/provider.md) by their accounts here. Both speak OpenID Connect; a company that has only SAML or LDAP puts a proxy between, such as Keycloak. Its [directory](guide/directory.md) sends who works there by SCIM 2.0; that an account is made for who comes, and shut for who leaves, is code you write. Cargo features `oidc` (on), `provider` and `directory`; [what each was tried with](#status).

![SSO, SCIM, and the other systems of a firm](guide/figures/firm.svg)

### Permissions and roles

Role-based access (RBAC): a role is given for certain places, from one day to another, with sharing, standing in for somebody, and steps that two different people have to do. Roles are data, not code: an administrator changes them while the system runs, and the next request goes by it. [How it is written](guide/rights.md)

![Permissions](guide/figures/grants.svg)

### Who sees what

Row-level security, written once at the kind of record, in Rust, and turned into the SQL of every list, count and export (it is not the row security of PostgreSQL). SQL of your own over such a table is an error until it goes by that rule, or says why not. [How it is written](guide/data.md#rules)

![Who sees what](guide/figures/rule.svg)

### Personal and secret data

A field can be hidden, masked or encrypted (sealed), and somebody can be given all that is known of him, or be forgotten: what people may ask for under laws such as the GDPR. [Fields](guide/rights.md#fields-only-some-see), [forgetting somebody](guide/accounts.md#what-is-known-of-him-and-forgetting-him)

![Personal and secret data](guide/figures/personal.svg)

## Several databases (data sources)

Several data sources in one system: its own data lies in its own PostgreSQL, and beside it stand as many other databases as you name, each another PostgreSQL, a MySQL or a MariaDB, whoever they belong to. Cargo features `sources` for PostgreSQL alone, `mysql` for all three. [How it is written](guide/sources.md)

![Several databases](guide/figures/sources.svg)

```rust
use roka::prelude::*;
use roka::sources::{MayWrite, Source};

const STOCK: Source<MayWrite> =
    Source::postgres("stock", "STOCK_URL", "The database of the warehouse").may_write();
const BOOKS: Source = Source::mysql(
    "books",
    "BOOKS_URL",
    "The books of the firm, only looked at",
);

pub fn app() -> App {
    App::new("shop", "1.0.0").source(STOCK).source(BOOKS)
}
```

`STOCK_URL` is set where the system runs: in the environment, or in `.env`. A MariaDB is put in by `Source::mysql` too. Which tables are listed, and who sees what of them, is said [record by record](guide/sources.md#records).

- **The rights are those given here**: who sees which records of the other database goes into the statement sent there.
- **Only looked at, unless you say `.may_write()`**: without it what writes does not compile, and the connection itself only reads.
- **Asked as your own tables are**: pages, filters, orders, search. Not there for them: groups, exports, real-time updates, the recycle bin.
- **Simulated in [a system for trying](#a-system-for-trying-the-sandbox)**, until somebody makes it real.
- **Not there**: a transaction over two databases, and any syncing by itself. A write there has its lines in the history, one before and one after, and is not in the transaction of your own change: what has to follow goes by a task.

## Data and files

### History: the audit log

For each change: who, by what way, by which grant, each field before and after; what was refused as well. Somebody who has the database itself could alter that log. For the kinds of record an administrator chooses (none at first) it is signed, so a line of the log that was altered, removed or added shows, and whoever looks after the system is told. [What that does not guard against](guide/traces.md#whether-it-was-altered). [How it is written](guide/traces.md)

![History](guide/figures/history.svg)

### Recycle bin: what was deleted

What is deleted moves to a recycle bin, whole, and comes back with its parts, files and shares. It is no longer in its own table, so lists and reports need no filter for it. [How it is written](guide/bin.md)

![What was deleted](guide/figures/bin.svg)

### Files and uploads

Uploads go to a folder or an S3 bucket ([tried with](#status)), large ones in parts that go on where they broke off, or by the browser straight into the bucket; a file is seen by who sees the record it is on. Photographs are turned upright, rid of the place they were taken at, and get a thumbnail. Set up a ClamAV and nobody gets a file before it was scanned; without one files are not scanned. [Uploads](guide/uploads.md), [where files lie](guide/files.md)

![Files](guide/figures/files.svg)

### Old records

Archiving: you say when a kind of record is done with, and after how many days it moves into a table beside, and after how many more into compressed blocks. The tables people work with stay small, and nothing is deleted by itself. Lists and `find` still find what is old; SQL of your own does not see what is compressed. [How it is written](guide/warm.md)

![Old records](guide/figures/old.svg)

## Background and live

### Tasks and schedules

Background tasks, batches, deadlines of a record and scheduled jobs (what cron would do) live in PostgreSQL, with the data they are about: no queue to run beside it. What fails is tried again, and in the end waits for a person. `serve` does them, a scheduled one once however many instances there are; times are said as every so long, daily, on working days, weekly or monthly, not in cron's own notation. [How it is written](guide/tasks.md)

![Tasks and schedules](guide/figures/tasks.svg)

### Live answers

Real-time updates: when something changes, the page gets the whole answer again, and only while it is still allowed to see it. One WebSocket carries all a page shows; a program that follows one thing uses SSE. Who else has the same record open is there too. [How it is written](guide/live.md)

![Live answers](guide/figures/live.svg)

### Notices, mail and languages

Notifications go to an inbox, by mail, or by a channel of your own such as texts, in the language of whoever gets them. A reminder stays until the thing is done. [How it is written](guide/notices.md)

![Notices, mail and languages](guide/figures/notices.svg)

## Integrations

### Webhooks, partners, Kafka and RabbitMQ

Webhooks go out signed and come in once each. Kafka and RabbitMQ are told with the change itself, and listened to. Each call to another system says whether it may be sent twice; one that may not is never sent again by itself. Cargo features `kafka` and `rabbitmq`. [Calls and messages](guide/outside.md), [webhooks in](guide/hooks.md)

![Webhooks, partners, Kafka and RabbitMQ](guide/figures/outside.svg)

### Tools for AI assistants (MCP)

A tool is a route you marked for assistants. Each person lets in his own assistant, which connects by MCP, and what it would change waits until that person says yes. Cargo feature `assistants`. [How it is written](guide/interface.md#a-route)

![Tools for AI assistants](guide/figures/assistants.svg)

## Running it

One program does it all: `serve` runs it, `env` writes every setting with what it is, `migrate` brings the tables up to date, `check` says what does not fit. [All commands](guide/commands.md), [what a deployment sets](guide/deployment.md), [what an administrator changes while it runs](guide/settings.md)

### More instances

Scaling out: start the same program again. What all must know lies in the database, and a setting or a role that was changed holds on all of them from the next request on. A cache can be shared in Redis (Cargo feature `redis`), and a slow program, a model or a converter, can [stay beside it](guide/beside.md) (`programs`). [How it is done](guide/instances.md)

![More instances](guide/figures/instances.svg)

### A new version, without downtime

A rolling update, with a proxy in front: `migrate --try` and `fits` say beforehand whether old and new can run side by side; then `migrate`, start the new one, wait until it is ready, have the proxy send to it, and tell the old one to hand over (`SIGUSR1`). [Tried on one machine so far](#status). [How it is done](guide/instances.md#one-after-another)

![A new version](guide/figures/handover.svg)

### Monitoring, logs and metrics

The system watches itself: whoever looks after it is told what is wrong, what it means and what to do first. Logs are JSON; traces and metrics go to OpenTelemetry (OTLP over HTTP): a request, its statements and its tasks are one trace, and profiles to pprof with the feature `profiling`. [Watching](guide/watch.md), [logs, traces, metrics](guide/traces.md#logs-traces-and-metrics)

![Monitoring](guide/figures/watch.svg)

### Attacks and overload

Every route is guarded from the start: rate limits, protection against CSRF, security headers. So is what goes out: circuit breakers, and no way into the inner network by an address somebody typed (SSRF). A flood of traffic is for the proxy in front. [What there is](guide/deployment.md#what-is-held-off-by-itself)

![Attacks and overload](guide/figures/guarded.svg)

### A system for trying: the sandbox

A second deployment of your own system for showing, teaching and testing. It is filled with made-up data and emptied whenever you like. Mail, webhooks, messages, other databases and each partner are simulated or real, as you choose for each; what a partner would answer, you write. [How it is written](guide/develop.md)

![A system for trying](guide/figures/trying.svg)

## While you write

### Mistakes, told early

Run `check`: it tells what does not fit in the settings, the routes and the tables, all of a kind at once. [What is told where](guide/README.md#what-says-that-something-is-written-wrongly)

![Mistakes](guide/figures/early.svg)

### Tests

`roka-testing` starts the whole system on a database of its own for each test, and asks it as a page would. [How it is written](guide/README.md#tests)

![Tests](guide/figures/tests.svg)

### Written by AI, or with it

Much of what makes code hard to get right for an assistant is that nothing says it is wrong. Here something does. Point yours to the guide, for example
in `AGENTS.md`:

```md
This system stands on Roka. Before writing, read https://github.com/ZhijieQ/roka/blob/main/guide/README.md and the page it names for the task.
After writing, run `cargo run -- check` and the tests.
```

## What it leaves out

| Not there | Instead |
| --- | --- |
| Pages, an admin site | yours to draw; the API for them is there |
| Another database for its own data | PostgreSQL only: its transactions, locks and notifications carry much of the above. Others can stand [beside it](#several-databases-data-sources) |
| A transaction over two databases, syncing two of them | a task that writes to the other one, and is tried again |
| An organisation chart, approvals | your modules; places within places carry the permissions for them |
| Backups | the tools of PostgreSQL, and a copy of the files; [compressed records in a bucket](guide/cold.md#in-a-cheaper-place) move there only once your backup says it has them |
| Many tenants in one database | one deployment for each |
| Changes by GraphQL | HTTP with JSON or [gRPC](guide/grpc.md) |
| Messages from page to page, both ways | live answers go one way; a WebSocket of your own is plain axum, mounted in a module |
| SAML, LDAP | a proxy between that speaks OpenID Connect, such as Keycloak |
| Ranked search, synonyms | a search engine beside it; lists find what holds the words |
| Service discovery, a mesh | one program, started as often as needed |
| Feature flags | [settings](guide/settings.md) that an administrator changes |

## Status

Roka is young, and altered every few days. Nothing is released yet: your `Cargo.lock` holds the commit you took, `rev = "…"` in `Cargo.toml` says it outright, and expect to change code when you take
a newer one. What to change, and what is new: [CHANGELOG.md](CHANGELOG.md).

Some of what is told here is only days old. Nearly all of it has tests; what those met, and what they did not:

| | Tried with | Not yet with |
| --- | --- | --- |
| gRPC | a client in Rust | clients in Go, Java or .NET; a proxy in front |
| SCIM 2.0 | the requests of its tests | Entra ID, Okta or another directory |
| Signing in here by a company's login (OIDC) | the stand-in of its tests | Google, Entra ID, Keycloak |
| Other systems signing people in by the accounts here | one client somebody else wrote, `openid-client` for Node | the tests of the OpenID Foundation; products that firms use |
| Its own database | PostgreSQL 18 each time, 16 now and then | |
| Other databases beside it | PostgreSQL 18, MySQL 8.4, MariaDB 10.11 | other versions |
| Files in a bucket | `versitygw`, which speaks S3 | the buckets of public clouds |
| Kafka, RabbitMQ, a shared cache, ClamAV | the real programs, in containers (Valkey for the cache) | long runs under load |
| Passkeys | a device made for its tests | real phones, readers and security keys |
| Tools for assistants (MCP) | the requests of its tests | the assistants people use |
| Traces and metrics sent out (OTLP) | a real OpenTelemetry Collector, and Grafana with Tempo and Prometheus behind one; away, slow and busy: one that is made up | https with a certificate of one's own |
| Several machines, a new version while people work | several instances on one machine | two real machines |

## Documentation

- [The guide](guide/README.md): how a system is written, and which page to read for what.
- [Calling](guide/calling.md): for whoever writes a page or a program that asks a system on Roka.
- [Commands](guide/commands.md) and [deployment](guide/deployment.md): for whoever runs one.
- Two whole systems: [a shop](examples/shop), and [sites with their sensors](examples/readings).
- [The crates](guide/README.md#the-crates): what each is, and `cargo doc` for what each call promises.

## Working on Roka

`cargo nextest run --workspace`, with a PostgreSQL at `APP_TEST_DATABASE_URL` (by default `postgres://postgres:dev@127.0.0.1:54339/postgres`), a Redis or
Valkey at `APP_TEST_CACHE_URL` and an S3 at `APP_TEST_S3_URL` for the tests of those.

Those that want another program, or only measure, are ignored until asked for, one after the other with nothing else on the machine: `cargo nextest run -p roka-tests --run-ignored only --no-capture -E 'test(brokers::)'`.

| Which | Needs |
| --- | --- |
| `brokers::` | a Kafka at `APP_TEST_KAFKA_URL`, a RabbitMQ at `APP_TEST_AMQP_URL` |
| `sources::` | a MySQL at `APP_TEST_MYSQL_URL`, a MariaDB at `APP_TEST_MARIADB_URL` |
| `viruses::` | a ClamAV at `APP_TEST_CLAMAV` |
| `load::`, `swift::` | nothing; with `--release`: requests a second by HTTP, and HTTP beside gRPC |

## License

[Apache-2.0](LICENSE)
