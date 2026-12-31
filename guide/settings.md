# Settings that are changed while it runs, what holds for all of it, and the calendar of who works

## While it runs

```rust
pub const MOST_ITEMS: Setting<i32> = Setting::new("orders.most_items", "Most items in one order", || 50).least(1).most(1000);
```

- The module says `.setting(&MOST_ITEMS)`, or reading it is an error; code reads `tx.setting(&MOST_ITEMS, Some(STORE.at(store))).await?`, with `None` for everything.
- `.least`, `.most` are told to whoever sets it; `.fits(|value| …)` is not, so say in its text what fits.
- What was made by the old value and has to follow the new one: `Module::hears` with `SettingChanged`, in the transaction that changes it: `let Some((was, is)) = it.of(&MOST_ITEMS)? else { return Ok(()) };`, and
  `it.at` is the place, none for everything. What is read then is the new one, and who refuses keeps it as it was. It is not told where the same counts as before, nor of a usual value that a new version has otherwise.
- A place that moves to lie within another may have another value from above: `let there = SettingsThere::before(&tx, at).await?;`, move it, then
  `there.told(&tx).await?` in the same transaction. What is another there is told as `SettingChanged`, for that place.
- `.for_all()`: one for the whole system; no place has its own, and who tries is told `setting_is_for_all`. Say it of each that you only read with `None`: what is set for a place would count for nothing.
- One amount for each currency: `Setting<Each>`, read by `tx.setting_in(&setting, place, &money)`.
- `Module::settings_by`, with a permission: whoever holds it changes all the settings of the module, where he holds it, and `settings.manage` no longer does. Without it they are for `settings.manage`.
  Do not give it to a role that a setting is there to hold back. `Setting::changed_by`, with a permission, says it of one alone, where that one is for others than the rest of the module.
- `.in_group(SettingGroup::new("name", "Title"))`: under which head it is shown; settings of several modules may stand under one. `OLD_DATA` is that of when what is old is put aside.
- `GET /api/settings` gives who asks those he may change somewhere, with what is set there and what counts there where nothing is; `GET /api/settings/{name}/changes` who changed it from what to what,
  out of the audit. The written client has them all as `settings`, for a page to know without asking which module has any.
- `App::usual(&setting, value)` gives a setting of somebody else another usual value in this system.

## While it may only be looked at

A system may be closed for a time as a whole, all but to look at, or some of its modules, to look at too. When, it says itself, by a `Bounds`:

```rust
App::new("shop", version).share(BoundedBy(Box::new(bounds)))  // `Bounds::now` gives the `Within` that holds: asked with each request, so out of memory
```

- `Within { only_looked_at: true, .. }`: every request that is no `GET` is refused (403 `not_allowed`, `nothing_new`), wherever it comes in: a route, a plain router, a tool of an assistant, a route asked from another. What has to go on says `.always("why")`, a `SettingGroup` of settings too; Roka's own do: signing in and all that belongs to it, what gives out what is known, what ends something begun. So one that is added later is refused until somebody says otherwise.
- `Within { closed, .. }`: nobody comes into these modules (`not_opened`); their glances and reminders are left out. Other modules still ask them and tell them, and what they know of somebody he is still given.
- Tasks that are in already are done, and times that are over are seen to. The rounds of the system rest, but for those that say `.always("why")`, and all of a closed module; they make up afterwards as after the system was down. Roka's own go on. Messages of others stay where they are.
- Pages have it with `GET /api/me/permissions` (`only_looked_at`, `closed`), live. Whoever knows that it has become another says so: `tx.changed(Topic::new(BOUNDS_CHANGED))`, with `Module::topics(&[BOUNDS_CHANGED])`; it counts from the next request on,
  in every instance ([in memory](instances.md#what-counts-from-the-next-request-on)).
- `Bounds::now(&self, cx, by)` keeps what it found with the mark it goes by, `by.mark().await?`, asked before it looks; under another mark it looks anew. One that keeps nothing in memory does not ask for it. For who is signed in the mark is there already; for who is not it is one small statement a request.
- Commands are not asked.

## By the calendar of who works

| Asked | By |
| --- | --- |
| whether a day is worked; the nth working day after one | `db.is_working(day, place)`, `db.working_days_after(day, n, place)` |
| how many days are worked from one to another, both counted | `db.calendar(place)` once, then `days(first, last)` |
| the moment so much work was done since another | `db.working_hours_after(moment, SignedDuration::from_hours(4), place)`: nights, days off and pauses at noon do not count |
| what day it is for whoever asks | `db.zone_here()`: that of the place he belongs to, else what his browser said, else `APP_TIME_ZONE` |
| more than one thing, or many | `db.calendar(place)` once, then `works`, `after`, `days_after` (the same time so many working days on), `hours_after`, and back from a moment `before`, `days_before` (when to remind of what ends then), `hours_before`; `worked_between`, `is_open`, `there` (day and time by the clock there), `zone` |

`place` is `Some(SITE.at(id))`, or `None` for what counts for all. The people who run the system set the week (`work_days.week`), the hours (`work_days.hours`) and
single days (`PUT /api/work-days/{day}`, half a day by its own `hours`), for all or for a place; a place without its own has those of the nearest it is within. By which clock the places of a
kind go is SQL on the module: `.place_zone(SITE, "SELECT time_zone FROM site WHERE id = $1")`; where that gives nothing, `APP_TIME_ZONE`.
