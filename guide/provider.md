# Other systems sign people in by their accounts here

With the feature `provider` a system on Roka is an OpenID Connect provider: another system sends people here to sign in, and is told who they are.
Nothing is open before the first system is put down, by whoever holds `provider.manage`.

## What the system does for it

- Answer `core::WhoTheyAre`, so that others are told what people are called and which groups they are in:

```rust
use roka::core::{Known, OneGroup, WhoTheyAre};

async fn who_they_are(db: Reader, asked: WhoTheyAre) -> Result<HashMap<Id<Account>, Known>> { … }

Module::new("staff").answers(who_they_are)
```

  `groups` begins with the one he is in, then those it is within. Without an answer nobody has a name or a group for others, and no system can be opened to a group.
- Three pages: `/let-in` asks him, where there is something to ask; `/let-out` asks whether he signs out here too; and one for whoever puts systems down.
  Without a page of its own a system has nowhere to send people who have not signed in yet.

## What pages ask

| Page | Comes with | Asks |
| --- | --- | --- |
| `/let-in` | all the other system asked for, or `wrong`: a code, and nobody is sent on | `GET /api/oauth/authorize` with the same query: who asks, what it is told (`tells`), whether he `may`, whether there is anything to ask (`asks`; if not, say yes at once) |
| | | `POST /api/oauth/authorize`, `POST /api/oauth/authorize/no` with the same as JSON, `max_age` and `asked_at` as numbers: go to `redirect` |
| `/let-out` | `client_id`, `post_logout_redirect_uri`, `state`, or `done` | `POST /api/oauth/sign-out/yes`: go to `redirect` where there is one |
| for who puts them down | | `/api/oauth/systems` |
| his own settings | | `GET /api/me/systems`, `DELETE /api/me/systems/{id}` |

## What another system is given

Its `client_id`, its secret, and the issuer: `APP_PUBLIC_URL`. All else it reads at `/.well-known/openid-configuration`.

- The authorization code with PKCE (S256), always; no implicit flow, no password grant. The address to go back to is compared letter by letter.
- A client with a secret shows it in the `Authorization` header or in the form; a public one has none.
- `openid`, `profile`, `email`, `offline_access`. `sub` is the account and never changes; `email` only where it is verified; `groups`, `group_ids`, `roles` only where
  whoever put the system down said so.
- An id token and an access token live ten minutes; the access token opens `/api/oauth/userinfo` and nothing else. A refresh token is good once, and one that comes twice ends all of that sign-in.
- Whoever is shut out, signs out or takes it back is out there too: refresh is refused at once, and the system is told by back-channel logout, where it gave an address. That is a
  service outside, `provider`: in a system for trying it is [simulated](develop.md#services-outside).

`keys renew-signing` signs by another key at once and lets go of all before: for when one got out.

Tried until now with one client of others, `openid-client` for Node; the tests of the OpenID Foundation have not been run against it.
