# The interface as those who call it meet it

What a page, a telephone or another system has to know. The same for every system on Roka.

## Where it is written

`shop openapi` (the command of every system; it needs no settings and no database) writes OpenAPI 3.1: every address, the system's and Roka's own, with who may, what it takes, what it gives, and how each
field of a list is written, with which codes of its own it refuses, whether `If-Match` is looked at, and of which kind of record an id is (`x-of`). Look there for the body of `PUT /api/settings/{name}`, of `/api/me/notices/choices` and the like. Not in it are `GET /healthz` (it lives) and `GET /readyz` (it may be asked), and what a
module brings as plain axum and does not describe.

What people see is not in the answers: a refusal has a code, an amount is in the smallest unit, a moment is in UTC.

Where the system runs in development, `/api/openapi` is a page to read it on, find an address and ask it for real as whoever is signed in; `/api/openapi.json` is the same as JSON. In production neither
is there, unless the system says for whom: `App::interface(SIGNED_IN)`.

`shop openapi --since released.json` compares with the description of a version others were made for, and fails with each thing that would do them harm: taken away, renamed, made required, held to less.
What was marked `.deprecated(…)` there may be gone.

## From a page

`shop client > web/src/api.ts` writes the same as TypeScript, one file that needs no other. A type of a module goes by that module there and in the description, whoever
else has one of its name: `orders.Line`.

Where many modules have their pages apart, each has a file of its own, and a change of one touches no other: `shop client roka` writes what is Roka's with what sends, and
`shop client orders '@app/*/api' '@app/kit/api'` what the module `orders` brings, its own types without its name. The two paths say where a page imports the file of another module
(its name for the `*`) and that of Roka. All addresses are then asked by the one `api`:

```ts
import { api, around, outcome } from './api.ts';

const order = await api.get('/api/orders/{id}', { id });            // what stands in the address and behind it, by name
await api.put('/api/products/{id}', { id, body: input, saw: 3 });   // what is sent; the version that was seen
const came = await outcome(api.post('/api/orders/{id}/refund', { id }));
if (!came.done && came.no.code === 'order_not_paid') …              // the codes of this address, and no others, compile
```

An address that is not there, a field that is missing and an answer read wrongly do not compile. It sends the key of each request, waits where it is told to come again within three seconds, and asks
`around.confirm` where he has to show anew that it is he. `api.every` reads a list to its end, `api.follow` hears a live answer, all of a page [over one line](#many-live-answers-over-one-line), until it is told to stop:
what ends on its way it takes up again by itself, some seconds later. Refused (not signed in, not his, not there) it throws as `get` does and is over: what was shown is taken away. A last argument
`fails` hears that it cannot be had just now. `api.any` asks what is known only as the page runs. A file comes back as a `File`.

Three things are there as the page runs too, where the types are gone: `forms`, the addresses that say at `/form` what has to be filled in, `refs`, which field of a record is the id of another, and of
what kind (`'order.store_id': 'store'`), and `named`, the lists that [tell with them](lists.md) what those are called. Each file has those of its own.

A type is called in it as in the code. Two that share a name and differ are refused by the command: `#[schema(name = "StockSeen")]` on one of them gives it another.

## What has to be filled in

Where the description has an address with `/form` behind that of something that is done, a `get` of it says what is asked for that one, of whoever asks, and now:

```json
{"can": true, "fields": [
  {"name": "store_id", "type": "id", "of": "store", "required": true, "again": true, "options": [{"value": "…", "label": "Corner"}]},
  {"name": "lines", "type": "row", "many": true, "required": true, "count": {"least": 1, "most": 100}, "fields": [
    {"name": "product_id", "type": "id", "of": "product", "required": true, "options": [], "more": true},
    {"name": "quantity", "type": "integer", "required": true, "least": 1, "most": 50, "usual": 1}]}]}
```

- What it offers is what is taken: it is checked by the same where it is done. What is not offered is `not_among`, be it another or one he does not see.
- `can` is false where it cannot be done now, with `code`, `values` and `others` as it would be refused. Who may not do it at all is told 403, who does not see the record 404.
- `type` is what is written there: `text`, `integer`, `money`, `date`, `choice`, `id` (a record, of the kind `of`), `row` (with `fields` of its own)…; the description has them all. `many`: a list of them.
- `least` and `most` bound the value, `length` its letters, `count` how many there are. `usual` is what stands there before he writes; what records in it are called is in `labels`, by their kind and id.
- `again`: what else is asked hangs on this field. When it has changed, ask again with it: `given.store_id=…`. Of the other fields nothing goes into the address.
- `answered_for`: somebody answers for what is chosen here. Nothing is chosen beforehand, not even where there is only one; anywhere else a needed field with one option may be filled in for him.
- `more`: there are more to choose from than the two hundred that are given; `like.lines.product_id=tea` finds them by some letters.
- With `Accept: text/event-stream` it comes again when anything of it has changed. Asking it does nothing, and is not in the audit.

## What a page keeps

A page that keeps what it fetched has to throw it away when he may see more or less than before. `sight` says when: a short text in the answers of `GET /api/me`, `GET /api/me/permissions` and `GET /api/changes`, another whenever what he may
do or over what has become another. For whatever reason: something given or taken back, begun or over by the clock, a role changed, a place moved, somebody he stands in for.

```ts
const from = await api.get('/api/changes', { kinds });               // before anything is kept
let { sight } = from;
const heard = (now) => {                                             // sent again also where only `sight` is another
  if (now.sight !== sight) forget('all');
  for (const one of now.data) forget(one.kind, one.id);              // all since `after`: from time to time anew from `now.after`
  sight = now.sight;
};
await api.follow('/api/changes', { kinds, after: from.after }, heard, closed);   // until `closed`; throws where he may not have it any more
```

It says that something is another and not what. Two people never have the same one, and it is no secret. It may once be another for no reason (the keys of the system were changed); it never stays where something is.
Not in it is a record that comes to him or leaves him by what it says itself (another owner, another store): that is in `data`, for the kinds that were asked for.

## What is sent with a request

| Header | When |
| --- | --- |
| `Idempotency-Key` | most `POST` and `PATCH`: the description says which, and without it they are a 400. A `PUT` or `DELETE` may have one. Made when the form opens; the same again while there was no answer; a new one after an answer, whatever it was. Kept for a day |
| `If-Match: "3"` | the version he saw, where the record has one: changed since by another, it is a 409 `changed_meanwhile` |
| `Accept: text/event-stream` | a `get` that is `.live()`: the whole answer at once, and again whenever it has changed; an event `end` with the refusal when it is no longer for him. For who hears one: a page that hears many takes [one line](#many-live-answers-over-one-line) |
| `try: true` | what would come of it, with nothing left behind: 204, or why not; only of an address whose description has it, any other is a 400 `cannot_be_tried` |
| `Authorization: Bearer …` | the key of a program, or the token of a device; a browser has its cookie |

## Many live answers over one line

A browser opens six connections to one address over HTTP/1.1, over all its windows, and an answer that is sent live keeps one. `GET /api/live` is a WebSocket, which is not one of the six, and
carries all that a page hears. The generated client does all of this by itself, and goes on listening to what was ended and is still his; the line is not in the description. What is said on it is JSON, one message each:

| Who | Says | |
| --- | --- | --- |
| you | `{"hear": 1, "at": "/api/orders?status=paid", "has": "9f…"}` | hear this one, by a number of your own; a number in use is another from now on. `has`, where you have an answer of it: its `print`, or the header ETag, without its quotes, of a plain `GET`. Every `get` that is `.live()` has one |
| you | `{"leave": 1}` | no more of it |
| the server | `{"of": 1, "print": "9f…", "is": …}` | the whole answer, at first and whenever it has changed; nothing where it is the one you have |
| the server | `{"of": 1, "end": {"status": 403, "code": "not_allowed", …}}` | the last of this one; the others go on. `not_live`: that address is asked in the usual way only |
| the server | an empty message | every 15 s: the line is there |

- Each is asked for as by a request of its own, with who you are and what you may at that moment, and counts as one for every limit. Where the first is refused with a `Retry-After` of three seconds or less (`busy`, `too_many_requests`,
  `database_away`) the line asks again by itself after that time and up to a second more, so that not all come at once: three times at most, before it ends.
- Who you are is what the line was opened with: a cookie, or `Authorization`. After signing in as another open another line. `"headers": {"authorization": …, "accept-language": …}` beside `hear` is for that one alone;
  the pages of a site in `APP_CORS_ORIGINS` have to name a token there, for their cookie does not count.
- It ends where nothing was heard of you for 45 s (answering a ping is enough), 10 s after the last was left, and when the program stops: open it again, and say what you `has`. Nothing in between is missed.
- At most 200 on one line, one more ends at once with `line_full`; a message of 64 KB.
- A proxy in front has to let WebSockets through (nginx: `proxy_http_version 1.1` and the headers Upgrade and Connection passed on). Where none comes about, the client asks for what it follows every half minute.
- A line that broke off is made again after a wait that grows to half a minute, and at once when an ordinary request is answered again or the browser says that it is online.

## Asking a list

```json
{ "data": [{ "id": "…", "status": "paid" }], "page": 1, "page_size": 50, "total": 2 }
{ "data": [{ "id": "…", "status": "paid" }], "next_cursor": "…" }
{ "data": [{ "id": "…", "status": "paid" }], "at": 0, "prev_cursor": "…", "next_cursor": "…" }
{ "groups": [{ "value": "paid", "total": 2, "total_is_capped": false, "data": [{ "id": "…", "status": "paid" }] }], "next_cursor": "…" }
```

By `page`; on and on by `cursor`; both ways from a place by `around`; in groups by `group`.

| Written | Gives |
| --- | --- |
| `page=2&page_size=50` | pages from 1 on, for people; `total` with the first and with `count=true`, no further than 10000 (`total_is_capped`) |
| `limit=100`, then `cursor=…` | on and on, for programs: `next_cursor` is left out at the end; good for an hour, for the same question |
| `limit=50&around=…` | what is before and behind a place, in the same order: the id of one of them, 404 where it is not among what he sees and asked for; or a value of the first field it is ordered by, written as that field is narrowed, of the newest first the moment one was made. `at` is which of `data` it is, for a value the first there or behind it. `prev_cursor` and `next_cursor` go on from either end, each its own way. Of a day give its beginning, and its end where the largest come first. From a date, a moment, or one that is old, in an order by a date that all of them have, what is old stands in its place among the rest; from any other place only what the time asked for says |
| `group=customer_id&each=5&limit=20` | where the description has it: 20 groups of what has that field the same, the one with the newest first, each with its first 5 in the order asked for and how many there are, to 1000. `value` is null of those without one. `cursor=…` for other groups; one group is read on as the list narrowed by its value. No more than 200 in all |
| `sort=-placed_at` | one field, with a minus the largest first; without it the newest first |
| `sort=status,-placed_at` | by one and then by the next: only as the description names it (`enum`) |
| `search=tea green` | every word is in one of the fields it searches |
| `status=placed,paid` | one of these |
| `status=!cancelled,!refunded` | none of these; what is empty is none of them |
| `boss_id=`, `boss_id=!` | empty, not empty |
| `due_on=2027-01-01..2027-01-31` | from one to the other with both ends, one of them may be left out; of days, moments, numbers, amounts |
| `placed_at=2027-01-01T00:00:00Z..2027-01-01T23:59:59.999999Z` | a moment is written whole: a day has no beginning without a time zone, so whoever asks works out both ends |
| `total=EUR:1200..EUR:5000`, `weight=kg:1.5..` | an amount in the smallest unit behind its currency, a quantity behind its unit |
| `id=…,…` | those of these ids, in every list |
| a date, `placed_at=2026-01-01..` | what is old too, as far as it lies within: there is no other way to ask for it, and none is needed. First comes what is not pressed, in the order asked for; behind it what is, a block at a time, those with the latest dates first, each in that order. `id` finds a record wherever it is, and `search` one by the whole of its number |
| `can=approve,pay` | those the caller can do one of these with now: what waits for him |
| `tells=can` | each row says beside its fields what he can do with it now, `can`, as when it is opened: only what `can=` may ask for. Not in a file |
| `view=waiting` | those the system calls so, in the order it gives them unless `sort` says another; one of the names the description has (`enum`) |
| the header `Accept: text/csv`, without a page or a limit | where the description has it, all of them as a file (CSV); `columns=status:State,placed_at` says which columns and what they are called |

`old` of an answer says what of the list is old. It is left out where there is nothing older, or all of it is here and none of that is old.

| `old` | |
| --- | --- |
| `listed` | `false`: no time was asked for, and there is older that is not here |
| `reached` | all that is later than this moment is here; there may be older, and it goes on. Until then a total is "at least" |
| `next_cursor` | only of a list by pages: ask the same with this `cursor`, and `limit`, for what is behind the last page. A list that is read on and on has it in its own `next_cursor`, and nothing is to be done |
| `ids` | which of the rows are old |

A part in which nothing was found may still have a `next_cursor`: no more than a hundred blocks are looked through in one request.

A field that names another record is `{"id": "…", "label": "…"}` where the description says so (a type ending in `Ref`), and `null` where nothing is named or the caller does
not see it; it is narrowed by the id, and sent as the id.

At most 200 at once; more, or a field the list does not name, is a 400 `query_invalid` whose `faults` say which.

## Several things at a glance

`GET /api/glances?names=…,…` gives the numbers and first rows a page shows beside each other, in one answer, also live; the description has each name with what its value is. Each has
`value` and `code`, one of them null. `not_allowed`: not for him, show nothing. `took_too_long`: ask again in a while. `failed`: the program's mistake. `unknown`: there is none of that name. The others are
there all the same, and the answer is a 200. It is not there in a system that has none.

## Who else has it open

A page says which records it has open, and hears of the others who have one of them open too:

- `PUT /api/present {"page": "…", "at": [{"kind": "order", "id": "…", "field": "note"}]}`: all it has open now, twenty at most, empty when it is nothing any more. `page` is a UUID the page
  has made for itself. `field`, where he is at one, is a field of the kind; any other word is left out. It holds for 45 seconds: say it again every 20 while there are others,
  and not at all while there is nobody.
- `GET /api/present?at=order:…,product:…`, best live: `{"data": [{"kind", "id", "people": [{"account_id", "field", "since"}], "more"}]}`, those records only where somebody else is.

Only who sees a record counts at it and hears of the others; what he does not see is left out and not refused. Of many at one record the first eight are told, `more` says that there
are others, and where each of them is is not told then. Who looks as another is not at it. Nothing of it is in the audit or kept.

## Refusals

`application/problem+json` with `status` and `code`; the code never changes its meaning. `faults` say the field (`lines.0.quantity`) and what is wrong with it: `required`, `invalid`, `too_long`,
`too_short`, `too_large`, `too_small`, `unknown`, `locked` (not to be changed now), `not_among` (none of those he can choose), `not_asked` (this time it is not to be filled in), or a code of the system. `given` is what was there, where the code says so. `values` has what is told with the code, by name (`{"left": 5}`): beside the codes of an address
the description says which, `x-values`. `others`: why not by the rights of those he stands in for, where that is something else, each with its `code` and `values`. A 429 has `Retry-After`.

| Status | Code | When |
| --- | --- | --- |
| 406, 422 | `not_exported`, `export_too_large` | the list gives no file; more rows than it gives in one |
| 400 | `malformed`, `query_invalid`, `cursor_invalid` | no JSON; a list asked wrongly; a cursor that is over or of another question |
| 400 | `idempotency_key_missing`, `idempotency_key_invalid` | |
| 400 | `if_match_invalid`, `if_match_unchecked` | not a version; this address has none to compare |
| 400 | `cannot_be_tried` | asked to try what does not say it can be |
| 401 | `not_signed_in` | |
| 401 | `login_failed`, `code_required`, `confirmation_required` | the login or the password is wrong; his second factor is asked; he has to show again that it is he |
| 403 | `not_allowed` | he sees it and may not. `reason` says why (below); `permission` is the one that is missing, where it is one |
| 403 | `done_by_the_same` | he did another step of this record that is kept apart from this one: somebody else has to |
| 403 | a code of the system | the business does not let him, whatever it stands at; the description names those of each address |
| 403 | `second_factor_missing`, `cross_site` | he has to set one up first; sent by another site |
| 404 | `not_found` | it is not there, or not for him: nobody is told which |
| 405 | `method_not_allowed` | |
| 408, 413, 415 | `body_too_slow`, `body_too_large`, `not_json` | |
| 409 | `changed_meanwhile` | by somebody else since |
| 409 | `due_first` | something that was due of the record by now came to nothing just now; it is tried again, so come again a little later (`Retry-After`) |
| 409 | `passes_of_others` | an account was to get more, and somebody who does not hold that has a key of it, or a webhook or a source that acts as it: `about` lists them (`kind`, `id`, `account_id`, `name`, `by`: who stands for it) |
| 409 | `bin_taken`, `bin_points_to_gone`, `bin_altered` | what was deleted cannot come back, and why ([what was deleted](bin.md#taken-back)) |
| 409 | `already_exists` | a unique constraint, with the field where that is known |
| 409 | `idempotency_conflict`, `shown_once` | the same key with something else; the secret was given before |
| 422 | `input_invalid`, `reference_unknown` | see `faults`; it points to what is not there |
| 422 | `not_switchable` | a service outside that is not to be made real, or simulated, here: `GET /api/outside` says why |
| 422 | `record_is_old` | it was put aside for being old, and is only looked at until somebody brings it back; an opened one has `old`, which says whether he may |
| 422 | a code of the system | what the business does not allow now; the description names those of each address |
| 429 | `too_many_requests`, `too_many_attempts`, `letter_just_sent` | |
| 429 | `too_many_live` | only as the `end` of a live answer: he had more sent live than he may, and this was the oldest |
| 429 | `line_full` | only as the `end` of one asked for on `/api/live`: that line has 200 already; the others on it go on |
| 406, 400 | `not_live`, `no_websocket` | only of `/api/live`: what is asked for there is not sent live; it was opened by something that is no WebSocket |
| 500 | none, but `trace` | the program's mistake: the log has it under that number. In development `cause` says it at once: each layer of the error, and the statement the database refused, without what was given to it |
| 503 | `old_away`, `old_damaged` | what is asked for lies in a block that is not to be had just now, or is broken: it is there all the same |
| 503 | `file_away` | the place where this file is kept does not answer: the file is still there, ask again after what `Retry-After` says. One that is lost is a 500 |
| 503 | `file_not_kept` | the place files are kept in did not take this one: nothing of it is there; send it again, after what `Retry-After` says |
| 422 | `source_too_wide` | he sees too much of a [database of others](sources.md) for one question to it |
| 502 | `source_unfit`, `source_write_unknown` | the database of others with this `name` is not as was agreed; or it broke off as it was told to keep something, and nobody knows whether it did |
| 503 | `source_away` | the database of others with this `name` is not to be reached just now; all else goes on |
| 503 | `busy`, `took_too_long`, `database_away`, `not_ready` | again later, with the same key |

Why it is `not_allowed`, by its `reason`:

| `reason` | Because | What helps |
| --- | --- | --- |
| `no_permission` | he has the `permission` nowhere | that it is given to him |
| `out_of_scope` | he has it, not where this is | that it is given to him there |
| `not_yours` | it is for whose it is, or for whom it names | nothing: another has to |
| `field_not_yours` | a field he sent is not for him; `faults` say which | to leave it out |
| `not_yours_to_give` | he gives what he does not hold himself | who holds it gives it |
| `longer_than_his` | he gives it for longer than he has it | an earlier end |
| `not_to_oneself` | he gives it to himself | another gives it |
| `holds_more` | who he does it to holds more than he | who holds as much does it |
| `only_looking` | he sees the system as somebody else, and changes nothing | to look no more |
| `guests_not_here` | it is not for guests | to sign in as who he is besides, if he is |
| `seated` | he sits in the seat of somebody who is made up, and what he asks changes what stays when the system is reset | to be himself again (`POST /api/seats/leave`) |
| `assistants_use_tools` | an assistant asks an address that is no tool | the tool |
| `nothing_new` | the system as a whole may only be looked at for now; `GET /api/me/permissions` says so too (`only_looked_at`), and `x-always` in the description which addresses go on all the same | to wait until it goes on |
| `not_opened` | the module is closed, to look at too (`closed` of `GET /api/me/permissions`) | that it is opened |

Roka's own addresses refuse with these besides, 422 where nothing is said:

| About | Codes |
| --- | --- |
| an account | `login_missing`, `username_invalid`, `email_invalid`, `address_taken`, `login_taken` (409; 422 where one who is gone had it), `account_unknown`, `account_shut`, `no_email`, `not_a_program`, `registration_closed` (403) |
| a password, a code, a passkey | `password_too_short`, `password_too_long`, `password_too_easy`, `password_known` (one of the hundred thousand most used), `code_wrong` (401 at the login), `passkey_invalid`, `passkey_not_asked`, `passkey_there_already`, `too_many_passkeys`, `passkeys_unavailable` (503), `no_passkey`, `shows_nothing_anew`, `factor_not_begun` (409), `last_second_factor`, `last_way_in`, `link_void`, `link_outgrown` (whoever gave the link holds less by now than the account) |
| a guest | `guest_by_username`, `password_of_guest`, `not_a_guest` |
| a system for trying | `not_a_seat`, `not_a_session`, `account_shut`, `reset_under_way` (409) |
| looking as another | `is_himself`, `account_shut`, `not_a_person`, `not_looking` |
| what pages remember for him | `kept_of_another` (409), `kept_too_large` |
| a key of one's own | `too_many_keys`, `own_keys_off` (403) |
| a link to sign in by | `link_void`, `code_required` and `code_wrong` (401), `letter_just_sent` (429), `mail_sign_in_off` (403) |
| a telephone number | `number_invalid`, `number_not_reached`, `no_number` (404), `text_sign_in_off` (403), `no_way_to_send` (501) |
| signing in elsewhere | `login_over` (400), `not_known_here`, `sign_in_here_first`, `somebody_else` (403), `tied_already` |
| roles, grants, shares, standing in | `held_already`, `role_not_held`, `role_not_to_stand_in`, `stands_in_for_himself`, `role_unknown`, `role_exists` (409), `role_name_invalid`, `role_not_for_place`, `permission_unknown`, `permissions_missing`, `place_unknown`, `place_missing`, `place_not_wanted`, `administrator_stays`, `last_administrator`, `kind_not_shareable`, `until_has_passed`, `until_too_late`, `at_is_to_come` |
| settings, notices, language | `setting_does_not_fit`, `setting_is_for_all`, `hours_invalid`, `range_invalid`, `notice_unknown`, `channel_unknown`, `quiet_empty`, `language_unknown`, `zone_unknown` |
| the audit | `no_keys` |
| files | `file_unknown`, `file_too_large` (413), `file_type_not_allowed`, `file_has_virus` (422 as it is sent or put on a record, 409 as it is asked for), `file_not_checked_yet` and `file_not_checked` (409), `file_not_held`, `scanner_not_set`, `file_being_looked_at` (409), `picture_unreadable`, `upload_broken`, `part_unknown`, `parts_missing` (`about` has which), `too_many_unsent`, `too_many_loose`, `too_many_at_once` (429), `file_not_kept` (503) |
| what a letter takes along, a file that is made | `mail_invalid`, `mail_too_large`, `mail_file_gone`, `mail_file_held`, `file_type_not_kept` |
| changes, webhooks, what others send | `kind_unknown`, `after_invalid`, `delivery_waiting`, `source_unknown`, `not_stuck`, `event_unknown`, `body_invalid`, `not_from_there` (401) |
| what a task does (`tasks`), a message of a stream | `scratch_full`: what it puts by for the while is more than it said; `key_not_words` |
| what is old | `record_is_not_old`, `old_is_on` (also of `POST /api/old/unpack-all`, by `cold.on`), `room_too_small` (`values` have `needed` and `left`, in bytes) |
| what the clock does | `round_paused`, `round_rests`, `round_never_waits`, `round_under_way`, `round_not_due` |
| GraphQL | `question_invalid`, `question_too_large`, `question_unknown` (400); with a part of an answer `not_told` (403), `not_a_part` (409), `not_sent_live` and `question_too_large` ([there](graphql.md#what-comes-back)) |
| what a machine does | `last_for_requests`, `last_for_rounds`: no other one would be left that does it |
| who is let in: an assistant, another system | `client_unknown`, `redirect_unknown`, `challenge_method_unknown`; `system_off`, `not_let_in`, `asked_too_long_ago`; `no_secret` where a public one is to have one |
| assistants | `not_waiting`, `tool_gone` where he says yes to a change that waited |
