# What changed

What a system on Roka has to change in its code when it takes a newer commit, and what is new to it; the newest first. Nothing is released yet, so each part has a
date and no version.

## 2026-12-31

### To change

| Was | Is |
| --- | --- |
| `asked.caller` in a [rule](guide/data.md#rules) of your own | `asked.caller()`; better `asked.me()`, `asked.places(…)`, `asked.everywhere(…)`, by which it can be asked for many at once |
| `may_anywhere(P)` let in who had `P` for one record that was shared with him | it does not: who is to see all of a kind is given a role |
| a [reminder](guide/notices.md#reminders) for whom `may(P)` and `is_caller()` let together, or `may(P)` and SQL of your own that asks who he is | the program does not start: say it by one of the two |

### New

- A reminder that is open covers a field as soon as he may see it no more, also where that hangs on a record of another kind; and is said anew in another language, or by another clock.
- `SettingsThere`: where a place moves to lie within another, what it has from above and is another there is told as [`SettingChanged`](guide/settings.md), as if somebody had changed it.
- `Program::chosen`: by which technique each [reminder](guide/notices.md#reminders) is worked, and by what of its rules that was chosen.
- A live answer of SQL of your own over a table that a `SHOWN_ONLY` kind looks at too is told of its changes each time the program starts; it was by chance, one start or another.
- What is for whom a column names or who holds a permission falls to the administrator only where the one who is named has gone.
- What is worked out anew for a page that listens has places of its own, a quarter of `APP_MAX_REQUESTS`, and waits its turn: with hundreds of pages open one change no longer has `busy` answered to who asks meanwhile, nor reaches some of the pages seconds late.

## 2026-12-30

### To change

- A `.live()` address is a mistake of the code while the system is made where what it [watches](guide/live.md) is not all said, also where it is asked once: a
  test that asks it so finds that out.

| Was | Is |
| --- | --- |
| `tx.places_moved()` beside `insert`, `save`, `delete` or `replace_parts` of a record that is a [place](guide/rights.md) within others | nothing: they tell it by themselves. It stays after SQL of your own that moves one, also by `unchecked` |
| `Module::nested_place` with SQL that reads a view, a function or a table that is no record's, or names a table without its schema | the program does not start: read the tables of the records and of their parts, each with its schema, `SELECT id, parent_id FROM firm.site`; a table that is no record's yet becomes one (`Module::resource`) |
| an old program beside the new one | it stops first: what is in a role goes by another mark, and the table it went by is gone |

### New

- What is in a role, and who holds what, counts from the [next request](guide/instances.md#what-counts-from-the-next-request-on) on also where it was altered with SQL beside the program, or the database was brought back.
- `TestApp::reads`: every address that is [read](guide/README.md#tests) is asked, by the administrator and by somebody who may do all in one place, and what breaks is told.
- `TestApp::begun`: what many tests begin with alike is done once for all tests of a program, and each goes on from it on a copy of its own.
- `Client::live` of a test hears nothing of what was changed before it was opened.
- A [live answer](guide/live.md) hangs on the kinds the rules it was asked by look at, too: it was not sent again where only such a one had changed.
- What is open looks again as soon as the clock of a test is turned to where it has to, not a second later by the clock on the wall.
- `Settings::last` and `Settings::live_apart`: how long a program that stops waits for what it has in hand, and how far apart two of a live answer are; for a test, which
  sets them shorter before it serves. They are read from nowhere.
- A list with fields that are seen by a rule through another record reads a page without going through all of the other table: 2 ms, not 97, of 300,000 rows.

## 2026-12-29

### New

- `Serial`, a [field](guide/values.md#fields) for the number on somebody else's paper: it stays as it was written, and is one however it is. A form asks for it as `serial`, and its indexes go by `roka.serial(…)`.
- `Held::as_given()`: what somebody holds [by name](guide/rights.md#permissions-places-roles), without the role that may do everything; for what falls to a post, where an administrator has that post too.
- `Setting::changed_by`: a [setting](guide/settings.md) that others change than the rest of its module.
- `Module::role_holds`: a module puts permissions into a [role](guide/rights.md) that another brings.
- `Module::asks_each` and `db.ask_each`: a [question](guide/follows.md#between-modules) of which each module knows a part.
- `tx.running_number`: a [number](guide/values.md#ids-days-numbers) that begins at 1 in each segment, may skip, and keeps nobody waiting. Each instance has one more
  connection for it, once the first is taken.
- `RightsChanged`: a module [hears](guide/grants.md#told-to-the-modules) that what somebody may do is another than before, also when it begins or ends by the clock.
- `SettingChanged`: a module [hears](guide/settings.md) that a setting was changed, with what it was.
- `Listing::along`: a [list](guide/lists.md) is searched, narrowed and ordered by fields of the record it names.
- A [search](guide/lists.md) is planned for what was typed each time: planned once for all words, it took a hundred times as long for one that nearly every record has.
- A route's permission counts as asked where a [rule](guide/rights.md) asks it of a record another names (`along`, `through`) or anywhere (`may_anywhere`), not
  of its own kind alone.
- A [reminder](guide/notices.md) may be for whom a row of the record names, `having(Word::account_id.is_caller())`, or a record it points to: he is told outside too.

### To change

| Was | Is |
| --- | --- |
| `Putting::grant(account, &ROLE, at)` | `Putting::grant(account, ROLE.name, at)` |
| `Permissions::bring_up_to_date(&cx.write)` | `Permissions::bring_up_to_date(&cx)` |

## 2026-12-28

### To change

| Was | Is |
| --- | --- |
| `migrations!` alone; after a new file one had to change another of the crate, or the program refused to start | a `build.rs` beside it, `fn main() { roka_build::embeds(["migrations"]); }`, and `roka-build` in `[build-dependencies]`: Cargo sees the file by itself. The compiler says it where it is not there |
| `migrations!` gives a `core::Migrations` | a `core::Set` |
| `roka_testing::migrations_block_nobody` told of tables that are held up | it tells of what the program before goes by too: `-- let go shop.orders.old since shop/0004_paid.sql` in the file, or the taking away a version later |
| `event.write(batch, &caller, now)` | `event.write(batch, &caller, now, &proves)`, with `tx.proves().await?` or `cx.proves().await?` asked for before |
| `partners::access(&job, &CARRIER)?` | `partners::access(&job, &CARRIER).await?` |
| `roka::web::serve(…, last, direct)` | `roka::web::serve(…, last, Comes { direct, http2 })` |
| in a system for trying, mail, webhooks, messages and partners went to whatever address was set | they are [simulated](guide/develop.md#services-outside) until the address is in `APP_TEST_ACCOUNTS` and somebody has made it real |
| a partner with no address in a system for trying: `<name>_url_not_set` | simulated: what `App::simulates` answers, or `<partner>_not_simulated` |
| `PUT /api/me/notices/choices` with a kind of notice there is not: `kind_unknown` | `notice_unknown`; `kind_unknown` is a kind of record there is not |
| one more than 200 on one line of `/api/live`: `too_many_live` | `line_full`; `too_many_live` is only the oldest of what somebody hears, ended for something newer |
| `Bounds::now(&self, cx)`, `Bounds::changed(&self)` | `Bounds::now(&self, cx, by: GoesBy<'_>)` alone: what is in memory counts under the mark `by.mark().await?` it was read by |
| `Module::nested_place` with places that a migration moves | the migration says `SELECT roka.places_moved()` |
| `Along { name, sql }`, the statement that takes the rows away | `Along { name, table, kind, record, lets_go: None }`: the table, and its columns with the kind and the id; the rows go into the bin and come back |
| what `tx.delete` takes away is gone, its files after an hour | it lies in the [bin](guide/bin.md) until somebody clears it, its files with it. A kind of which nothing is to be kept says why with `Resource::NO_BIN` |
| `core::Tree`; `Places::within`, `above_in`, `fresh`, `changed`; `Values::changed`, `WorkDays::changed` | `db.trees().await?` with `within` and `above`; what tells that something has changed is enough |
| `Mailer::Kept(…)`, `Mailer::Log` and so on | `Mailer::kept(…)`, `Mailer::log()`; a `Sent` says whether it was `simulated` |
| the metrics `app.http.duration`, `app.db.duration`, `app.db.connections.used`, `.idle`, `.max`, `.waiting` | `http.server.request.duration`, `db.client.operation.duration`, `db.client.connection.count` (by `db.client.connection.state`), `.max`, `.pending_requests`, with the attributes OpenTelemetry has for them: dashboards and alerts that go by the old names |
| a list taken as a file with `tells=can`: the file, saying nothing of it | `query_invalid`: ask for it without `tells` |
| the notice `roka.old.pack_wrong`, to whoever holds `old.manage` | one of `roka.watch`, to whoever holds `watch.look_after` |
| the notice `roka.hooks.stopped`, to whoever made the hook | the same, but for who holds `watch.look_after`: he is told by `roka.watch` |
| `Lane` has four | five, `Lane::Own(name)`: a `match` on it says what it does with that |
| `Queue::run(&cx, &[(Lane::Io, 4)], &stop)` | `Queue::run(&cx, &places, &stop)`, `places` the receiver of a `watch` of `Places::of([(Lane::Io, 4)])` |
| `Settings::part.lanes` | `part.places`, by name |
| `api.follow(…)` was over with `true` when the server had ended it | it goes on by itself until it is told to stop, and throws a `Refused` where he may not have it any more. A last argument, `fails`, hears that it cannot be had just now |

### New

- [Glances](guide/live.md) of Roka's own: `tasks.unwell`, `watch.wrong`, `hooks.stuck`. So `/api/glances` is in every system. `/api/tasks/stopped`, `/api/tasks/failing`, `/api/inbound/stuck` and `/api/watch` are live.
- A glance that says until when it holds (`db.holds_until`) is worked out again then; until now it waited for a change, or five minutes.
- Traces and metrics to an [OpenTelemetry collector](guide/traces.md#logs-traces-and-metrics), tried with a real one: tasks and rounds have spans, a task that is due at once is in the trace of the request that put it in, and each instance
  is told apart by `service.instance.id`. `APP_OTLP_HEADERS` is for a collector that asks who sends. One that is away or busy gets what it missed when it is back, and the log says so once. The text of an error is no longer sent with a span, and `RUST_LOG=warn` no longer takes the traces away, nor their number in the audit.
  The audit has the number of the trace for tasks and rounds too, and the log a line each time a task is done.
  Sending costs a fraction of the processor's time it did, and 8 MB of spans may wait instead of 2,048 of them. A span is made by `tracing::info_span!` only: `opentelemetry::global::tracer` and `OpenTelemetrySpanExt` of `tracing-opentelemetry` reach nothing.
  Of the `OTEL_…` settings only `OTEL_RESOURCE_ATTRIBUTES` and `OTEL_METRIC_EXPORT_INTERVAL` still do something: `OTEL_TRACES_SAMPLER` and the limits of a span (`OTEL_SPAN_ATTRIBUTE_COUNT_LIMIT` and its like) no longer do. Where another is set, the log says so as the program starts.
- A connection on which nobody has said a word yet no longer holds a stop up for 20 seconds in a program that also answers HTTP/2.
- One version takes the place of another while people work ([guide](guide/instances.md#one-after-another)): `SIGUSR1` has an instance finish what it has in hand, however long that takes, and take up nothing more;
  `migrate --try` runs the migrations on a copy with nothing in it and says whom they would keep waiting, and what they take away that the program before may go by (`-- let go … since …` in a migration where it does not); `fits` says whether a program can work with the tables of a later one, and `Program::fits` the same in code;
  `APP_WEB_OTHERS` is where the pages of the versions before are, for those who still have one open.
- [GraphQL](guide/graphql.md): what a system answers can be asked in one question, by the feature `graphql` and `App::graphql`; by `Whole` a page has what it begins with in one request, each address answered as it answers alone. `Module::part_of_each` names the rows of a record that whoever sees it sees all of; a list goes from a record to those that name it where it has `.group(…)` by that field.
- [gRPC](guide/grpc.md): the addresses can be called by a client made of a `.proto`, on the same port, by the feature `grpc`, `App::grpc` and the command `proto`; `roka::grpc::ask` asks a partner that speaks it. How long the caller waits is told to the database.
- A connection nobody uses is kept for two and a half minutes (`roka::web::KEPT`) and no longer for ten seconds, and while the program is about to stop each answer says `Connection: close`. A proxy in
  front kept it longer than the program: now and then it sent something to be saved on one that was just being closed, answered 502, and Caddy with `fail_duration` then took the instance for broken: 503 to all. Have yours let go of it before that ([guide](guide/deployment.md#a-proxy-in-front)).
- `ask(address, who, handler)`: a `POST` that only reads, for what is asked with too much to stand in an address.
- `tells=names` of every list that names others by their id: the answer has with it what those are called, by the field and the id, each once, and only what the caller sees ([guide](guide/lists.md)).
  With `tells=can` as well it is `tells=can,names`. The generated client says in `named` which lists do. `Module::called_as`: as which other kind one is called, an account as whoever has it; a `Page` made by hand has `names: None`.
- `InParts`: a handler that asks several addresses for one answer has their bytes as they are, for whoever asks, found out once.
- Databases of others beside the system's own, another PostgreSQL, a MySQL or a MariaDB: `App::source`, `roka::sources`, the features `sources` and `mysql`, both off ([guide](guide/sources.md)). Their tables are listed and changed by the rights of here;
  only looked at where nothing else is said; simulated in a system for trying. The codes `source_away`, `source_unfit`, `source_write_unknown`, `source_too_wide`: generate the client anew.
- `Route::asked_with(parameters)`: what a route takes in its address beside what its arguments say; `Visit::if_match()`: the version that was seen.
- An instance that takes over from one of the same `APP_MACHINE` shares the room of the [programs beside it](guide/beside.md) with it: never more than the most, never more memory; what the old one had in hand goes back untried.
- Commands: `serve --tried`, to see whether a version stands before it takes a place; `machines`, to ask what of a change of instances meets what somebody altered ([guide](guide/instances.md#what-each-machine-does)).
- A look for tasks goes on from where the last one got to, and never from the beginning: those that were done and are not cleared away yet slow nothing down. Taking one up and crossing it off wait for no disk
  any more: where the database ends at that moment, the task is done once more, as every task has to bear. Migrate first.
- What each machine does is seen in one place and altered at once, without a restart: requests, rounds, how many tasks of what kind ([guide](guide/instances.md#what-each-machine-does)): `GET /api/machines`, the permission `machines.manage`, `APP_MACHINE`. `APP_DOES` is what it begins with. Migrate first: it has tables of its own.
- `roka::beside`: programs that stay there beside this one, begun when there is work and closed when there is none, looked after, and asked by tasks ([guide](guide/beside.md)); `App::beside`, `APP_BESIDE_MEMORY`, `GET /api/programs`, `POST /api/programs/{name}/how`, `/on`, `/off`, `/auto`.
- `Lane::Own("graphics")`: work that only some machines take ([guide](guide/tasks.md#tasks)).
- The people of a firm as its own directory has them, with the Cargo feature `directory`: sent by SCIM 2.0 to `/scim/v2`, or asked for by an `App::directory` ([guide](guide/directory.md)). Migrate first: it has tables of its own.
- `Manage::let_in_account`: an account that was shut is let in again, by code.
- With the feature `provider` other systems sign people in by their accounts here, as with any OpenID Connect provider ([guide](guide/provider.md)): the permission `provider.manage`, `/api/oauth/systems`, `/api/me/systems`, the question
  `core::WhoTheyAre`, the command `keys renew-signing`. Assistants are let in by the same crate, `roka-oauth`; their tables move to it by a migration, and nothing changes for them. Migrate first.
- It can be proved that the audit was not altered past the program: an administrator chooses for which kinds of records, and for signing in, rights and settings; it is looked at each day, and a line that is gone, altered or put
  in is told by `roka.watch` ([guide](guide/traces.md#whether-it-was-altered)): `GET` and `PUT /api/audit/proof`, `POST /api/audit/proof/{id}/seen`, the commands `audit check` and `audit restored`, `App::suggests_proof`,
  `core::proof::ProofOutside` for a copy elsewhere. Migrate first: it has tables of its own. Run `audit restored` after the database was put back to an earlier day.
- What is deleted goes into a bin, whole, with its parts, files, shares and what goes with it, and is taken back as it was by whoever may delete it: `GET /api/bin`, `POST /api/bin/take-back`, `/clear`, `/clear-all`, the permission `bin.manage`,
  the header `In-Bin` of the answer that put it there and `around.deleted` of the client ([guide](guide/bin.md)). Nothing is written for it. Migrate first: it has a table of its own.
- What an instance has in its memory counts from the next request on as it was altered, in every instance: what is set, working days, which place is within which, what the system may be used for ([guide](guide/instances.md#what-counts-from-the-next-request-on)).
  Until now another instance went by the old for a tenth of a second and up to five minutes, and one alone could for a moment see places as they were before they were moved. Migrate first: it has a table of its own. What a program of before alters while it still runs beside the new one counts there after five minutes at the latest.
- When the network was away, the client makes its live line again with the first ordinary answer, or when the browser says that it is online, and no longer after its growing wait.
- `form.not_now(field, one, why)`: one of those there are to choose from that cannot be chosen now is told with its reason, `code` and `values` of the option ([guide](guide/requests.md#what-has-to-be-filled-in)).
- `#[form(answered_for)]`: a field somebody answers for is told as `answered_for` by `/form`, and as `x-answered-for` in the description; a page chooses nothing there beforehand ([guide](guide/requests.md#what-has-to-be-filled-in)).
- What is open live ends at once, in every instance, where the session it is open in is ended or over, or the account is shut; looking as another begins and ends in it as soon. Until now it was found out with the next answer, after five minutes at the latest.
- `App::simulates`, `App::outside`, `Partner::before_sign_in`, `roka::outside`
- `APP_SIMULATED`, `APP_TEST_ACCOUNTS`
- `GET /api/outside`, `PUT /api/outside/{name}`; in a system for trying `GET /api/outside/{name}/sent`, `PUT /api/outside/{name}/answers`; `simulated` of `GET /api/system`
- `Channel::service`: by which service outside a way to tell somebody goes; `Trouble::simulated`; `simulated` of the ways and of the sign of life in `GET /api/watch`. In a system for trying the sign of life is never the real one.
- The system watches itself and tells whoever runs it: `watch.look_after`, `GET /api/watch`, the command `watch`, `Module::looks_out`, `App::troubles_at`, `Round::never_waits`
  ([guide](guide/watch.md)). Migrate first: it has tables of its own.
- A page holds one connection for all it hears live, a WebSocket at `/api/live` that is not one of the six a browser opens to an address ([guide](guide/calling.md#many-live-answers-over-one-line)): generate the client anew and
  `api.follow` uses it, called as before. The first answer is asked for in the usual way, so what is prepared early is a plain `GET`. A proxy in front has to let WebSockets through. `Accept: text/event-stream` for one answer
  stays, and says `Connection: close` no more. Each `get` that is `.live()` has an `ETag`. `around.brings` says what goes along with each that is heard, where `around.send` adds a language or a token.
- A system that as a whole may only be looked at for a time, or has modules that are closed ([guide](guide/settings.md#while-it-may-only-be-looked-at)): `BoundedBy` with `Bounds`, `Within`; `Route::always`, `Module::axum_always`, `Round::always`; `only_looked_at` and `closed` of `GET /api/me/permissions`. Where nothing is shared nothing is another.
- Who asks for a record that is there and that he does not see is in the audit, as refused with `not_found`; he is told what he was told before. `Refusal::unseen(kind, ids)` for who looks by a query of his own ([guide](guide/traces.md)).
- Who else has the same record open, and at which field he is: `PUT /api/present`, `GET /api/present`, for every kind that is registered ([guide](guide/calling.md#who-else-has-it-open)).
- `Reader::holds_until(at)`: a live answer that is another by the clock is asked again at that moment.
- `Text::called` in what a reminder is said with: it was “somebody” in the list, and outside where the record had come to name another one meanwhile.
- When a round is done is a usual value: whoever holds `tasks.manage` has it done at other times (`POST /api/rounds/{name}/set-when`), and at those of the program again (`…/usual-when`). `GET /api/rounds` tells the `usual`
  ones where they are not in use, what can be chosen, and the `zone`. `Round::at_least_every` is the longest that one done every so long may be apart: a day without it ([guide](guide/tasks.md#by-the-clock)).
- `GET /api/stand-ins/roles`: in which roles somebody may be stood in for. The list of stand-ins says what the roles are `called`, and what `POST /api/stand-ins` refuses is said at its field.
- `Store::named` of a place: the bucket and the host.

## 2026-12-27

### To change

| Was | Is |
| --- | --- |
| `GET /api/accounts`, `/api/grants`, `/api/me/notices`, `/api/stand-ins`, `/api/pauses` and `/api/settings/{name}/changes` with `?after=`, their answers with `next` | `limit`, `cursor` and `around` as of a list, their answers with `next_cursor`, `prev_cursor` and `at`; 50 where nothing is said, not 100 |
| `GET /api/hooks/{id}/deliveries` and `/api/inbound/stuck` with `?before=`, and a bare list | the same, with the list in `data` |
| `GET /api/history?…&after=` and `GET /api/audit?…&after=`, their answers with `next` | `limit`, `cursor` and `around` as of a list, their answers with `next_cursor`, `prev_cursor` and `at`; 50 lines of the audit where nothing is said, not 100 |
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
| `POST /api/files/direct` and one address for a whole file | [in parts](guide/uploads.md#large-ones), through the program or, with `APP_FILES_BROWSER`, straight into the bucket |
| `files.largest` for what goes through the program, `files.largest_direct`, `files.loose_direct` | `files.largest` for any file, `files.largest_in_one` for one sent in one go and for pictures; `files.loose` for all that no record has, `files.loose_of_guests` |
| the address of a bucket with something behind the `?` that is not `region=` or `bucket=`, or in the path of a store that takes it only in the host | the program does not start, and says what to write |
| `roka::files::module()` | `roka::files::module(files.scans())`, for who puts the modules together himself |
| `roka::files::File { … }` written out | `held: None` with it. What a task fetched from outside goes by `fetched`, not by `keep` |
| an operation in `Resource::operations` that no route does: a page showed it, and nothing answered | said in the log in development; `check` refuses it, and in production the program does not start: a route does it (`operation(…)`, or `.does(…)`), or the operation says `.unaddressed()` |
| `INSERT INTO roka.step …`, `UPDATE roka_tasks.task …`, `UPDATE roka_tasks.deadline …` in a migration of a system | the functions Roka gives for it ([guide](guide/database.md#migrations)) |
| `seed` fills any database outside of production, and everybody in it has a password | only one of [a system for trying](guide/develop.md) (`APP_SYSTEM=develop`), where there are no records; nobody signs in as those it made, who may sits in their seats. `Program::seed` gives `Filled`, with the password of the administrator it made |
| `/api/me/pair` and all of it, `db.caller().switched`, `switched`: a person goes on as the guest he is tied to | gone. In a system for trying one person sits in the seats of many |
| `Tables::migrate(owner, runs)` | `migrate(owner, runs, system)` |
| `Identify::identify(…, seen)` | `identify(…, seen, himself)` |
| `roka::permissions::give_as_caller` notes `grant` in the audit, of several the last | `grants`, a list |
| `roka::accounts::ADDING_A_GUEST` | `ADDING_WITH_A_PASSWORD` |
| the administrator is reminded of all there is | of what nobody else may do; a role that is given to him by name counts as anybody's |

### New

- `GET` and `PUT /api/me/kept`: what the pages remember for somebody wherever he sits ([guide](guide/accounts.md#what-pages-remember-for-him)); it goes with the account that is closed, and is in what he takes with him.
- `tx.note_one_of(name, value)`: of what one does several times at once, a list in the audit.
- [A system for trying](guide/develop.md) beside the real one: `APP_SYSTEM`, which the database remembers; `/api/system`, `/api/seats`, `/api/system/reset`, the command `reset`; `App::prepared` with `Putting`, `Module::keeps`, `Module::seats_by`, `Route::as_himself`, `Module::axum_as_himself`, `roka::{TRY_OUT, RESET}`.
- Functions for the migrations of a system: `roka_tasks.alter_input`, `rename_task`, `rename_deadline`, `drop_deadline`; `roka.step_was_done`, `steps_from_audit`, `rename_step`; `roka_permissions.also` ([guide](guide/database.md#migrations)).
- In production too it is written down as an error, and counted by `app.records.mistakes`, where a record was locked, changed and not saved, and where one was made in a place nobody was asked about. Nobody is stopped by it.
- Outside of production a warning is logged where records of two kinds are locked in one order here and in the other there.
- What waits for somebody (`GET /api/me/reminders`, live) asks only for the kinds of reminder that changed.
- Roka's own rounds have places of their own beside those of a system, and one that takes longer than a minute is told in the log.
- `around=` of every list, an id or a value of what it is ordered by: what is before and behind that place, and a cursor for either way.
- `Listing::group(Order::customer_id)`: `group=customer_id&each=5` gives the list in groups, the one with the newest first, each with its first few and how many there are. It needs an index `(customer_id, id)`.
- A bucket is written by the address its store gives it, in the host too (`https://KEY:SECRET@files.s3.oss-cn-hangzhou.aliyuncs.com`), which some stores ask for; what a store does not take is told at the start, with what to write ([guide](guide/files.md)).
- `files try [<setting>]` does once all that is asked of a place files are kept in; `check` looks whether the places answer. What a store refuses is told with what to change. In code `Place::prove` and `Place::look`.
- With `APP_FILES_CLAMAV` what people send is looked at for viruses, and nobody has it before ([guide](guide/virus.md)): `held` of a file, `files.look_after`, `/api/files/held`, `files try APP_FILES_CLAMAV`. Where it is not set nothing is another.
- Large files are sent in parts and go on where they broke off ([guide](guide/uploads.md#large-ones)): `/api/files/unfinished`; `APP_FILES_LARGEST`, `APP_FILES_LOOSE`, `APP_FILES_BROWSER`. In code `roka::web::Streamed`, a body as it comes.
- A file that its place did not take is a 503 `file_not_kept` with `Retry-After`, no 500. One that cannot be read is a 503 `file_away` with `Retry-After` while its place does not answer, and a 500 only where it is lost.
- `files copy <setting>` brings what a place keeps to another, a folder or a bucket, while the system goes on; `APP_FILES_WAS` and `APP_FILES_COLD_WAS` name the place before until `files clear` ([guide](guide/files.md)). In code `roka::files::moving`.
- What is old is put aside into a table beside its own, looked at as ever, and brought back ([guide](guide/warm.md)): `Module::goes_warm`, `/api/old`, `old` of an opened record, `APP_DATABASE_DISK`, and `APP_FILES_COLD` for its files.
- What is older still is pressed into blocks, in the same database, and read as ever ([guide](guide/cold.md)): `Module::goes_cold`, `Module::may_be_pressed`, `cold.on`, `POST /api/old/unpack-all`. The files of what is old go to `APP_FILES_COLD` at that step, and once a backup has them the blocks too, in packs (`roka_core::packs`).
- A list has what is old where a date narrows it; `old` of the answer says whether it is listed, and how far back it was looked. There is nothing to be asked beside.
- `tx.unchecked("why").empties(…)` and `.removes(…)`: what is personal of somebody who goes is taken out of a table, and out of what is old and pressed too, where `#[record(personal)]` does not reach it.
- A migration says what the rows that are pressed become where it cannot be seen: `roka.pressed_becomes(table, columns)`; without it the file does not run. `migrate_watched` for who runs migrations himself.
- `keys rewrap` seals anew what is in blocks too; `sealed_by_older` tells how many blocks have any by older keys.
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
