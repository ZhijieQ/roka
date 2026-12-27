# What changed

What a system on Roka has to change in its code when it takes a newer commit, and what is new to it; the newest first. Nothing is released yet, so each part has a
date and no version.

## 2026-12-27

### To change

| Was | Is |
| --- | --- |
| `GET /api/history?…&after=`, its answer with `next` | `limit`, `cursor` and `around` as of a list, its answer with `next_cursor`, `prev_cursor` and `at` |
| a list narrowed by a field called `around` | another name |
| `client_id=` with nothing behind it, of a `Ref` that is never empty: 400 | those of which he does not see whom it names |
| `tx.attach(&order, &files, Some(&["application/pdf"]))` | `tx.attach(&order, &files)`, and the operation it was locked for says `.takes_files(&["application/pdf"])` |
| a handler that locks a record for an operation, changes it, saves it and answers with it opened | `operation("/api/orders/{id}", cancelling, cancel)`, where nothing else is done. It is called `orders.order.cancel` in the audit |
| two types of one name that are not the same, told as the client is written | the program does not start; two modules may each have one of that name |
| a type of a module is `Line` in the description and in the written client | `orders.Line`, by the name of its module, always; `client <module> …` writes a file for one module, without it |
| a field called `done` of a kind that has operations | another name: an opened record has who did which step there |
| `.keep(Order::placed_at, &KEEP, rule)`: old records are deleted | `.goes_warm(Order::placed_at, &WARM_AFTER, rule)`: they are put aside, where that is on. Nothing deletes records by itself |
| `accounts.most_passkeys` could be set for a place, and it counted for nothing | it is `for_all`: 422 `setting_is_for_all` |
| `audit.keep_days`, `notices.keep_days` and `notices.keep_sent_days`, after which these went; what went between the system and others went after 30 days | all of it stays. `audit.warm_after_days`, `notices.warm_after_days` and `hooks.warm_after_days` say when it is put aside. A setting saved under an old name counts for nothing |
| `Permissions::forget_before` | what grants, pauses and roles were stays |
| a kind with a field `old`, of a kind that has operations | another name: an opened record says there that it is old |
| a program begins without `migrate` having run where no migration is new | where what is put aside is another, it has to run again |
| ten wrong passwords in a quarter of an hour for each login of an account | ten for the account: its username, its address and showing anew that it is he count together. By a login that was not itself tried ten times the answer stays 401 `login_failed` meanwhile, even to the right password |
| `PUT` and `DELETE /api/settings/{name}` needed `settings.manage` at the door | they need what the module of the setting says; `settings.manage` where it says nothing |
| `setting.value: [before, after]` in the audit of a changed setting | `setting.was` and `setting.became`, each a list of one, empty where nothing was set |
| `Place::verify` | `Place::prove`, which says each step |
| the address of a bucket with something behind the `?` that is not `region=` or `bucket=`, or in the path of a store that takes it only in the host | the program does not start, and says what to write |
| the administrator is reminded of all there is | of what nobody else may do; a role that is given to him by name counts as anybody's |

### New

- `around=` of every list, an id or a value of what it is ordered by: what is before and behind that place, and a cursor for either way.
- `Listing::group(Order::customer_id)`: `group=customer_id&each=5` gives the list in groups, the one with the newest first, each with its first few and how many there are. It needs an index `(customer_id, id)`.
- A bucket is written by the address its store gives it, in the host too (`https://KEY:SECRET@files.s3.oss-cn-hangzhou.aliyuncs.com`), which some stores ask for; what a store does not take is told at the start, with what to write ([guide](guide/files.md)).
- `files try [<setting>]` does once all that is asked of a place files are kept in; `check` looks whether the places answer. What a store refuses is told with what to change. In code `Place::prove` and `Place::look`.
- A file that its place did not take is a 503 `file_not_kept` with `Retry-After`, no 500; one put straight into a bucket stays there and may be looked at again.
- `files copy <setting>` brings what a place keeps to another, a folder or a bucket, while the system goes on; `APP_FILES_WAS` and `APP_FILES_COLD_WAS` name the place before until `files clear` ([guide](guide/files.md)). In code `roka::files::moving`.
- What is old is put aside into a table beside its own, looked at as ever, and brought back ([guide](guide/warm.md)): `Module::goes_warm`, `/api/old`, `old=true` of a list, `old` of an opened record, `APP_DATABASE_DISK`, and `APP_FILES_COLD` for its files.
- `tx.unchecked("why").execute_on_both_sides(…)`: a statement that takes what is personal of somebody who goes out of what is old too, where `#[record(personal)]` does not reach it.
- Of several statements sent together (`try_join!`) the first that went wrong is told, whichever is heard first: it was now and then a 500 where it was a 409 `already_exists`.
- `operation(address, which, what_it_does)`: an operation of a record at its own address, with its name, its codes, the lock, the save and the answer from the operation alone.
- `Operation::signed()`: who did it and when is kept with the record; `done` of an opened record and `db.done(&ids)` tell it. `.undoes(["approve"])`: by this those steps come to nothing, for `apart` too.
- `Operation::takes_files(types)`: `can` of the record has `takes`, the types and the largest size; what is attached and detached is in the history of the record.
- `tells=can` of a list that has `.can([…])`: each row with what may be done with it.
- `Module::settings_by(PERMISSION)`: whoever holds it changes the settings of that module, where he holds it. `Setting::in_group(GROUP)`: under which head it is shown.
- `GET /api/settings` says `module`, `permission` and `group` of each, and of what is set also that of the places above his own; `GET /api/settings/{name}/changes`: who changed it, when, from what to what.
- The written client has `settings`, all there are.
- `Setting::for_all()`: no place has its own; `GET /api/settings` says `in_places` of each.
- `Length::WorkingDaysSet(&SETTING, place)`: so many working days as a setting says, for deadlines and reminders.
- `db.is_not_all()` in a live answer: something has happened that cannot be told yet, and it is asked again soon. `GET /api/changes` says so by itself where a long transaction of another holds changes back; they came only once something else was changed.
- `Module::goes_with(Remark::order_id)`: records that go when the one goes that they name, with their files, shares and what goes with them; `Module::along`: rows of no resource that name records of any kind.
- `Resource::AMONG`: several kinds in one table, alike in every column.
- `unshared(rule)`: without what holds only because one record was shared by itself.
- `Text::called(id)`: what a record is called when a notice is read, not when it was written; `Text::within(&text)`: a text in another.
- `GET /api/changes`, live: nothing is sent when only what he does not see has changed. It was an empty answer, which said that there was something.
- `GET /api/changes` tells once of a record that a change took from him (another place, another owner): what he keeps of it is to go. He was told nothing, and a page went on showing it.
- Two programs that migrate at once take turns where an index is made `CONCURRENTLY` too: one of them was ended as a deadlock. An index of which the making broke off is taken away and made anew; it stayed there, invalid, and was noted as made.
- `GET /api/audit` finds what was done rarely, and what one account did, by an index: two more on `roka.audit`, built while the system goes on.
- What waits for somebody is found by his own steps (`step_by_whom` on `roka.step`), however many others did.
- The client that is written lets go of what it follows as soon as the page is out of sight, where it came over http: a browser has six connections there for all its pages together.
- `Calendar::days(first, last)`: how many days are worked, both counted.
- `IsAccount` for a kind of person whose id is that of his account: `Id<Person>` is then good for `owner()`, `is_caller()` and `nobody_holds`; `Id::of(account)`.
- A third kind of account, `guest`: he reaches only what says `.for_guests()`, holds nothing and is given nothing ([accounts](guide/accounts.md)). `NewAccount` has a `password`, `None` for anybody else.
- A guest and a person who are one: tied by who shows that he is both, `POST /api/me/pair`, and `POST /api/me/pair/switch` goes on as the other.
- `PUT /api/accounts/{id}/username`, `/email`, `/number`: who manages accounts puts right what another signs in by. An account says `number_verified` beside its `number`.
- A `Message` that a `Deliver` of your own gets says `by` whom, and there is one more `What`, `AddressGiven`.

## 2026-12-26

### New

- `Resource::apart`: two steps of a record that one person does not both do, such as `("payment", "refund")` or `(MADE, "approve")`; refused with 403 `done_by_the_same`.
- `Module::reminder`: whoever may do something is reminded for as long as it is to be done, at `GET /api/me/reminders` and outside; again after so long, and others too when nobody did it.
- `who_may(db, id, approving())` takes an operation too: all of it has to hold.

## 2026-12-25

### To change

| Was | Is |
| --- | --- |
| `who_holds(db, REFUND)` | `who_holds(db, REFUND, Scope::Everything)`; also in a place, `STORE.at(store)`, and by a role, `&MANAGER` |
| `a.add(&b)`, `a.sub(&b)` of a `Decimal`, an `Option` | `a + b`, `a - b`: exact, and a panic beyond 28 digits. `Money` and `Quantity` are as they were |
| `a.times(&b, 2)`, `a.over(&b, 4)` of a `Decimal` | `a.times(b, 2)`, `a.over(b, 4)` |
| a type of one's own in a column, by `ToSql`, `FromSql` and an empty `impl Single` | `#[derive(Single)]` with `#[single(as = Decimal)]`, and `ordered` in it where one is more than another |
| a kind in `Deadline::OVER`, where which record it will be is not known at the start | the kind in `Deadline::FINDS`. Of one in `OVER` each record that is changed is given by `.also(…)`, or it is told in development as it is reached |
| a field called by a word of SQL, `limit` or `order` | another name, for the field and its column: it does not compile |

The tables of `roka-accounts` and `roka-permissions` are made with a column and a type more, by the migrations they always had: a database made before is made anew.

### New

- `Words::moment`, `hour`, `day` and `money`, of `roka::words`: written as in a text, for what is no text of a key: a sheet, a table.
- `program.check(|line| …)`: what the command `check` says, for a test of the whole system.
- `tx.confirmed_for_this().await?`: he shows for this one thing that it is he, for what has to be meant each time.
- `nobody_holds(APPROVE, [Order::made_by.into()])`: a rule that holds where nobody is there who may, so that another may in his place.
- A `Happening` that says by `about()` of which record it is may be told of another within itself, at most sixteen deep.
- `Module::asks_maybe` and `db.ask_maybe(…)`: a question that no module of the system need answer.
- `Code::forbidden("not_your_store")` in `when` and `needs`: a refusal of one's own with 403.
- `.does(paying())` of a route: it does an operation its address does not name, and has its codes.
- `tx.insert_by(&order, placing())`: making one is an operation as others are, asked before it is there.
- `before`, `days_before` and `hours_before` of a `Calendar`: counted back from a moment.
- A list goes by a `hidden` field, as each sees it.
- Two modules at one address: the program that does not start says which two.
- A `TestApp` that is dropped no longer listens to its database.
