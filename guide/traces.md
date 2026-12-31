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

What is erased of a person, or put aside or pressed, agrees all the same: the mark is made of a digest of what may be erased, and the random part of it goes along with it. Of fields taken out of the history of a record (`Tx::erase_history`) what is left of the line is signed anew as they go, where the line was still what had been written: without that note it counts as altered, whoever took them out.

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

They come by themselves. The log is one JSON a line on stderr, one line for each request and each time a task is done; `RUST_LOG` says how much, of the log alone: with `warn` the traces stay as they are. It is not sent by OTLP: the deployment collects it.
Traces and metrics go to an OpenTelemetry collector where the deployment names one, by OTLP over HTTP. Without it they are not sent, and the number of a trace stands all the same in the log, in the
audit and in an answer that says 500. There is no `/metrics` to be fetched: Prometheus takes OTLP itself. OTLP by gRPC (port 4317) is not there: every collector takes both.

To look at it on your own machine, one container has a collector with Tempo, Prometheus and Grafana behind it:

```sh
docker run --rm -p 3000:3000 -p 4318:4318 grafana/otel-lgtm
APP_OTLP_ENDPOINT=http://127.0.0.1:4318 cargo run -- serve    # then Grafana at http://127.0.0.1:3000, Explore
```

| | |
| --- | --- |
| `APP_OTLP_ENDPOINT` | the collector, `http://collector:4318`; `/v1/traces` and `/v1/metrics` come behind it |
| `APP_OTLP_HEADERS` | what a collector asks for that takes not everybody: `Authorization=Basic%20dXNlcjpwYXNz,X-Scope=shop`. A secret: like any other setting it may stand in a file |
| `OTEL_RESOURCE_ATTRIBUTES` | more that is to stand with all that is sent: `host.name=till-1`. What the program says of itself (below) it does not change |
| `OTEL_METRIC_EXPORT_INTERVAL` | how often metrics are sent, in milliseconds; 60000 |

No other `OTEL_…` setting does anything: not `OTEL_SERVICE_NAME`, not `OTEL_EXPORTER_OTLP_ENDPOINT` and its like, not `OTEL_TRACES_SAMPLER`, not the limits of a span (`OTEL_SPAN_ATTRIBUTE_COUNT_LIMIT`) nor of what waits
(`OTEL_BSP_MAX_QUEUE_SIZE`). Where one is set, the log says so once as the program starts, by its name and never by its value. A span keeps 128 attributes and says how many more there were.

All of it says whose it is: `service.name` and `service.version` from `App::new`, `deployment.environment.name`, and `service.instance.id`, which is `APP_MACHINE` with a part that is another each time
the program starts, so that the old and the new one of an upgrade are told apart.

| Span | Called | With |
| --- | --- | --- |
| a request | `POST /api/orders/{id}/payment`; `POST` alone where there is no such address | `http.request.method`, `http.route`, `url.path`, `http.response.status_code` |
| a statement, in any of the others | `SELECT shop.orders` | `db.query.text` with `$1` for what was given to it, `db.system.name`, the code of an error |
| a call to another system | as you name it | `peer.service` |
| a task | `task mail` | `app.task.id`, `app.task.tries`, `app.task.outcome` |
| a round | `round hooks.tail` | `app.round.tries` |

A task that is due at once goes on in the trace of the request that put it in, so request, statements, task and the tasks of that task are one trace. One that is due later, one of a batch and every try after
the first have a trace of their own, with a link to where they come from. A trace somebody from outside sends (`traceparent`) is only a link: he does not get to choose ours. Nothing is sampled here, that is
for the collector, which sees the whole of a trace before it lets go of it.

| Metric | By |
| --- | --- |
| `http.server.request.duration` | method, route, status |
| `db.client.operation.duration` | what the statement does, the database, the code of an error |
| `db.client.connection.count`, `.max`, `.pending_requests` | pool; in use or idle |
| `app.tasks.duration`, `.due`, `.oldest_due_age`, `.stopped` | task and how it went; lane |
| `app.rounds.duration`, `app.calls.duration`, `app.glances.duration` | which, and how it went |
| `app.http.shed`, `app.calls.let_go`, `app.calls.retried`, `app.cache.hits`, `app.cache.misses`, `app.hooks.held_back`, `app.records.mistakes` | |

Names, units and attributes are those of the [semantic conventions](https://opentelemetry.io/docs/specs/semconv/) where they have one. Times are in seconds. Your own come by
`opentelemetry::global::meter("shop")`, and your own spans by `tracing::info_span!`, with what `otel.name`, `otel.kind`, `otel.status_code` and `otel.status_description` say.

What is not in any of them: the values given to a statement, what a body says, cookies, keys, and the text of an error, which may have in it what somebody typed. A span only says that it went wrong and by
which code; the text is in the log, under the same number. In a span of your own stands what you put there.

A collector that is away, slow or busy (429, 502, 503, 504) holds nothing up. What it did not take is sent again, after as long as it asks for, five minutes at most, or after 1 second, then 2, up to 30.
Up to 8 MB of spans wait meanwhile (some 15,000), and what is more is lost; metrics are sums since the start, so the next ones have all of it. The log says it once when the collector goes and once when it is back, with how
long it was and how many spans were lost. As the program stops it sends what it still has, once, for 5 seconds at most.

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
