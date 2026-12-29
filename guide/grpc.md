# gRPC: programs of others, by a client made for them

Every address of the system that takes and gives JSON can be called in gRPC too: whoever writes a program in another language makes a client of one `.proto`, with all types.
Nothing is declared for it. A call becomes the request of its address and goes through the same door, so who may, what is checked, what comes twice and what is written down are its own.

It is off until the feature `grpc` is asked for and the system says so:

```rust
use roka::grpc::Grpc;

App::new("shop", env!("CARGO_PKG_VERSION"))
    .grpc(Grpc::new(include_str!("../shop.proto")))
```

## The file

The numbers of the fields are what binds others, and they stand in the `.proto` alone: it is kept in the project, written by a command and not by hand. Begin with an empty one.

```sh
touch shop.proto
cargo run -- proto shop.proto                  # writes it, with the numbers that stand there
cargo run -- proto --since released.proto      # fails with each thing that breaks a client made of that one
```

- What is there keeps its number, what is new gets the next, and the number of what is gone, or is of another type now, is `reserved`. The command says what of it breaks clients.
- Where the routes say something else than the file, the program does not begin, nor passes `check`: it says what differs. Write the file anew.
- A test that puts routes of its own beside the system needs it without `.grpc(…)`: give it a function of its own, as `system()` in `examples/shop`.
- Numbers nobody was given yet need not be kept: put the released file back, and write it again.

| In the system | In the file |
| --- | --- |
| the module `orders` | `service OrdersService`, and its types in `message Orders` |
| `operation("/api/orders/{id}", refunding, refund)` | `rpc OrderRefund`: by the name the route has in the audit, `orders` left off; `.named(…)` gives another |
| what stands in the address and behind the question mark | fields of the request, side by side; what is sent is its `body` |
| ids, moments, days, decimals, a `Choice` | `string`, as in JSON; a choice is no `enum`, for an old client would read a new one as nothing |
| `Money` | `int64 amount` in the smallest unit, and `string currency` |
| `Option`, and all that somebody sends | `optional`: what is not said is told from 0 and from "" |
| `Edit` | `optional`; to empty some, name them in `emptied` |
| what has no fixed shape | `string` with JSON in it |
| `.live()` | another method besides, `…Live`, which streams: the answer, and again whenever it has become another |

Not there: what takes or gives a file, and of a list `group`, `each` and `columns`. Roka's own modules are left out unless they are named: `Grpc::new(…).with(&["accounts"])`.

## Calling it

It is HTTP/2 without TLS on the port of everything else (`grpc://…` beside `http://…`); a proxy in front has to pass HTTP/2 on, as Caddy does with `reverse_proxy h2c://…` and nginx with `grpc_pass`.
What a request has in its headers a call has in its metadata, by the same names in small letters:

| Metadata | Is |
| --- | --- |
| `authorization` | `Bearer …`, a [key](accounts.md) or the token of a system that signs in elsewhere; no cookie is looked at |
| `idempotency-key` | needed where the address needs it; the file says so at each method |
| `if-match`, `try` | the version that was seen; only to try it |
| `grpc-timeout` | set by the client from its deadline: the work ends then, in the database too, and nothing of it is kept unless it was being committed |

With the answer come `etag` and `idempotent-replayed`, and `answer: none` where there was nothing to say (204) and the message is empty.

```sh
grpcurl -plaintext -H "authorization: Bearer $KEY" -d '{"limit": 3}' localhost:8080 shop.OrdersService/ListOrder
```

`grpc.health.v1.Health` says what `/readyz` says; an instance that began without `requests` ([machines](instances.md#what-each-machine-does)) says that it does not serve, and answers a call `UNAVAILABLE`. What there is to call is told by reflection and at `GET /api/grpc.proto` to whoever may read the [description](calling.md): anybody in development, in production whom `App::interface` names.

## What comes back when it is refused

| Status | Where the address says |
| --- | --- |
| `INVALID_ARGUMENT` | 400, 413, `input_invalid` |
| `UNAUTHENTICATED`, `PERMISSION_DENIED`, `NOT_FOUND` | 401, 403, 404 |
| `ALREADY_EXISTS` | `already_exists` |
| `ABORTED` | `changed_meanwhile`: read it again |
| `FAILED_PRECONDITION` | any other 409 or 422: a rule of the business |
| `RESOURCE_EXHAUSTED`, `UNAVAILABLE` | 429; 503, but `took_too_long` is `DEADLINE_EXCEEDED` |
| `INTERNAL` | 500 |

The details (`google.rpc.Status`, which every library reads) have an `ErrorInfo` whose `reason` is the code and whose `metadata` are the values told with it, a `BadRequest` with each field that is wrong, and a `RetryInfo` where it is said when to come again.

## Asking another system

A partner that speaks gRPC is a [partner](outside.md) as any other. Make the messages of its `.proto` (`tonic-prost-build` in a `build.rs`, without client and server), and ask:

```rust
const SHOP: Partner = Partner::new("shop", SHOP_URL).key(SHOP_KEY);

let which = shop::orders::GetOrdersIdRequest { id: Some(id) };
let asked: Result<shop::orders::OrderOpened, Refused> =
    roka::grpc::ask(&visit, &SHOP, Twice::Harmless, "/shop.OrdersService/GetOrdersId", &which).await?;
let order = match asked {
    Err(no) if no.status == 5 => return Ok(Json(None)),
    other => other?,
};
```

Its key, its breaker and how long it may take hold as for a call by HTTP, and it is told how long is waited for it. `Refused` is what it says no with (`status`, `reason`, `values`); passed on, it is a 422 `<partner>_refused`.
Whoever answers in its place (`App::simulates`) reads a call with `grpc::asked` and answers with `grpc::answered`.

## When to take it

For programs of others in Go, Java or .NET that call often and want types; between two systems of your own that have a database each. For a page, JSON: no browser speaks gRPC by itself, and there is a [client](calling.md) for it.

Tried until now with a client in Rust; not yet with one in Go, Java or .NET, nor with a proxy in front.
