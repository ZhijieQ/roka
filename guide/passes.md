# Keys of it that others have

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
