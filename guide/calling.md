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

`shop client > web/src/api.ts` writes the same as TypeScript, one file that needs no other:

```ts
import { api, around, outcome } from './api.ts';

const order = await api.get('/api/orders/{id}', { id });            // what stands in the address and behind it, by name
await api.put('/api/products/{id}', { id, body: input, saw: 3 });   // what is sent; the version that was seen
const came = await outcome(api.post('/api/orders/{id}/refund', { id }));
if (!came.done && came.no.code === 'order_not_paid') …              // the codes of this address, and no others, compile
```

An address that is not there, a field that is missing and an answer read wrongly do not compile. It sends the key of each request, waits where it is told to come again within three seconds, and asks
`around.confirm` where he has to show anew that it is he. `api.every` reads a list to its end, `api.follow` hears a live answer, `api.any` asks what is known only as the page runs. A file comes back as a `File`.

A type is called in it as in the code. Two that share a name and differ are refused by the command: `#[schema(name = "StockSeen")]` on one of them gives it another.

## What is sent with a request

| Header | When |
| --- | --- |
| `Idempotency-Key` | most `POST` and `PATCH`: the description says which, and without it they are a 400. A `PUT` or `DELETE` may have one. Made when the form opens; the same again while there was no answer; a new one after an answer, whatever it was. Kept for a day |
| `If-Match: "3"` | the version he saw, where the record has one: changed since by another, it is a 409 `changed_meanwhile` |
| `Accept: text/event-stream` | a `get` that is `.live()`: the whole answer at once, and again whenever it has changed; an event `end` with the refusal when it is no longer for him |
| `try: true` | what would come of it, with nothing left behind: 204, or why not; only of an address whose description has it, any other is a 400 `cannot_be_tried` |
| `Authorization: Bearer …` | the key of a program, or the token of a device; a browser has its cookie |

## Asking a list

| Written | Gives |
| --- | --- |
| `page=2&page_size=50` | pages from 1 on, for people; `total` with the first and with `count=true`, no further than 10000 (`total_is_capped`) |
| `limit=100`, then `cursor=…` | on and on, for programs: `next_cursor` is left out at the end; good for an hour, for the same question |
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
| `can=approve,pay` | those the caller can do one of these with now: what waits for him |
| the header `Accept: text/csv`, without a page or a limit | where the description has it, all of them as a file (CSV); `columns=status:State,placed_at` says which columns and what they are called |

At most 200 at once; more, or a field the list does not name, is a 400 `query_invalid` whose `faults` say which.

## Refusals

`application/problem+json` with `status` and `code`; the code never changes its meaning. `faults` say the field (`lines.0.quantity`) and what is wrong with it: `required`, `invalid`, `too_long`,
`too_short`, `too_large`, `too_small`, `unknown`, `locked` (not to be changed now), or a code of the system. `given` is what was there, where the code says so. A 429 has `Retry-After`.

| Status | Code | When |
| --- | --- | --- |
| 406, 422 | `not_exported`, `export_too_large` | the list gives no file; more rows than it gives in one |
| 400 | `malformed`, `query_invalid`, `cursor_invalid` | no JSON; a list asked wrongly; a cursor that is over or of another question |
| 400 | `idempotency_key_missing`, `idempotency_key_invalid` | |
| 400 | `if_match_invalid`, `if_match_unchecked` | not a version; this address has none to compare |
| 400 | `cannot_be_tried` | asked to try what does not say it can be |
| 401 | `not_signed_in` | |
| 401 | `login_failed`, `code_required`, `confirmation_required` | the login or the password is wrong; his second factor is asked; he has to show again that it is he |
| 403 | `not_allowed` | he sees it and may not. `reason`: `no_permission`, `out_of_scope` (he has it, not here), `not_yours`, `field_not_yours`, `not_yours_to_give`, `longer_than_his`, `not_to_oneself`, `holds_more`, `assistants_use_tools`, `only_looking` (he sees the system as somebody else, and changes nothing); `permission` is the one that is missing |
| 403 | `second_factor_missing`, `cross_site` | he has to set one up first; sent by another site |
| 404 | `not_found` | it is not there, or not for him: nobody is told which |
| 405 | `method_not_allowed` | |
| 408, 413, 415 | `body_too_slow`, `body_too_large`, `not_json` | |
| 409 | `changed_meanwhile` | by somebody else since |
| 409 | `due_first` | something that was due of the record by now came to nothing just now; it is tried again, so come again a little later (`Retry-After`) |
| 409 | `passes_of_others` | an account was to get more, and somebody who does not hold that has a key of it, or a webhook or a source that acts as it: `about` lists them (`kind`, `id`, `account_id`, `name`, `by`: who stands for it) |
| 409 | `already_exists` | a unique constraint, with the field where that is known |
| 409 | `idempotency_conflict`, `shown_once` | the same key with something else; the secret was given before |
| 422 | `input_invalid`, `reference_unknown` | see `faults`; it points to what is not there |
| 422 | a code of the system | what the business does not allow now; the description names those of each address |
| 429 | `too_many_requests`, `too_many_attempts`, `letter_just_sent` | |
| 429 | `too_many_live` | only in the event `end`: he had more sent live than he may, and this was the oldest |
| 500 | none, but `trace` | the program's mistake: the log has it under that number. In development `cause` says it at once: each layer of the error, and the statement the database refused, without what was given to it |
| 503 | `busy`, `took_too_long`, `database_away`, `not_ready` | again later, with the same key |

Roka's own addresses refuse with these besides, 422 where nothing is said:

| About | Codes |
| --- | --- |
| an account | `login_missing`, `username_invalid`, `email_invalid`, `address_taken`, `login_taken` (409; 422 where one who is gone had it), `account_unknown`, `account_shut`, `no_email`, `not_a_program`, `registration_closed` (403) |
| a password, a code, a passkey | `password_too_short`, `password_too_long`, `password_too_easy`, `password_known` (one of the hundred thousand most used), `code_wrong` (401 at the login), `passkey_invalid`, `passkey_not_asked`, `passkey_there_already`, `too_many_passkeys`, `passkeys_unavailable` (503), `no_passkey`, `shows_nothing_anew`, `factor_not_begun` (409), `last_second_factor`, `last_way_in`, `link_void`, `link_outgrown` (whoever gave the link holds less by now than the account) |
| looking as another | `is_himself`, `account_shut`, `not_a_person`, `not_looking` |
| a key of one's own | `too_many_keys`, `own_keys_off` (403) |
| a link to sign in by | `link_void`, `code_required` and `code_wrong` (401), `letter_just_sent` (429), `mail_sign_in_off` (403) |
| a telephone number | `number_invalid`, `number_not_reached`, `no_number` (404), `text_sign_in_off` (403), `no_way_to_send` (501) |
| signing in elsewhere | `login_over` (400), `not_known_here`, `sign_in_here_first`, `somebody_else` (403), `tied_already` |
| roles, grants, shares, standing in | `held_already`, `role_not_held`, `role_not_to_stand_in`, `stands_in_for_himself`, `role_unknown`, `role_exists` (409), `role_name_invalid`, `role_not_for_place`, `permission_unknown`, `permissions_missing`, `place_unknown`, `place_missing`, `place_not_wanted`, `administrator_stays`, `last_administrator`, `kind_not_shareable`, `until_has_passed`, `until_too_late`, `at_is_to_come` |
| settings, notices, language | `setting_does_not_fit`, `hours_invalid`, `range_invalid`, `kind_unknown`, `channel_unknown`, `quiet_empty`, `language_unknown`, `zone_unknown` |
| files | `file_unknown`, `file_too_large` (413), `file_type_not_allowed`, `file_not_sent`, `file_being_looked_at` (409), `picture_unreadable`, `upload_broken`, `too_many_unsent`, `too_many_loose`, `too_many_at_once` (429), `direct_upload_unavailable` (503) |
| what a letter takes along, a file that is made | `mail_invalid`, `mail_too_large`, `mail_file_gone`, `file_type_not_kept` |
| changes, webhooks, what others send | `kind_unknown`, `after_invalid`, `delivery_waiting`, `source_unknown`, `not_stuck`, `event_unknown`, `body_invalid`, `not_from_there` (401) |
| what a task does (`tasks`), a message of a stream | `scratch_full`: what it puts by for the while is more than it said; `key_not_words` |
| what the clock does | `round_paused`, `round_under_way`, `round_not_due` |
| assistants | `client_unknown`, `redirect_unknown`, `challenge_method_unknown`; `not_waiting`, `tool_gone` where he says yes to a change that waited |
