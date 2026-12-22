# The interface as those who call it meet it

What a page, a telephone or another system has to know. The same for every system on Roka.

## Where it is written

`shop openapi` (the command of every system; it needs its settings and a database that answers) writes OpenAPI 3.1: every address, the system's and Roka's own, with who may, what it takes, what it gives, and how each
field of a list is written. Look there for the body of `PUT /api/settings/{name}`, of `/api/me/notices/choices` and the like. It does not have:

| Not in it | What there is |
| --- | --- |
| the codes of refusals | below |
| `If-Match` | below |
| a file | `GET /api/files/{id}`, with `?small` the small one of a picture; who sees its record gets it |
| other systems that send | `POST /api/inbound/{source}`; a `GET` where the source asks first |
| signing in elsewhere | `GET /api/auth/with/{name}/start?next=/where`, `…/callback`; `GET /api/auth/ways` says which there are |
| assistants | `/mcp`, `/api/oauth/token`, `/.well-known/oauth-protected-resource`, `/.well-known/oauth-authorization-server` |
| whether it lives, whether it is ready | `GET /healthz`, `GET /readyz` |
| what a module brings as plain axum | the module says it |

What people see is not in the answers: a refusal has a code, an amount is in the smallest unit, a moment is in UTC.

## What is sent with a request

| Header | When |
| --- | --- |
| `Idempotency-Key` | most `POST` and `PATCH`: the description says which, and without it they are a 400. A `PUT` or `DELETE` may have one. Made when the form opens; the same again while there was no answer; a new one after an answer, whatever it was. Kept for a day |
| `If-Match: "3"` | the version he saw, where the record has one: changed since by another, it is a 409 `changed_meanwhile` |
| `Accept: text/event-stream` | a `get` that is `.live()`: the whole answer at once, and again whenever it has changed; an event `end` with the refusal when it is no longer for him |
| `Authorization: Bearer …` | the key of a program, or the token of a device; a browser has its cookie |

## Asking a list

| Written | Gives |
| --- | --- |
| `page=2&page_size=50` | pages from 1 on, for people; `total` with the first and with `count=true`, no further than 10000 (`total_is_capped`) |
| `limit=100`, then `cursor=…` | on and on, for programs: `next_cursor` is left out at the end; good for an hour, for the same question |
| `sort=-placed_at` | one field, with a minus the largest first; without it the newest first |
| `search=tea green` | every word is in one of the fields it searches |
| `status=placed,paid` | one of these |
| `status=!cancelled,!refunded` | none of these; what is empty is none of them |
| `boss_id=`, `boss_id=!` | empty, not empty |
| `due_on=2027-01-01..2027-01-31` | from one to the other with both ends, one of them may be left out; of days, moments, numbers, amounts |
| `placed_at=2027-01-01T00:00:00Z..2027-01-01T23:59:59.999999Z` | a moment is written whole: a day has no beginning without a time zone, so whoever asks works out both ends |
| `total=EUR:1200..EUR:5000`, `weight=kg:1.5..` | an amount in the smallest unit behind its currency, a quantity behind its unit |
| `id=…,…` | those of these ids, in every list |

At most 200 at once; more, or a field the list does not name, is a 400 `query_invalid` whose `faults` say which.

## Refusals

`application/problem+json` with `status` and `code`; the code never changes its meaning. `faults` say the field (`lines.0.quantity`) and what is wrong with it: `required`, `invalid`, `too_long`,
`too_short`, `too_large`, `too_small`, `unknown`, or a code of the system. `given` is what was there, where the code says so. A 429 has `Retry-After`.

| Status | Code | When |
| --- | --- | --- |
| 400 | `malformed`, `query_invalid`, `cursor_invalid` | no JSON; a list asked wrongly; a cursor that is over or of another question |
| 400 | `idempotency_key_missing`, `idempotency_key_invalid` | |
| 400 | `if_match_invalid`, `if_match_unchecked` | not a version; this address has none to compare |
| 401 | `not_signed_in` | |
| 401 | `login_failed`, `code_required`, `confirmation_required` | the login or the password is wrong; his second factor is asked; he has to show again that it is he |
| 403 | `not_allowed` | he sees it and may not. `reason`: `no_permission`, `out_of_scope` (he has it, not here), `not_yours`, `field_not_yours`, `not_yours_to_give`, `holds_more`, `assistants_use_tools`; `permission` is the one that is missing |
| 403 | `second_factor_missing`, `cross_site` | he has to set one up first; sent by another site |
| 404 | `not_found` | it is not there, or not for him: nobody is told which |
| 408, 413, 415 | `body_too_slow`, `body_too_large`, `not_json` | |
| 409 | `changed_meanwhile` | by somebody else since |
| 409 | `already_exists` | a unique constraint, with the field where that is known |
| 409 | `idempotency_conflict`, `shown_once` | the same key with something else; the secret was given before |
| 422 | `input_invalid`, `reference_unknown` | see `faults`; it points to what is not there |
| 422 | a code of the system | what the business does not allow now |
| 429 | `too_many_requests`, `too_many_attempts`, `letter_just_sent` | |
| 500 | none, but `trace` | the program's mistake: the log has it under that number |
| 503 | `busy`, `took_too_long`, `database_away`, `not_ready` | again later, with the same key |

Roka's own addresses refuse with these besides, 422 where nothing is said:

| About | Codes |
| --- | --- |
| an account | `login_missing`, `username_invalid`, `email_invalid`, `address_taken`, `login_taken` (409; 422 where one who is gone had it), `account_unknown`, `account_shut`, `no_email`, `not_a_program`, `registration_closed` (403) |
| a password, a code, a passkey | `password_too_short`, `password_too_long`, `password_too_easy`, `code_wrong` (401 at the login), `passkey_invalid`, `no_passkey`, `factor_not_begun` (409), `last_second_factor`, `last_way_in`, `link_void` |
| a telephone number | `number_invalid`, `number_not_reached`, `no_number` (404), `text_sign_in_off` (403), `no_way_to_send` (501) |
| signing in elsewhere | `login_over` (400), `not_known_here`, `sign_in_here_first`, `somebody_else` (403), `tied_already` |
| roles, grants, shares | `role_unknown`, `role_exists` (409), `role_name_invalid`, `role_not_for_place`, `permission_unknown`, `permissions_missing`, `place_unknown`, `place_missing`, `place_not_wanted`, `administrator_stays`, `last_administrator`, `kind_not_shareable`, `until_has_passed`, `until_too_late` |
| settings, notices, language | `setting_does_not_fit`, `channel_unknown`, `quiet_empty`, `language_unknown`, `zone_unknown` |
| files | `file_unknown`, `file_too_large` (413), `file_type_not_allowed`, `file_not_sent`, `file_being_looked_at` (409), `picture_unreadable`, `upload_broken`, `too_many_unsent` (429), `direct_upload_unavailable` (503) |
| changes, webhooks, what others send | `kind_unknown`, `after_invalid`, `hook_unknown`, `delivery_waiting`, `source_unknown`, `not_stuck`, `event_unknown`, `not_from_there` (401) |
