# Roka

A framework in Rust for the backends of any kind of system, on PostgreSQL. A system says what data it has, what may be done with it
and by whom; signing in, roles and where they hold, the audit, a request sent twice done once, settings that change while it runs,
files, work in the background, telling other instances and other systems, retention and forgetting a person are done here, once,
for all of them.

| Folder | What it is |
| --- | --- |
| `crates/roka` | `App`: a system put together, its command line (`serve`, `prepare`, `migrate`, `admin`, `check`, `openapi`, `client`, `env`, `keys rewrap`, `tasks`, `ready`), its settings |
| `crates/roka-core` | Records and resources, rules that become SQL, permissions, roles and places (nested ones too), transactions, the audit, settings that change while it runs, retention |
| `crates/roka-schema` | What a value looks like as JSON, and whether one is so |
| `crates/roka-words` | What the program says to people, in their languages |
| `crates/roka-web` | Routes and modules: who may call what, a request sent twice, live answers, the OpenAPI description |
| `crates/roka-accounts` | Accounts, passwords, second factors (codes and passkeys), sessions, keys of programs, links by mail, OIDC |
| `crates/roka-permissions` | Roles and grants as data, and records shared one by one |
| `crates/roka-tasks` | Work done afterwards, in lanes, tried again, given up to a person |
| `crates/roka-mail`, `crates/roka-notices` | Letters; an inbox, and the ways each person chose |
| `crates/roka-files`, `crates/roka-cache`, `crates/roka-streams` | Files people send; what is kept for a while, in each instance and beside them; telling and hearing by Kafka or RabbitMQ |
| `crates/roka-macros` | The derives: `Record`, `Schema`, `Choice`, and `migrations!` |
| `crates/roka-testing` | A system on a database of its own for each test, its clients, a company's login and a device with passkeys |
| `crates/roka-database`, `crates/roka-guard`, `crates/roka-values`, `crates/roka-calls`, `crates/roka-telemetry`, `crates/roka-oidc` | What the rest stands on: PostgreSQL, keys, money and the clock, calls to others, traces and metrics, OIDC |
| `examples/shop` | Stores, products, orders and customers: the parts most systems have |
| `examples/readings` | Sites within sites and their sensors: many writes, live answers, other systems told |

## Begin

```sh
cargo run -p shop -- env > .env        # every setting, with new keys; put in the database's addresses
cargo run -p shop -- prepare            # the logins and the database, with APP_DATABASE_URL_ADMIN
cargo run -p shop -- migrate
echo "a long password" | cargo run -p shop -- admin ann@example.com
cargo run -p shop -- serve
```

`cargo run -p shop -- openapi` writes the description of the interface (OpenAPI 3.1), `cargo run -p shop -- client` a client for it in TypeScript.

## Write a system

[guide](guide/README.md): what to call for each task, with the calls checked against the source. `examples/shop` is a whole system.

## Tests

`cargo nextest run --workspace` with a PostgreSQL at `APP_TEST_DATABASE_URL` (by default `postgres://postgres:dev@127.0.0.1:54339/postgres`),
a Redis or Valkey at `APP_TEST_CACHE_URL` and an S3 at `APP_TEST_S3_URL` for the tests of those.
