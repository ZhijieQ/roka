# Settings: of the deployment, and while it runs

## Of the deployment

```rust
pub const SUPPORT_MAIL: EnvSetting = EnvSetting::new("SHOP_SUPPORT_MAIL", "Where customers write to").optional();

let settings = tx.shared::<roka::Settings>()?;
let mail = settings.get(&SUPPORT_MAIL);      // an Option<&str>
```

`App::setting(SUPPORT_MAIL)` puts it in: it is read, checked and shown by `env` with Roka's. Without `.optional()` the system does not start where it is
not set. `.secret()` is never shown.

## While it runs

```rust
pub const MOST_ITEMS: Setting<i32> = Setting::new("orders.most_items", "Most items in one order", || 50).least(1).most(1000);
```

- The module says `.setting(&MOST_ITEMS)`; code reads `tx.setting(&MOST_ITEMS, Some(STORE.at(store))).await?`, with `None` for everything.
- `.least`, `.most` are told to whoever sets it; `.fits(|value| …)` is not, so say in its text what fits.
- One amount for each currency: `Setting<Each>`, read by `tx.setting_in(&setting, place, &money)`.
- `App::usual(&setting, value)` gives a setting of somebody else another usual value in this system.

## What the system itself has

- `App::share(it)` keeps one of a type; `tx.shared::<T>()` gets it.
- `App::command(roka::Command { usage, about, run })` adds a command.
- `App::language("de")` is the language where nobody says one.

## Calls to addresses people type

`cx.shared::<roka::calls::Outgoing>()?`: `.check(address)` when it is typed, `.send(Request::post(address, body))` to call it (`roka::calls::Request`), with
`.header`, `.within`, `.most`. It reaches no inner network; tests let their own machine through by `APP_OUTGOING_ALLOW`.
