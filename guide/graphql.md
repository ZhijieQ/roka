# GraphQL: several addresses in one question

What the system answers by `get` and `list` can be asked in GraphQL too: several addresses at once, of each only the fields that are wanted, and from a record on to those it names and those that name it. Nothing is declared for it: the types come from the routes and the records.
It is off until the feature `graphql` is asked for and the system says so:

```rust
use roka::graphql::{Graphql, Known, Limits};

App::new("shop", env!("CARGO_PKG_VERSION"))
    .graphql(Graphql::new())
```

## A question

```graphql
query Store($store: String!) {
  stores(id: $store) {
    data {
      name
      products(limit: 3) { total data { name price { amount currency } } }
    }
  }
  orders(limit: 10, status: "placed") {
    data {
      placed_at
      lines { quantity product { label record { stock } } }
    }
  }
}
```

It is sent to `POST /api/graphql` as `{"query": …, "variables": …, "operationName": …}`, or by `GET /api/graphql?query=…&variables=…`.

| In a question | Is |
| --- | --- |
| `orders`, `order` | `GET /api/orders`, `/api/orders/{id}`; further parts of an address follow with `_`. What an address takes is given by the same names, as text in the same way (`status: "placed,paid"`) |
| `store` beside `store_id` | the record that is named, as its kind's list has it; null where he does not see it |
| `record` in a field told with its label (`Ref`) | the same |
| `products` in a store | those of the list of products that name it, `limit` of each (5) and how many there are: where that list has `.filter(Product::store_id).group(Product::store_id)` |
| `lines` in an order | its rows, where the module says `.part_of_each::<Line>("lines")`: whoever sees the order sees all of them. Rows that some of those do not see stay a `.part` |
| `Long`, `Decimal`, `DateTime`, `Date` … | whole numbers of 64 bits, so also the `amount` of money in its smallest unit; decimals as text; moments and days as everywhere |
| `JSON` | what has no fixed shape: it comes whole |

What is not there: an address that is `.confirmed()`, shows something once or gives a file; a kind without a `list`.

- Every part is asked of its address, through the same door: who may ask, which records, which fields are covered. Who asks is found out once.
- However many records there are, what is wanted of them is asked once for up to 200 of them, never once for each. What does not wait for each other is asked side by side.
- What changes something has its own address: there is no mutation. A question by `GET` can be heard live, as [any other](live.md); an address that keeps something between two answers (`Visit` with `.live()`) cannot stand in it.

## How large it may be

It is reckoned before anything is asked, from the question alone:

```rust
.graphql(Graphql::new().limits(Limits { asks: 15, ..Limits::default() }))
```

| `Limits` | Is | Usually |
| --- | --- | --- |
| `depth` | fields one within the other | 12 |
| `fields` | fields in all, those of a fragment as often as it is used | 500 |
| `asks` | addresses asked for it; as many requests it counts as against the limit of whoever asks | 30 |
| `rows` | records, by the `limit` of each list | 10 000 |
| `together` | addresses asked at the same time, each on a connection of its own | 4 |

A system that answers only its own pages can know its questions: they stand in the program, are asked as `?id=front`, and one that does not fit keeps it from starting.

```rust
const FRONT: Known = Known { id: "front", question: include_str!("front.graphql") };

.graphql(Graphql::new().known(&[FRONT]).only_known())
```

What a page begins with, and wants whole, needs no question: `Whole` names the addresses, and `GET /api/graphql?id=begins` has each in `data` by what stands there, as that address answers. In place of eight requests it is one, he is found out once, and what
one of them refuses is among the `errors` alone.

```rust
const BEGINS: Whole = Whole { id: "begins", addresses: &["/api/me", "/api/me/permissions", "/api/changes?kinds=person"] };

.graphql(Graphql::new().whole(&[BEGINS]).only_known())
```

## What comes back

`{"data": …, "errors": […]}`, with 200. A part that was refused is null, the rest is there, and its error has the `path` and in `extensions` what the address said: `status`, `code`, `values`.
A question that is not asked at all is answered with 400 and `errors` alone:

| `extensions.code` | Is |
| --- | --- |
| `question_invalid` | it is no GraphQL, or asks for what there is not; `locations` says where |
| `question_too_large` | `values` have `what` (one of the limits), `is` and `most`. What an answer brings along that is no list is counted as it comes: then only that part is refused, with 422 |
| `question_unknown` | there is no question of this `id`, or only known ones are answered |

Three more stand with a part: `not_told` (403) where it is asked what there is, `not_sent_live` (422), and in a `Whole` `not_a_part` (409): this address is answered as who he is himself, and he sits in the seat of another in a system for trying. Ask it alone.

What there is to ask for is told, as GraphQL asks it (`__schema`) and as text at `GET /api/graphql/schema`, to whoever may read the [description](calling.md): anybody in development, in production whom `App::interface` names.

## When to take it

For programs of others that want several things joined in a way no address has, and for a page that would else ask one thing after the other. A page that needs one list is best asked for by its address: that is the same work without the question.
