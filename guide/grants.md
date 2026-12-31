# Grants: given and taken, held back, by which, standing in for somebody

What a permission, a place and a role are, and how it is asked: [rights](rights.md).

## Giving and taking by code

Whatever the caller holds, for the code has decided it:

| Do | Call |
| --- | --- |
| give a role | `tx.grant(account, &MANAGER, STORE.at(store))`, or `Scope::Everything` |
| take one, take all | `tx.take_role(account, &MANAGER, scope)`, `tx.take_all(account)`, which says what they were |
| share one record | `tx.share(account, id, &[VIEW], until)`; needs `.shareable::<T>()` and a `may` in its rule |
| take that back | `tx.unshare(account, id)`, `tx.unshare_all(id)` |

As the caller would, and only as far as he may: `roka::permissions::give_as_caller(tx, account, &given)`. There is one grant of a role in a place:
given again it takes the place of what was there. Given by somebody it may begin later (`begins_at`) and end (`until`): it counts from the moment and to
the moment, and what is open is answered again then.

## Holding back for a time

```rust
let held_back = tx.pause(account, None, "looked into").await?;
let one = tx.pause_role(account, (&MANAGER, STORE.at(store).into()), Some(until), "a certificate ran out").await?;
tx.go_on(one.id).await?;
```

- Nothing is taken back, so nothing has to be given again: of a role in a place, or of all he holds, it does not count until then or until `go_on`.
  He still signs in and sees what is his own; to shut him out is `tx.shut_account`.
- There may be several, each for its own reason: it counts when none is left. Given anew meanwhile, by whomever, it stays held back.
- `/api/pauses` is the same by hand, for whoever may give those roles, and to have them count again, for as long.

## By which grant, and on which day

- What a handler answers with by `tx.open(id)` tells whoever did it by which grant (`by`), beside `can`; an answer of another shape takes `tx.by(id)`, or
  `tx.by_first()` where nothing was locked, in a field of type `roka::core::By`. He gets id, role, where, until when and who gave it; for somebody he
  stands in for only `for_id`, role and where; with a key all but who gave it. `GET /api/audit` has the whole for each line, stand-in and key too.
- `tx.by_right(id)` gives the same as ids, to be kept with the record in fields of type `Vec<Id<Grant>>` and `Option<Id<Account>>`: `grants`, and `of`, whom he
  stands in for; `tx.by_first_right()` where nothing was locked. None where it took no grant: over his own, by a share, for the system.
- Of several that would each have let him it is the tightest: over his own before in a place before over everything; in fewer places; in the place alone; whose role
  gives less; that ends sooner; that was given first. Where no single one would, all that did it together.
- A grant that is over keeps its id and says what it was (`GET /api/grants/{id}`): one given anew is another.
- What somebody held at a moment that has passed: `GET /api/held?account=…&at=…`, or in code `permissions.held_then(db, account, at).await?` of the
  `Arc<Permissions>` that `db.shared()?` gives, and of that `.reach(REFUND.name).covers(STORE.at(store))`; what he had by standing in is in `.stands_for()`. Single shares are not in it. It is known for as long as the audit is kept.

## Standing in for somebody

```rust
let who = InPlaceOf { by: deputy, whom: away };
let one = tx.stand_in(who, &[&MANAGER], from, until).await?;
```

For that time the deputy may do beside his own what the other may by these roles; nothing is copied. People do it themselves at
`/api/stand-ins`, and `GET /api/stand-ins/roles` says which roles they may choose from; the call is for a system that has its own rules for who stands in. `tx.stand_in_over(one.id)` ends it before.

- Nothing is to be written for it: rules, operations, `can`, lists and `who_may` go by it. His own right is asked first; then, of each he stands in for, the
  whole of the rule, with that one's rights alone.
- `owned()` and `is_caller()` are the one he acts for only within what `may` gives over "his own"; within `not(…)` they are both of them, so
  `may(REFUND).and(not(owned()))` lets nobody pass his own by standing in, nor that of the other.
- `tx.by_right(id).of` says after `lock` for whom this was done, none where by his own right. The audit and the history have it by themselves: `account_id` by whose right, `acting_id` who did it.
- What must be his own right: `by_himself(rule)`, `db.caller().own_reach(REFUND)`.
- Keys, webhooks, sources, assistants and who looks as another have nothing of it. It hands on nothing: no grant, no share, no standing in for him in turn.

## Told to the modules

What waits for somebody who may do it, and what a module keeps of who may do what, is looked at anew when it hears `RightsChanged`:

```rust
.hears(|tx: Tx, it: Arc<RightsChanged>| async move {
    // what waits for one of `it.accounts`, in one of the places of `it.over`: whether `who_may(&tx, id, approving())` still finds somebody
    Ok(())
})
```

| Field | Says |
| --- | --- |
| `accounts` | whose: who holds it, then those who stand in for him now; none: everybody who has one of the `roles` |
| `roles` | by which; none: all he has |
| `over` | over what; none: wherever he has them |
| `because` | `GrantBegan`, `GrantEnded`, `StandInBegan { whom }`, `StandInEnded { whom }`, `PauseBegan`, `PauseEnded`, `RoleChanged` |

- It is told when all is written: `who_holds` and `who_may` answer by what is so from now on. It does not say whether anything is different in the end, for he may have the same by another grant.
- What a person or the code does is told in the same transaction, and who refuses undoes it. What begins or ends by the clock is told at that moment by a task, which nobody can refuse: a refusal there waits for a
  person, as of any [task](tasks.md). What is taken back before its time is told then, and not again.
- A role that a new version of the program brings otherwise is told of by a task once it runs.
- Not of these: an account that is shut out, let in or closed ([`Leaves`, `Returns`](accounts.md)), a record shared with somebody, a place that is now within another.
