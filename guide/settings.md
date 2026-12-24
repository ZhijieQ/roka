# Settings: of the deployment, and while it runs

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
| let each ask faster, or work on more requests at once | `APP_RATE`, `APP_BURST`; `APP_MAX_REQUESTS`, `APP_BUSY_WAIT`. Each instance counts for itself |
| say what an instance does | `APP_DOES`: `requests`, `rounds`, and how many tasks of each lane at once: `io=8`, `memory=1`, `cpu=4`, `heavy=2` |
| sign in elsewhere, by a link, by a code | `APP_OIDC` and what it names; `APP_MAIL_SIGN_IN`; `APP_TEXT_SIGN_IN`, with a channel that `texts()` |
| keep files in a bucket, share a cache, talk by Kafka or RabbitMQ | `APP_FILES`, `APP_CACHE_URL`, `APP_STREAMS_URL`: the last two with the feature `redis`, `kafka` or `rabbitmq` |

## While it runs

```rust
pub const MOST_ITEMS: Setting<i32> = Setting::new("orders.most_items", "Most items in one order", || 50).least(1).most(1000);
```

- The module says `.setting(&MOST_ITEMS)`, or reading it is an error; code reads `tx.setting(&MOST_ITEMS, Some(STORE.at(store))).await?`, with `None` for everything.
- `.least`, `.most` are told to whoever sets it; `.fits(|value| …)` is not, so say in its text what fits.
- One amount for each currency: `Setting<Each>`, read by `tx.setting_in(&setting, place, &money)`.
- `App::usual(&setting, value)` gives a setting of somebody else another usual value in this system.

## What the system itself has

- `App::share(it)` keeps one of a type; `tx.shared::<T>()` gets it. One made of settings, or that takes a while: `App::share_made(|with| async move { … })`, with
  `with.setting(&KEY)` and `with.shared::<T>()`; where it fails the program does not start.
- `App::command(roka::Command { usage, about, run })` adds a command.
- `App::language("de")` is the language where nobody says one.

## Calls to addresses people type

`cx.shared::<roka::calls::Outgoing>()?`: `.check(address)` when it is typed, `.send(Request::post(address, body))` to call it (`roka::calls::Request`), with
`.header`, `.within`, `.most`. It reaches no inner network; tests let their own machine through by `APP_OUTGOING_ALLOW`.
