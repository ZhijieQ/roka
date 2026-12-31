# Accounts: made by code, guests, what is known of somebody, what pages remember

How somebody signs in: [login](login.md). What programs of others hold: [keys](passes.md).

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
  `Module::personal(name, about, export)`, where `db.unchecked(why).all_his(account, table, sql)` finds also what is old or was deleted; what stays for a reason, `Module::personal_stays(name, about, why)`.
- Somebody's address was shown to be his: hear `Verified`.
- What somebody may do is another than before, by a person or by the clock: hear [`RightsChanged`](grants.md#told-to-the-modules).
- Whoever holds `accounts.manage` puts right what another who holds no more than he signs in by: `PUT /api/accounts/{id}/username`, `/email`, `/number`. It is there at
  once, but nobody gets back in by the address or signs in by the number before it is shown to be his: by the letter that goes to the address, by a code he asks for
  himself. He is told by whom, and so is the address before; to do more then, hear `roka::accounts::SetRight`.
- The account that calls: `db.account()?`.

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

Somebody who tries a system for trying needs no such account: he is a person there, may be handed a password as well, and sits in the seats of those who are made up
([a system for trying](develop.md)).

## What is known of him, and forgetting him

| | |
| --- | --- |
| `POST /api/me/known` | all the system knows of him, as JSON: his account, sessions and notices, what he did (the last ten thousand), of each record about him the fields that are personal, and what modules keep. `POST /api/accounts/{id}/known` gives it to whoever holds `accounts.manage` |
| `GET /api/me/close` | what would go, what would be emptied, and what stays and why |
| `POST /api/me/close` | closes his account. Login, address, passwords and sessions go, fields marked personal are emptied in the records about him, older ones that were put aside too, and in the audit; the records stay, and so does the number of the account |

Which fields are personal, and what a module keeps beside, is said once ([by code](#accounts-by-code), [data](data.md)); all three go by it. Not reached: what others wrote of him in free text, files
he sent, what already went to other systems or lies in a backup. Somebody without an account of whom a record holds a name is for the module that keeps it:

```rust
let contact = tx.lock(id, may(EDIT)).await?;
tx.erase_history(&[id], &[Contact::name.into(), Contact::phone.into()]).await?;
tx.delete(&contact).await
```

- These fields of these records go from all the audit has of them, in this transaction, also where it was put aside or pressed. The rows of a kind that belong to a record are one such field: `InHistory::parts::<Line>()`.
- What is written of this very operation has nothing of them either, and says which went (`roka.erased` in its detail), who did it and when. All else stays as it was written, and what was chosen to be [proved](traces.md) agrees.
- One of them that lies in [the bin](bin.md) goes from there for good, and one deleted in the same transaction does not come into it.
- What the record itself says now is yours to empty or to delete. What you noted beside (`Tx::note`), told in a notice, or gave to a task is not reached: say the id there, not the name.
- An answer that is kept for the same request is there for a day, for whoever sent it: give nothing back of what was erased.
- At most 100 records at once, and no field by which it is judged who sees them: who is told that one was deleted is known by what the audit has of it.

## What pages remember for him

How it all looks to somebody, which of two views he has a list in: small things of his pages that are to be there at any computer.

- `GET /api/me/kept` gives all of it, `{"of": "…", "values": {"dress": {"style": "ink"}, "ways/orders": "table"}}`. The names and what is in
  them are the pages' own; Roka looks at neither.
- `PUT /api/me/kept {"of": "…", "values": {"ways/orders": null}}` with those that are another now; `null` takes one away, what is not named stays. `of` is what the answer said: a
  409 `kept_of_another` where somebody else has signed in there since.
- It is his own where he looks as another too, or sits in the seat of one, and can be changed then. It stays when a system for trying is emptied.
- A name has up to 100 bytes, one of them 16 KB, an account 200 of them and 256 KB; beyond that a 422 `kept_too_large`, and nothing of what was sent is kept.
- Nobody else sees it, it is in no list and not in the audit: what others work with is a record.
