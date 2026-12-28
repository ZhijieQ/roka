# Written down: the audit, logs, traces and metrics

## The audit

It is written by itself. What code adds:

| Say | By |
| --- | --- |
| a few words beside it (everybody who sees the history sees them) | `tx.note("reason", reason)`; where there may be several of it, `tx.note_one_of("role", role)`: a list under that name |
| what it is about, where no record is changed: what is no `Resource`, or one left as it is | `tx.about("kind", id)` |
| who sees what was done with a record | `Resource::history`: `Some(may(VIEW))`; without it nobody |
| lines of another kind with the same id that belong to it | `Resource::history_with` |
| only that a field changed | `#[record(secret)]` |

SQL of your own (`execute`) and rows of no kind (`insert_rows`) leave one line that names the operation, not what changed.

Whoever asks for a record by its id that is there and that he does not see is told `not_found`, as of one that is not, and the audit has it as refused: `not_found`, with
the record. So do `find`, `open`, `lock` and all else that takes an id. What you look up by a query of your own says it with `Refusal::unseen(Order::NAME, [id])` in place of
`Refusal::not_found()`; ids that nothing has leave no line.

A page reads what was done with one record at `GET /api/history?kind=order&record_id=…`.

## Whether it was altered

The login the program runs by cannot change what is written. Whoever has the database itself can. What of the audit is proved shows it afterwards: a line that was altered, taken
away or put in, and which one it was.

Nothing is proved until somebody who holds `settings.manage` over everything chooses it, by `PUT /api/audit/proof`: each kind of record that is written (not one that is `SHOWN_ONLY`), and what is of no record, `sign_in`, `rights`,
`settings` and `other`. It holds from a minute later on; for what is older nothing is claimed, and the page and the command say since when. That it was chosen or no longer is, and by whom, is itself
always proved: switched off for an hour, that hour is seen. What is not chosen costs nothing as it is written; what is, each instance asks twice a minute. It needs `APP_KEYS`; without them it is refused with `no_keys`.

| | |
| --- | --- |
| each line | has a mark made of all that is in it, by a key the system keeps sealed. Nobody waits for another to write |
| each minute, `audit.chain` | the new ones are put in order into a section, which has the digest of the one before and is signed |
| outside | a copy of each section goes to a place of yours, where there is one |
| each day, `audit.check` | what is new is read, and a thirtieth of what is older. What does not agree is told by [`roka.watch`](watch.md), with when it was, what and whose |
| `GET /api/audit/proof` | what is chosen and since when, up to when all agrees, what does not |
| `POST /api/audit/proof/{id}/seen` | somebody has looked into it and says what it was: it is told no more, and stays in the list |
| `audit check [--from <day>]` | reads all of it at once, says the first place that does not agree, and fails where there is one |
| `audit restored` | to be run once the database was put back to an earlier day: a new row of sections begins, signed as such. Without it the sections made since are missed |

| `fault` | |
| --- | --- |
| `gone`, `altered`, `added` | a line that is there no more; one that says something else; one the program did not write |
| `section_gone`, `section_altered` | the same of the sections |
| `choice` | what is to be proved was altered past the program; it is put right again by what was signed |

What is erased of a person, or put aside or pressed, agrees all the same: the mark is made of a digest of what may be erased, and the random part of it goes along with it.

A place outside is given by the system built on Roka:

```rust
app.share(ProofOutside(Box::new(place)))
```

`ProofPlace` says whether it is set, whether there is anything, and reads and writes a file by its name. Let the program write there and read, and neither replace nor remove.
`App::suggests_proof(&["order", proof::RIGHTS])` marks what you think should be chosen; it chooses nothing.

What it does not guard against:

- Something false that the program itself writes: it is proved that it was not altered since, not that it is true.
- Somebody who has the database, `APP_KEYS` and the place outside at once. Keep the keys away from the database, and the copies where nobody can overwrite them.
- A line taken away less than a minute after it was written, together with its mark, before it is in a section.
- Without a place outside: the whole of it taken away, with all that says it was ever there.
- Whether what is known of a person was erased by the system or by hand, where the random part went too.

## Logs, traces and metrics

They come by themselves. The log is one JSON a line on stderr, one line for each request and each task; RUST_LOG says how much. With `APP_OTLP_ENDPOINT=http://collector:4318` traces and metrics go to an
OpenTelemetry collector, by OTLP over HTTP; without it they are not sent, and the number of a trace stands all the same in the log, in the audit and in an answer that says 500. No text anybody sent, no key and
no value of a statement is in any of them. There is no `/metrics` to be fetched: Prometheus takes OTLP itself. Not there either: spans for tasks and rounds, and for single statements.

## Where time and memory go

With the feature `profiling` and `APP_ADMIN_LISTEN=127.0.0.1:6060` the program gives files for pprof, at an address of its own that asks nobody who he is: keep it to the inner network.

| | |
| --- | --- |
| `/debug/processor?seconds=10` | where the time goes |
| `/debug/memory?seconds=10` | where what is allocated comes from |
| `/debug/busy` | what was kept by itself the last time requests waited for ten seconds |

For the memory the program says in its `main.rs`:

```rust
#[global_allocator]
static MEMORY: roka::Allocator = roka::Allocator;
```
