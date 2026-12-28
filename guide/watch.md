# The system watches itself

Once a minute one instance looks whether all is as it should be: the disks, the database and its copy, tasks and rounds, Webhooks and streams, mail, the
place for what is old, the certificate of the site, credentials that end, requests that go wrong, work no machine takes, programs beside this one, and [what is proved of the audit](traces.md#whether-it-was-altered). Whoever holds `watch.look_after` is told by a notice, and by
mail where mail is set up: at once, once a day while it goes on, and once more when it has been well for ten minutes. `GET /api/watch` and the
command `watch` say how all of it stands. The limits are settings, `watch.…`.

## More to be watched

```rust
Module::new("scales").looks_out(
    Lookout::new("scales.heard", &["scales.silent"], async |at| {
        let silent: i64 = at.read().await?.scalar("SELECT count(*) FROM scales.scale WHERE heard_at < now() - interval '1 hour'", &[]).await?;
        if silent == 0 {
            return Ok(Found::Well(None));
        }
        Ok(Found::Wrong(vec![Trouble::new("scales.silent").with(json!({"n": silent}))]))
    })
    .told_to(LOOK_AFTER),
)
```

| Say | What |
| --- | --- |
| the words | under the name what it is called; under the key of a trouble what is wrong, under `scales.silent.means` what that means for people, under `scales.silent.first` what to do first. One that lacks: it does not start |
| `Found::Well(Some(Said::new(key, with)))` | well, and how it stands: “43 % left” |
| `Found::Nothing(Said::new(key, with))` | there is nothing to be looked at here, and why |
| `.which(id)` | of several of one kind, which: each is told by itself |
| `.since(at)` | since when, where that is known; else since it was first seen |
| `.once_it_lasts(for)` | told only once it has been so for this long |
| `.why(text)` | the words of a program: shown with it, and not sent |
| `.ends_unsaid()` | that it is seen no more does not mean that all is well |
| `.shown_at("/scales")` on the lookout | the page that shows more of it: whoever is told gets there by it |
| `.speaks_for(&["scales.read"])` on the lookout | it tells itself that these tasks fail: that they stopped is not told beside it |
| `.every(duration)` on the lookout | for what costs something to look at |

- What a look finds goes out by mail: nothing secret in it, nor of the records of the system.
- An error, or more than ten seconds, is “cannot be seen”: told after five minutes, and what was wrong before is not taken for well.
- Where a way it is told by is [simulated](develop.md#services-outside), it is told in the system all the same, and `GET /api/watch` and the command say that nobody gets it by
  that way; once that one is made real, what is still wrong is told anew. `.simulated(true)` on a trouble: what does not go well is the simulated side, and whoever is told is told that too.
- `App::troubles_at("/how-it-is", [("scales.heard", "/scales")])`: the page that shows all of it, and those that show more of some.
- `watch.sign_to`: an address outside that is asked at the end of each round. Whoever keeps it tells when nothing comes any more, for a program that is gone
  tells nobody. `http` only where `APP_OUTGOING_ALLOW` lets it through. It is a service outside, `sign_of_life`: never asked by a system for trying.
- The round is one that `never_waits`: nobody has it wait, nor done less often. It goes on, and its settings are changed, while the system [may only be looked at](settings.md#while-it-may-only-be-looked-at). What a closed
  module watches is not looked at.
- The certificate is looked at in production only.
