# Told: notices, reminders, mail, words

## Notices

```rust
tx.notify(order.customer_id, Notice::words("shop.order_paid", json!({"order": id})).link(format!("/orders/{id}")).about(id))?;
```

- The key is its sort too: the module says `.notices(&["shop.order_paid"])`. The same to many: `tx.notify_all(&accounts, notice)`.
- Its text stands in every language the system has words in: with one missing it does not start, with none at all sending it is an error while the system is made. A letter likewise.
- To whoever holds a role: `tx.notify_role(&MANAGER, notice).await?`, or in one place `MANAGER.at(STORE.at(store))`: those who hold it there or around it, and who
  stands in for them; of a notice `.about(id)` those who see that record by this role. It says how many were told: with none, nobody will hear of
  it, so refuse or tell somebody else.
- `.about(id)`: who does not see that record when it goes out is not told.
- A way out beside the inbox and mail: implement `roka::notices::Channel` (`name`; `reaches`, whether he has an address there; `send`; `texts` and `text` where it
  reaches a telephone number, whose words are a `Secret` that `tx.context().reveal(words)?` opens) and give it by `App::channel(Arc::new(…))`. It sends by a task, and writes the words in no log.
- `App::notices_by_default(kind, &["mail"])`, `App::quiet_by_default(kind, from, to)` for who has chosen nothing.
- In his quiet hours what goes outside waits for their end, and says then what you wrote: name the day itself (`Text::day`), not “tomorrow”. What passes, or gets done, is a reminder.

## Reminders

A notice says once that something happened. What is still to be done is said for as long as it is so, and is gone by itself:

```rust
Module::new("orders").reminder(
    Reminder::new("shop.order_unpaid", Order::status.is(Status::Placed), paying())
        .with(|order| json!({"order": order.id}))
        .link(|order| format!("/orders/{}", order.id))
        .again(Length::WorkingDays(1, None))
        .after(Length::WorkingDays(3, None), may(REFUND)),
)
```

| Say | What |
| --- | --- |
| the name | the key of its words, which are there in every language; also the sort by which each chooses where else he is told |
| what holds | a rule over the record. It may ask the time (`Order::due.has_passed()`), and not who is calling |
| for whom | an operation, that he could do it now, or a rule. It asks for a permission or for whom it names: `owned()`, `Task::account_id.is_caller()`, or in rows of it `having(Word::account_id.is_caller().and(Word::given.is(false)))`. SQL of your own (`Rule::new`) does not say whom it names. By a permission it is for those it was given to, there; not for who holds everything (below). A permission and a name at once, `may(PAY).and(Task::account_id.is_caller())`, is refused at the start: whether somebody else may, so that it does not fall to him, cannot be told of the two together, nor where the name is one way of several, `may(PAY).and(Task::account_id.is_caller().or(Task::open.is(true)))`; a name alone, or either of the two, can |
| `.with`, `.link` | what goes into the words, and where he does it, out of the record as he sees it |
| `.again` | outside it is said again each time so long has passed since it was to be said last; without it once |
| `.after` | where it has held for so long, these are reminded too; the first go on as before |

- `GET /api/me/reminders` has all of his, what waited longest first, a hundred of a sort at most (`more`: there are others), sent live. It is worked out as he asks: who took over
  has it at once, who stands in for somebody too, who may no more or did the other of two steps (`apart`) does not; of a record he does not see there is nothing.
- Nobody marks it as read or closes it: it ends when the record is no more so.
- What is open is said anew as soon as what is said in it is another: a field he sees no more, or sees now, by a row of another kind too; and once his clock or his language is another.
- Outside it goes as a notice does, by what each chose, his quiet hours and `App::notices_by_default`; several at once go in one message. What was done meanwhile is not told,
  the rest as it is by then; and who took over in between is told with the next `.again`.
- A round (`notices.remind`) looks every minute since when each holds. `since` counts from there, also of what was so before the reminder was written. An `.after` that is changed, and an
  `.again` that is added later, count for what begins to hold from then on.
- Who may do everything, as the administrator, is not told of everything: only of what is left to him because nobody else may do it there, whoever did the other of two steps (`apart`) counted out.
  It is the same as `nobody_holds` says ([rights](rights.md)); whom a column names (`Task::account_id.is_caller()`) may too, as long as his account is in use. `can` of the record says all the same that he can do it.
- `Length::WorkingDays(n, place)` in `.again` and `.after` is written in the code; `Length::WorkingDaysSet(&GIVEN, place)` is a setting, `.for_all()` and of `.least(1)`.
- The condition wants an index, as a list does.
- How it is worked is chosen by what its rules look at, and not said where it is written: whether many who have theirs open are asked about by one statement, and whether of a
  change one record is asked again or all there are. SQL of your own says how it finds its rows (`Rule::by_rows`) and asks `asked.me()`, not the caller, or it goes the slow way.
  `Program::chosen` tells of each which way it goes and why.

## Mail

- `tx.mail(Mail::to_account(account, subject, text))?`, or `Mail::to_address`. It goes once this is committed.
- `.html_of_text()` makes HTML of the text, `.html(…)` is your own, what stands in the body of a page. Both go into the text `roka.letter.html`, which says what every
  letter looks like: put yours in its place, with `{body}` where the letter goes; `{subject}` and `{system}` may stand in it.
- `.with(&file)` takes a `File` that was read by its record's rule; `.with_bytes(name, type, bytes)` something small made just now. What is larger is kept first:
  `roka::files::keep`.
- A report that a letter came back: `roka::address_bounced(tx, address)`.
- Tests keep it: `app.mails()`; `simulated` says that it would not have gone to the [real one](develop.md#services-outside).

## Words

- `App::words(include_str!("told.json"))`: by key, the text in each language, `{"orders.paid": {"en": "Order {name} is paid.", "de": "…"}}`; `{name}` is filled in, `{system}` is the text of `roka.system`. A key of Roka's is replaced by yours.
- `Text::words(key, json!({…}))` is said in the language of whoever gets it. What goes in as `Text::moment`, `Text::hour`, `Text::day`, `Text::money` is written as he reads it:
  `json!({"at": Text::moment(order.placed_at)})`. What is no text of a key, on a sheet, in a table, is written the same way by `Words` itself
  (`let words: Arc<roka::words::Words> = db.shared()?`): `words.moment(&to, order.placed_at)`.
- `Text::called(order.customer_id)` in it is what that record is called (`label()`) when it is read, not when it was written; one that is gone or has no name any more is
  “somebody” (`roka.nameless`). Whether the reader sees that record is not asked. `Text::within(&text)` is another text that stands in it, in the same language. Both in notices and reminders.
- How many there are: `{n, plural, =0 {nothing} one {# day} other {# days}}`, by the rules of the language the text is in; `#` is the number. What is not written
  right is said when the system starts.
- By which clock: `Module::zone_by(sql)` gives the zone of the place an account belongs to.
