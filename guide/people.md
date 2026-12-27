# People and permissions: accounts, roles, who may what

## Permissions, places, roles

```rust
pub const STORE: Place = Place::new("store");
pub const REFUND: Permission = Permission::new("orders.refund", "Give the money of an order back").in_places(&[STORE]);
pub const MANAGER: Role = Role::new("store_manager", "Store manager", &[REFUND]);
```

- `.in_places` names the kinds of places it can be held in beside over everything; `.in_any_place()` for what knows none itself.
- The module says `.role(MANAGER)`, `.place(STORE)`; `.nested_place(SITE, "SELECT id, parent_id FROM sites")` where they are within
  others. Whoever moves one asks `tx.may_lie_within(SITE.at(id), parent).await?` first and says `tx.places_moved()` after.
- A permission in no role and at no route: `Module::permissions`. A role for programs: `.for_programs()`.
- Who sees a record and who may do what stands with the record: `visible()`, `operations()` ([data](data.md), [interface](interface.md)).

| Ask | By |
| --- | --- |
| over this record | a rule in `find`, `lock` or an `Operation` |
| over a place, before a record is made | `tx.require(REFUND, STORE.at(store))` |
| of a kind that is in no place | `tx.require_everywhere(MANAGE)` |
| for what hangs on no data | `tx.require_anywhere(MANAGE)` |
| who may do this to a record, to tell them | `roka::permissions::who_may(db, id, refunding())`: by an operation, all of which has to hold, or a rule |
| who holds a permission or a role in a place, or over everything, where there is no record | `roka::permissions::who_holds(db, REFUND, STORE.at(store))`, `who_holds(db, &MANAGER, Scope::Everything)` |
| what others hold | `callers(db, &accounts).await?` of the `Arc<Permissions>` that `db.shared()?` gives: a `Caller` each, `.reach(REFUND)`, `.held.has(MANAGER.name)` |
| whether nobody is there who may do it | `nobody_holds(REFUND, [])` in a rule (below) |

The tables and functions of the schemas `roka` and `roka_…` are no interface: another version has others. What is asked of them is asked by these;
where this guide has a migration write into one, that one stays.

What only one may do, and another where that one is not there, is said in the rule itself, so `can`, lists and `who_may` go by it:

```rust
pub const APPROVE_INSTEAD: Permission = Permission::new("orders.approve_instead", "Approve orders where no manager is").in_places(&[STORE]);

fn approving() -> Operation<Order> {
    let nobody = nobody_holds(APPROVE, [Order::made_by.into()]);        // but who made it: he may not, so he counts for nobody
    let his = may(APPROVE).and(not(Order::made_by.is_caller()));
    Operation::new("approve", his.or(may(APPROVE_INSTEAD).and(nobody)))
}
```

Counted is who is active and holds it over the record in any way, his pauses taken into account; not the administrator, who holds everything and is always there. A
page that is open is not told anew because somebody was given it or lost it: what decides, the lock, asks again.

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
`/api/stand-ins`; the call is for a system that has its own rules for who stands in. `tx.stand_in_over(one.id)` ends it before.

- Nothing is to be written for it: rules, operations, `can`, lists and `who_may` go by it. His own right is asked first; then, of each he stands in for, the
  whole of the rule, with that one's rights alone.
- `owned()` and `is_caller()` are the one he acts for only within what `may` gives over "his own"; within `not(…)` they are both of them, so
  `may(REFUND).and(not(owned()))` lets nobody pass his own by standing in, nor that of the other.
- `tx.by_right(id).of` says after `lock` for whom this was done, none where by his own right. The audit and the history have it by themselves: `account_id` by whose right, `acting_id` who did it.
- What must be his own right: `by_himself(rule)`, `db.caller().own_reach(REFUND)`.
- Keys, webhooks, sources, assistants and who looks as another have nothing of it. It hands on nothing: no grant, no share, no standing in for him in turn.

## Two steps by two people

Who took the payment of an order does not give the money back, and who made it does not approve it. Said once, of the kind:

```rust
fn apart() -> &'static [(&'static str, &'static str)] {
    &[("payment", "refund"), (MADE, "approve")]
}
```

Each is the name of one of its `operations`, or `MADE`: that he made the record, by whichever call. The rest follows: whoever did the one is refused the other,
whichever came first (403 `done_by_the_same`); an opened record shows it with that code; `can=` of a list and `who_may(db, id, refunding())` leave him out.

- Who does it in place of somebody else did it as both, and where he comes to do the other in his place, neither of the two may have done the one. His assistant is he.
- What the system does by itself nobody did, and it is not asked of it. A lock by a rule alone (`tx.lock(id, may(REFUND))`) is no step and asks for none.
- Done is what was locked for a step in a transaction that then changed something. It stays so: also where it was undone since, or done again by another.
- Who did which is written in the same transaction, beside the audit, and stays as long as the record does: what `audit.keep_days` takes away takes nothing from it.
- Of records that were there before this was said nobody knows who did what, and they are not held back. A migration says it, from their own fields or from the audit:

  ```sql
  INSERT INTO roka.step (kind, record_id, step, account_id)
  SELECT 'order', id, 'made', made_by FROM shop.orders WHERE made_by IS NOT NULL ON CONFLICT DO NOTHING;
  ```

- That a record is about him, whoever wrote it, is another thing, and stays in the rule: `may(APPROVE).and(not(owned()))`.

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

## Other ways in

- A platform that does not speak OIDC: implement `roka::accounts::Vouches`: `issuer`, what people are tied to, always the same; `way`,
  where to send him; `who`, who he is who comes back. Give it by `App::login(|settings| Ok(settings.get(&CHAT).map(|_| Elsewhere { … })))`, a
  `roka::accounts::Elsewhere`, none where its settings are not set; the button, the addresses and the ties are Roka's.
- Links by something else than mail: `App::deliver(Arc::new(…))`; the link of a `Message` is a `Secret`: hand it to a task as it is, and open it with
  `cx.reveal(&link)?` where it goes out.
- Codes to telephones: a `Channel` that `texts()` ([traces](traces.md)); `roka::accounts::number_of_account(cx, account)` gives a number to a channel.

## Fields only some see

`hidden` and `covered` stand in `fields_seen()`; an `Option<Sealed>` field is read by a `get` of its own that calls `db.reveal(Order::phone, id, rule)`, `.confirmed()`
where it is worth that. Name the operation `see_phone` and the opened record says who may.

A field that is `hidden` is an `Option` in the struct, for whoever reads one may not see it; its column may be `NOT NULL` all the same. A list may be narrowed, put in
order and viewed by it (`.filter`, `.sort`, `.view`): it goes by what each sees, so where he does not see the field a filter and an order take it as empty and a view leaves the record out, and he finds nothing out by asking. Who
sees it of some records only and orders by it has all he sees put in order at each page, for no index has that order; who sees it of all or of none does not pay. By a
`covered` one no list goes, and `.search` takes neither.
