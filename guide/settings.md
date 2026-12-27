# Settings that are changed while it runs, and the calendar of who works

## While it runs

```rust
pub const MOST_ITEMS: Setting<i32> = Setting::new("orders.most_items", "Most items in one order", || 50).least(1).most(1000);
```

- The module says `.setting(&MOST_ITEMS)`, or reading it is an error; code reads `tx.setting(&MOST_ITEMS, Some(STORE.at(store))).await?`, with `None` for everything.
- `.least`, `.most` are told to whoever sets it; `.fits(|value| …)` is not, so say in its text what fits.
- `.for_all()`: one for the whole system; no place has its own, and who tries is told `setting_is_for_all`. Say it of each that you only read with `None`: what is set for a place would count for nothing.
- One amount for each currency: `Setting<Each>`, read by `tx.setting_in(&setting, place, &money)`.
- `Module::settings_by`, with a permission: whoever holds it changes all the settings of the module, where he holds it, and `settings.manage` no longer does. Without it they are for `settings.manage`.
  Do not give it to a role that a setting is there to hold back.
- `.in_group(SettingGroup::new("name", "Title"))`: under which head it is shown; settings of several modules may stand under one. `OLD_DATA` is that of when what is old is put aside.
- `GET /api/settings` gives who asks those he may change somewhere, with what is set there and what counts there where nothing is; `GET /api/settings/{name}/changes` who changed it from what to what,
  out of the audit. The written client has them all as `settings`, for a page to know without asking which module has any.
- `App::usual(&setting, value)` gives a setting of somebody else another usual value in this system.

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
