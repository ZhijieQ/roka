# The database: transactions, reports, migrations

What a kind of record is, who sees it and how it is changed: [data](data.md).

## Requests and transactions

A handler takes `Tx` when it changes something, `Reader` when it only looks, `Report` when it is a report or an export: that one reads
the copy of the database where there is one. `Ok` commits, an error takes everything back; there is no begin or commit to write.
A `Tx` does all a `Reader` does.

- The handler may run up to three times (two transactions stopped each other): leave no trace outside the transaction.
- Call no other system in it: `tx.enqueue(task)` ([tasks](tasks.md)).
- `tx.now()` and `tx.new_id()` give the moment and new ids: take neither from the machine.
- Nothing to lock, and yet one after another (count his loans, then add one): `tx.one_at_a_time(&format!("loans of {account}")).await?`
  before counting. Where two want the same thing (a room at an hour), lock the thing and then look whether it is free: the second waits, and
  finds what the first made. That is an operation of the room, `POST /api/rooms/{id}/book`.
- `.if_exists("code")` after an insert names the refusal of a unique constraint, a 409; `.if_missing("code")` after a find turns 404 into
  422 with that code.
- In a task, long counting reads the copy by `job.report()`.

### Reports, and a copy that follows

`APP_DATABASE_URL_REPORTS` names a read replica of PostgreSQL. What takes a `Report`, a list that is given as a file, and `job.report()` read it; all else reads the database itself. Nothing old is read there: it is
asked first how far the database has written, and waited for until the copy has come so far, for `APP_REPORTS_WAIT` (2 s) at most. After that, and where the copy is away, the database itself is
read. Without the setting it is the same code.

Large tables are not split into partitions; the ids go up with time, so what a list shows lies together. What is done with goes [aside](warm.md) long before that.

## Migrations

The command `tables <kind>` prints the tables of a kind as a migration would make them, with the CHECK of each `Choice`, the key and the
indexes its lists and rules ask for: fill in what the ids refer to, and the limits. `check`, and the start, compare tables and records and
say all that does not fit at once (`shop.orders.paid_at may not be empty, the field may`); nothing changes a table but a migration.

`migrations/` in each module, files by name, taken in by `roka::migrations!`; `App::migrations` in the order they need each other. The `build.rs` of the crate says
`fn main() { roka_build::embeds(["migrations"]); }`, with `roka-build` in `[build-dependencies]`: a file that is new, altered, renamed or gone then has that crate built again by itself, and without it the crate
does not compile. Named by the time they
are written, in UTC (`20260114093000_paid.sql`, `date -u +%Y%m%d%H%M%S`), two people who write at once do not take the same number. `migrate` runs each that a database
has not run yet, in the order of the names: one that comes in late with an earlier name runs after the later one where that has run, and before it in a new database. So
what is not installed anywhere takes the time of now when it is put to files with later names. What cannot
run in a transaction stands alone in a file whose first line is `-- no transaction`. `roka.letter_pairs(column)` is the function of an index a
search needs: `USING gin (roka.letter_pairs(name))`. A statement with `roka.wanted_pairs(…)` in it is planned each time for the words that are looked for.

Of the tables of Roka a system names one: a foreign key may point to the primary key of `roka_accounts.account`, which stays as it is, and so does the row of an account that is closed. The others change with Roka.

What Roka keeps for a system is changed in a migration by its functions, never by its tables:

| `SELECT …` | When |
| --- | --- |
| `roka_tasks.alter_input('shop.print', $$ input \|\| '{"copies": 1}' $$)` | a task is given something else: those that wait, stopped ones too, are changed by that expression over `input` |
| `roka_tasks.rename_task('shop.print', 'shop.label')` | a task has another name |
| `roka_tasks.rename_deadline(…)`, `roka_tasks.drop_deadline(…)` | a deadline has another name, or is gone |
| `roka.step_was_done(…)`, `roka.steps_from_audit(…)`, `roka.rename_step(…)` | two steps are kept apart from now on, or one has another name ([rights](rights.md)) |
| `roka_permissions.also('shop.refund', 'shop.pay_out')` | one permission becomes two: each role the firm has with the first gets the second. Those that code brings follow the code |
| `roka.places_moved()` | the file puts places within others, or takes them out: what the instances have in memory of it is old |
| `roka.numbering_start(…)`, `roka.numbering_last(…)`, `roka.running_start(…)` | a number that was counted elsewhere |

Once a version is installed somewhere, a test says so: `roka_testing::migrations_block_nobody(&app(), &["shop/00004_paid.sql"]).await`, the last
file of each module that went out. It runs all files and looks at what the database did: a later file that writes a table of before anew, or reads
one whole while nobody may write to it, is told. Then: a constraint `NOT VALID`, and `VALIDATE` in the next file; an index `CONCURRENTLY`, alone.
For a table that stays small, a line `-- may lock shop.kinds: why` in the file.

### Before a version comes, and before one goes back

There are no migrations backwards. A program that is older than the tables runs on them as long as it can, and says so itself:

| Command | Says |
| --- | --- |
| `migrate --try` | runs what has not run yet on a copy that has the tables and nothing in them, and says of each file which table it would keep others from, and what it takes away that the program before may go by. `APP_DATABASE_URL_OWNER` is the copy, `APP_DATABASE_URL` the database it was made from (`pg_dump --schema-only`) |
| `fits` | how this program does with the tables of its records as they are. `wrong`: it cannot work with them. `loose`: the tables let something be that it fails to read, a state it does not know, a field that may be empty now. `unread`: of these, what there are rows of already. `waits`: tasks and deadlines it does not know, that wait for a program that does |

So a version that comes: `migrate --try` with the new program on the copy, `fits` with the old one there; where nothing is `wrong`, `migrate`, and change the instances
[one after another](instances.md#one-after-another). And one that goes back: `fits` with the old program on the database; where nothing is `wrong` or `unread`, change the instances back, and nothing that
was done since is lost. For that, a column that goes, goes one version after the program has let go of it, and one that comes may be empty or has a default.

`fits` knows the records of a program, not the SQL it has beside them. So `migrate --try`, and `roka_testing::migrations_block_nobody`, look at what the database had before a file and has after it: a table, a column, a
function or a unique constraint that is gone or is another, a column that has to be filled from now on. Each of these is taken for something the program before goes by, unless the file says otherwise:

| A line in the file | Says |
| --- | --- |
| `-- let go shop.orders.old since shop/0004_paid.sql` | a program that has this file does without it. Whoever comes from one before that is told all the same |
| `-- not beside the program before: why` | the tables do not show it, but the two cannot run side by side: a column means something else from now on |

What `migrate --try` cannot see is how long a file is that changes many rows: do that in a [task](tasks.md).

## Beside the system

A tool beside it asks Roka and reads none of its tables: `roka::accounts::beside` (`standing`, `logins`, `by_login`, `lived_in`,
`closed_since`, `close_again`, `end_all_sessions`) and `roka::files::beside` (`kept`, `still`, `small_name`).
