# Accounts: made by code, other ways in, keys that others have

## Accounts by code

- `tx.add_account(&new)`, a `roka::accounts::NewAccount`, gives the account, and a link to set a password by where no address takes one; `tx.shut_account(account)`,
  `tx.close_account(account)`.
- A link somebody gives for another's account opens only while he holds all the account holds, for as long: when it is used he is weighed
  again, and else it is refused (`link_outgrown`). Where your code gives the new account a role that he who calls has not,
  `tx.link_opens_to(account, &[&MANAGER])` leaves that role out of it.
- `roka::accounts::invite_to(tx, address, on_behalf_of)`, `roka::accounts::uninvite(tx, address)`. The route that calls it is guarded by you: its answer says
  whether the address has an account.
- Who was shut out and is let in again: `Module::hears` with `Returns`.
- What of a person goes with him: `Module::hears` with `Leaves`, `Departure` says how. What you keep of him beside his records:
  `Module::personal(name, about, export)`; what stays for a reason, `Module::personal_stays(name, about, why)`.
- Somebody's address was shown to be his: hear `Verified`.
- Whoever holds `accounts.manage` puts right what another who holds no more than he signs in by: `PUT /api/accounts/{id}/username`, `/email`, `/number`. It is there at
  once, but nobody gets back in by the address or signs in by the number before it is shown to be his: by the letter that goes to the address, by a code he asks for
  himself. He is told by whom, and so is the address before; to do more then, hear `roka::accounts::SetRight`.
- The account that calls: `db.account()?`.
- Whoever holds `accounts.look_as` sees the system for an hour at most as somebody else does who holds no more than he, nor for longer, and changes nothing
  (`POST /api/accounts/{id}/look`). `db.account()?` is the other one then, `db.caller().acting` the one who looks. What a `get` shows only after
  `.confirmed()` stays shut to him.

## Guests

Somebody outside who tries a small part of it, with a name of his own and nothing else: an account of kind `guest` signs in with a username and a password that whoever
holds `accounts.manage` gives him (`POST /api/accounts {"kind": "guest", "username", "password"}`, `PUT /api/accounts/{id}/password` for another); no link, no letter.

- He is let in only where a route says so: `.for_guests()`, or `Module::axum_for_guests(access, router)` for a router of your own. Every other route that asks who one
  is refuses him (403 `not_allowed`, `guests_not_here`), one that is `PUBLIC` takes him for nobody. What you add later is shut to him until you say otherwise, and
  the description lists what is open (`x-for-guests`).
- He holds nothing, and nothing can be given to him or shared with him; `who_may` and `who_holds` never name him. `db.caller().guest` tells him from the others. What he
  may see is for `visible` to say, by `owner()` for example.
- Files: he opens what he sent himself, and what is attached to a record of a kind that says `const FOR_GUESTS: bool = true` and that he sees.
- No second factor is asked of him where the system asks one of all; one he set up himself is.

Who has an account of his own later ties the two: signed in as the person, by showing what the guest signs in by (`POST /api/me/pair`). From then on he goes on as the
guest and back without signing in anew (`POST /api/me/pair/switch {"to": "guest"}`), always in the session of the person. A session that began as the guest never
becomes the person's: he signs in as any person does, second factor and all (`sign_in_as_him`). Shut one, and the other goes on; the one who manages accounts takes them
apart by `DELETE /api/accounts/{id}/pair`. While he goes on as the guest `db.account()?` is the guest and `db.caller().switched` is set: nothing that wants
`.confirmed()` is done then (`switched`).

## Other ways in

- A platform that does not speak OIDC: implement `roka::accounts::Vouches`: `issuer`, what people are tied to, always the same; `way`,
  where to send him; `who`, who he is who comes back. Give it by `App::login(|settings| Ok(settings.get(&CHAT).map(|_| Elsewhere { … })))`, a
  `roka::accounts::Elsewhere`, none where its settings are not set; the button, the addresses and the ties are Roka's.
- Links by something else than mail: `App::deliver(Arc::new(…))`; the link of a `Message` is a `Secret`: hand it to a task as it is, and open it with
  `cx.reveal(&link)?` where it goes out.
- Codes to telephones: a `Channel` that `texts()` ([traces](traces.md)); `roka::accounts::number_of_account(cx, account)` gives a number to a channel.

## Keys of it that others have

Whoever made a key for a program while it held little would have by it what the program is given later. So each key, webhook and source of an account
has somebody who stands for it: who made it, or who said since that it stays. When the account is given more by hand (`POST /api/grants`, a permission
put into a role it has), each of these people has to hold that himself, for as long; else it is a 409 `passes_of_others`. Two ways on:

- Make it anew: take the key away and give another, change the webhook, set the source again.
- Send the same with `vouches_for`, the `id` of each in `about`: it stays, and whoever sent this stands for it from then on. The audit has it (`vouched`).

```json
{"account_id": "…", "role": "manager", "scope": "everything", "vouches_for": ["…"]}
```

Nothing is weighed as they are used: a key goes on working when who made it holds less, or is shut out. What code gives (`tx.grant`) is not weighed either.
`give_as_caller` is, and has no way to say that one stays: that is done at `/api/grants`.
A module of yours that hands out something of the kind answers `Passes`, and hears `Vouched`.
