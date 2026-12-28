# Signing in: by what, who may sign up, looking as somebody else

## What is there by itself

The addresses are under `/api/auth` and `/api/me`; the page is yours, and asks `GET /api/auth/ways` which buttons to show. `openapi` describes each.

| By | For it |
| --- | --- |
| a password | nothing: always there. From 8 letters on, none of the hundred thousand most used, none that holds his name; kept as Argon2id |
| a passkey | the feature `passkeys`, and an `APP_PUBLIC_URL` that is a name and no number; `APP_PASSKEYS=off` has none |
| a link by mail | `APP_MAIL_SIGN_IN=on` |
| a code by text | `APP_TEXT_SIGN_IN`, and a channel that `texts()` ([notices](notices.md)) |
| the company's login, Google and others that speak OpenID Connect | the feature `oidc`; `APP_OIDC=firm`, and `APP_OIDC_FIRM_ISSUER`, `APP_OIDC_FIRM_CLIENT_ID`, `APP_OIDC_FIRM_CLIENT_SECRET`. For SAML or LDAP put a proxy before it that speaks OIDC, such as Keycloak or Dex |

- Who comes by an account: `APP_REGISTRATION` is `closed` (whoever holds `accounts.manage` adds it), `invited`, or `open` (anybody signs up).
- The second factor is a passkey or a code of an app (TOTP), with ten codes to write down for the day it is lost. Each chooses for himself; `APP_SECOND_FACTOR=required` asks it of all.
- A browser gets a cookie, a device a token. Sessions lie in the database, so one that is ended is over with the next request; `APP_SESSION_IDLE` and `APP_SESSION_LONGEST` say how long one lasts.
  Each sees his own, and ends them.
- What matters asks him again that it is he: `.confirmed()` on a [route](interface.md#a-route).
- After ten wrong tries in a quarter of an hour an account waits, and so does a network after a hundred. What is answered never tells whether there is such an account.
- Keys for programs, and for scripts of one's own where `APP_OWN_KEYS=on`, have a last day and can be taken back: [keys that others have](passes.md).

## Other ways in

- A platform that does not speak OIDC: implement `roka::accounts::Vouches`: `issuer`, what people are tied to, always the same; `way`,
  where to send him; `who`, who he is who comes back. Give it by `App::login(|settings| Ok(settings.get(&CHAT).map(|_| Elsewhere { … })))`, a
  `roka::accounts::Elsewhere`, none where its settings are not set; the button, the addresses and the ties are Roka's.
- Links by something else than mail: `App::deliver(Arc::new(…))`; the link of a `Message` is a `Secret`: hand it to a task as it is, and open it with
  `cx.reveal(&link)?` where it goes out.
- Codes to telephones: a `Channel` that `texts()` ([notices](notices.md)); `roka::accounts::number_of_account(cx, account)` gives a number to a channel.

## Looking as somebody else

Whoever holds `accounts.look_as` sees the system for an hour at most as somebody else does who holds no more than he, nor for longer, and changes nothing
(`POST /api/accounts/{id}/look`). `db.account()?` is the other one then, `db.caller().acting` the one who looks. What a `get` shows only after
`.confirmed()` stays shut to him.
