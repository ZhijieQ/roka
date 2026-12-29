# Lists: which part, filters, orders, views, search

What a route is: [interface](interface.md).

`Listing::<Order>::new()` with `.filter(field)`, `.filter_part(Line::product)` (a field of its rows), `.sort(field)`, `.search(field)`, and
`.search_also(|typed| …)` where people say it another way than it is kept. Each needs an index, which `check` asks for:

| For | Index |
| --- | --- |
| a filter or an order | the field, then `id`; money by its currency first |
| `.sort_by([Order::status.up(), Order::placed_at.down()])`, asked by `sort=status,-placed_at` or all of it the other way | `(status, placed_at DESC, id DESC)`: the `id` as the last |
| the search | `USING gin (roka.letter_pairs(name))`, of several `roka.letter_pairs(coalesce(a, '') \|\| ' ' \|\| coalesce(b, ''))` |

It gives the fields of its own table, and names what else belongs there by its id. What those are called comes with it where it is asked for: `tells=names` adds
`"names": {"store_id": {"0198…": "North"}}`, by the field and the id, each once however many rows name it. It is one trip more for the whole page, by the same rule as a [`Ref`](data.md) is told by: one he does not
see, or that has no `label()`, is not there. Nothing is declared for it. An account by itself is called nothing; the module that knows the people says once, by `Module::called_as`, of which kind the one with the same id is called.
For more of them than their names a page asks their own list once for all it shows (`GET /api/products?id=…,…`).

`.can(["approve", "pay"])` lets it be asked for those he can do one of these with now, by the names of the `Operation`s of the kind: `can=approve,pay`. It is the operation itself that is
asked, who, `when` and `needs`: what is on such a list he can do, and what he can do is on it. It is for "what waits for me"; what the operations look at needs an index, which `check` asks for.
By the same names a row may say what he can do with it, for buttons in the list: with `tells=can` (`tells=can,names` for both) each has its `can` as an opened record does. That is one statement more for the page,
over its rows alone; who does not ask for it pays nothing.

`.view("waiting", rule, [Order::placed_at.up()])` gives some of the list a name: `view=waiting`. What "waiting", "late", "mine" are, and in which order they come, is then written here
once, not in each page. The rule is one as in `visible()`, and narrows what he sees; the order is `[]` for the newest first, and gives way to a `sort` that is asked for. It goes with every
filter, the search, `can`, every way of reading on and the file. One view at a time; a name the list does not have is a 400, never all of it. Each needs an index, which `check` asks for:

| The rule | Index |
| --- | --- |
| holds a field to one value (`Order::status.is(Status::Placed)`, `owned()`) | that field, then the order: `(status, placed_at, id)`. By `(placed_at, id)` alone the oldest that wait are found behind all that are done |
| looks at others only (`Order::paid_at.has_passed()`) | one of them; and one for the order |
| looks at records that name it (`named_by(…)`, `having(…)`) | one of what it asks of those |
| is SQL of your own (`Rule::new`) | what it says with `.looks_up(table, column)`; without that it is refused as the list is made |

A view may look at a `hidden` field of its kind: those of which one does not see it are not in it for him ([rights](rights.md#fields-only-some-see)). What it asks of records of another
kind it asks as you wrote it, whether he sees those or not. One that moves with the clock (`has_passed`) is asked anew at least every five minutes by who has it open live.

`.group(Order::customer_id)` lets it be asked in groups, `group=customer_id&each=5`: the group with the newest order first, of each the first five and how many there are, all of it of what he
sees. The field is one of the filters, no moment, amount or quantity; the index is `(customer_id, id)`, also where it is one of a few words. What stands in a field he does not see, or
names one he does not see, is in the group without a value. What was put aside as old is in none.

`.exported("orders", 10_000)` gives all of it as a file (CSV) to who asks for `text/csv`, up to so many rows: every column of the table the
caller sees, moments by his clock, amounts in whole units, a `Ref` by its label; the audit keeps who took it. What has to be told in other words, or has more rows,
is a route with a `Report` or a task.

A list of your own by `db.list(&listing, &query)` takes no condition beside: what always holds stands in `visible()`, any other is a filter, or
`db.find_all(rule)` without the pages. A day of a moment is asked by its two ends ([calling](calling.md)).
