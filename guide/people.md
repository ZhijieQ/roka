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
| who may do this to a record, to tell them | `roka::permissions::who_may(db, id, rule)` |
| who holds it over everything, where there is no record yet | `roka::permissions::who_holds(db, REFUND)` |

## Giving and taking by code

Whatever the caller holds, for the code has decided it:

| Do | Call |
| --- | --- |
| give a role | `tx.grant(account, &MANAGER, STORE.at(store))`, or `Scope::Everything` |
| take one, take all | `tx.take_role(account, &MANAGER, scope)`, `tx.take_all(account)`, which says what they were |
| share one record | `tx.share(account, id, &[VIEW], until)`; needs `.shareable::<T>()` and a `may` in its rule |
| take that back | `tx.unshare(account, id)`, `tx.unshare_all(id)` |

As the caller would, and only as far as he may: `roka::permissions::give_as_caller(tx, account, &given)`.

## Accounts by code

- `tx.add_account(&new)`, a `roka::accounts::NewAccount`, gives the account, and a link to set a password by where no address takes one; `tx.shut_account(account)`,
  `tx.close_account(account)`.
- `roka::accounts::invite_to(tx, address, on_behalf_of)`, `roka::accounts::uninvite(tx, address)`. The route that calls it is guarded by you: its answer says
  whether the address has an account.
- What of a person goes with him: `Module::hears` with `Leaves`, `Departure` says how. What you keep of him beside his records:
  `Module::personal(name, about, export)`; what stays for a reason, `Module::personal_stays(name, about, why)`.
- Somebody's address was shown to be his: hear `Verified`.
- The account that calls: `db.account()?`.
- Whoever holds `accounts.look_as` sees the system for an hour at most as somebody else does who holds no more than he, and changes nothing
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
