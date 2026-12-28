# Programs that stay beside this one

One that takes long to begin and answers many times (a model that recognises, a converter that is a server): Cargo feature `programs`. One that does its work and ends is [run by a
task](tasks.md#running-a-program).

```rust
const AT: EnvSetting = EnvSetting::new("APP_READER", "Where the reader is").optional();
const MODELS: EnvSetting = EnvSetting::new("APP_READER_MODELS", "Where its models are").optional();
const READER: Beside = Beside::new("reader", AT, 3 << 30)          // App::beside(READER)
    .args(&["--listen", "{socket}"])
    .env(&[MODELS])
    .begins_within(Duration::from_mins(3))
    .between(0, 2);

impl Task for Read {
    const NAME: &'static str = "papers.read";
    const LANE: Lane = READER.lane();
    async fn run(self, job: Job) -> Result<()> {
        let found: Found = READER.post(&job, "/read", &self.page).await?;
        …
    }
}
```

It listens at the Unix socket it is told (`{socket}`, and SOCKET in its environment), speaks HTTP, and answers `/healthz` with 2xx once it can work. It gets nothing before.

| Say | What | Else |
| --- | --- | --- |
| the third of `new` | what one may hold, with all it begins: beyond it, it is ended | |
| `.env` | the settings of the deployment it is told; it gets no others | none |
| `.at_once` | how many tasks one does at once | 1 |
| `.ready_at`, `.begins_within` | where it is asked, and how long it may take until it answers | `/healthz`, a minute |
| `.runs(Runs { how, idle, from, to })` | `Always`; `Work`: closed after `idle` seconds without any; `Hours`: `from` to `to`; `Hand`: only a person opens it | `Work`, ten minutes |
| `.between(least, most)` | how many on one machine | 0, 1 |
| `.piles_within` | how long work waits beside as many as there are, until, with all of them full, another is begun | ten seconds |

- Where the setting is not set, that machine does not run it. Its tasks wait for one that does, and for as long as it is closed.
- `.post(&job, path, &input)` sends and gets JSON, `.send(&job, request)` anything. 4xx stops the task for a person; what else goes wrong is tried again, so the same is asked twice at times.
- A large file goes by its path: `job.scratch(…)`.
- One that ends by itself, or does not answer three times on end, is begun anew, after a second and then twice as long each time, five minutes at the most; from the third time on whoever runs the system is told.
- What it writes goes into our log, by line.
- All of them on a machine hold no more than `APP_BESIDE_MEMORY`; half of what there is without it.
- When it is closed it finishes what it has in hand, is told to end, and is killed ten seconds later with all it began. It ends before this program does.
- While one instance takes over from another of the same `APP_MACHINE`, both share the room of that machine: the most of it, and the memory. Where there is none for one more, the new instance waits
  until that of the old one has ended, and the tasks wait meanwhile. The old one closes its own as soon as no task for it is under way; what is under way when its time is over goes back, untried, for another.
- It runs as the same user, with the network and the files this program has: what you do not trust runs in a container of its own, behind a partner.

How each runs, how many of it on which machine, and opening and closing it by hand: [while it runs](instances.md#what-each-machine-does), without a restart.
