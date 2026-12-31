# What a deployment sets, and what the system has for itself

## Of the deployment

```rust
pub const SUPPORT_MAIL: EnvSetting = EnvSetting::new("SHOP_SUPPORT_MAIL", "Where customers write to").optional();

let mail = tx.env(&SUPPORT_MAIL)?;           // an Option<String>; a context and a Job have it too
```

`App::setting(SUPPORT_MAIL)` puts it in: it is read, checked and shown by `env` with Roka's. Without `.optional()` the system does not start where it is
not set. `.secret()` is never shown.

Each can come from a file: the same name with `_FILE` after it says which (`/run/secrets/mail`), and what stands in it is read. Set both ways, it does not start.

Roka's own, with what each is when it is left out, are all told by `env`. Those one looks for first:

| To | Set |
| --- | --- |
| say who may have an account, ask a second factor of all, how long a session lasts | `APP_REGISTRATION`; `APP_SECOND_FACTOR`; `APP_SESSION_IDLE`, `APP_SESSION_LONGEST`: [how](login.md#what-is-there-by-itself) |
| send mail | `APP_SMTP_URL`, `APP_SMTP_FROM` |
| send traces and metrics to a collector | `APP_OTLP_ENDPOINT`, `APP_OTLP_HEADERS`: [how](traces.md#logs-traces-and-metrics) |
| have reports read a replica | `APP_DATABASE_URL_REPORTS`: [how](database.md#reports-and-a-copy-that-follows) |
| have the program give the pages too | `APP_WEB_DIR`: the folder of what was built, with its `index.html`; `APP_WEB_OTHERS` for those of the version before |
| let pages of another address call it | `APP_CORS_ORIGINS`: with a token, never by the cookie |
| let each ask faster, or work on more requests at once | `APP_RATE`, `APP_BURST`; `APP_MAX_REQUESTS`, `APP_BUSY_WAIT`. Each instance counts for itself |
| say what an instance begins with | `APP_DOES`: `requests`, `rounds`, how many tasks of each lane at once (`io=8`, `memory=1`, `cpu=4`, `heavy=2`, [your own](tasks.md#tasks)), and how many of a [program beside it](beside.md): [altered while it runs](instances.md#what-each-machine-does) |
| call a machine by a name that stays | `APP_MACHINE` |
| let the programs beside it hold more or less | `APP_BESIDE_MEMORY` |
| let it see how much room the database has left, before it puts aside [what is old](warm.md) | `APP_DATABASE_DISK`: a folder on that disk |
| take larger files, or have more of one person's that no record has | `APP_FILES_LARGEST`, `APP_FILES_LOOSE` |
| have browsers put large files into the bucket themselves | `APP_FILES_BROWSER`: [how](uploads.md#large-ones) |
| keep the files of what is old, and [what is pressed](cold.md#in-a-cheaper-place), somewhere cheaper | `APP_FILES_COLD` |
| have what people send looked at for viruses | `APP_FILES_CLAMAV`: [how](virus.md) |
| keep files somewhere else than until now | `files copy` and `APP_FILES_WAS`: [how](files.md) |
| have a service outside simulated in the real system, or say which addresses of one for trying are the other side's for tests | `APP_SIMULATED`; `APP_TEST_ACCOUNTS`: [how](develop.md#services-outside) |
| no passkeys | `APP_PASSKEYS=off`: none can be added, and those there are open nothing |
| sign in elsewhere, by a link, by a code | `APP_OIDC` and what it names; `APP_MAIL_SIGN_IN`; `APP_TEXT_SIGN_IN`, with a channel that `texts()` |
| keep files in a bucket, share a cache, talk by Kafka or RabbitMQ | `APP_FILES` ([how a bucket is written](files.md)), `APP_CACHE_URL`, `APP_STREAMS_URL`: the last two with the feature `redis`, `kafka` or `rabbitmq` |

## What the system itself has

- `App::share(it)` keeps one of a type; `tx.shared::<T>()` gets it. One made of settings, or that takes a while: `App::share_made(|with| async move { … })`, with
  `with.setting(&KEY)` and `with.shared::<T>()`; where it fails the program does not start.
- `App::command(roka::Command { usage, about, run })` adds a command.
- `App::language("de")` is the language where nobody says one.

## What is held off by itself

Nothing of this is to be written; it holds for every route.

| Against | What there is |
| --- | --- |
| a page of another site that uses his cookie (CSRF) | what changes something is taken from the same site only: 403 `cross_site`. The cookie is one no script reads, sent by HTTPS alone and not with what another site posts |
| scripts and frames of others | a Content-Security-Policy, `nosniff`, no frames but for one's own PDF. The header that holds browsers to HTTPS is for the proxy in front |
| guessing passwords | an account and a network wait after so many wrong ones: [signing in](login.md) |
| one who asks too much | 20 a second and 100 at once for each caller, five times that for a network nobody is signed in from: 429 with `Retry-After` |
| more than it can do | so many requests at once, a short wait, then 503 `busy`; what changes something goes before what only looks. A request that comes slowly holds no place, and has a minute once it is there. Pages that listen are worked out anew at a quarter as many places of their own, each in its turn, and are never `busy` |
| a body that is too large | 2 MB, unless the route says otherwise |
| addresses people type that lead inside (SSRF) | [below](#calls-to-addresses-people-type) |
| another system that is slow or down | each call has a time, tries again only what may be done twice, and a breaker: [outside](outside.md) |
| who reads the database, or has a copy of it | sessions and keys are digests, passwords Argon2id; what is sealed needs `APP_KEYS`. `keys rewrap` seals anew after a change of keys |

It does not hold off a flood: that is for the proxy, or what stands before it. Each instance counts for itself, so with three somebody has up to three times as much.

## A proxy in front

- `APP_CLIENT_IP_HEADER` names the header in which it writes where a request comes from.
- It lets go of a connection nobody uses before the program does, which keeps one for two and a half minutes (`roka::web::KEPT`). Where the program closes first while the proxy
  is sending, that request is lost, and a proxy sends nothing again that alters something: 502. Caddy (two minutes) and nginx (one) do so as they are; Envoy, with an hour, is told to
  let go sooner.
- It passes on WebSockets ([live answers](calling.md#many-live-answers-over-one-line)), and HTTP/2 where the system is called by [gRPC](grpc.md).
- To stop, the program first says so: `/readyz` answers 503 and each answer has `Connection: close`, for `APP_DRAIN`; then it takes no new connection.

## Calls to addresses people type

`cx.shared::<roka::calls::Outgoing>()?`: `.check(address)` when it is typed, `.send(Request::post(address, body))` to call it (`roka::calls::Request`), with
`.header`, `.within`, `.most`. It reaches no inner network; tests let their own machine through by `APP_OUTGOING_ALLOW`.
