# The commands of a system

Every system on Roka is one program that does all of this; `help` lists the same with all they take. What a system adds itself: `App::command` ([deployment](deployment.md#what-the-system-itself-has)).

| When | Command | Does |
| --- | --- | --- |
| to run it | `serve` | answers requests, does tasks and what is done by the clock. SIGTERM stops it, SIGUSR1 has it hand over to another that is there |
| to begin | `env` | writes all settings, what each is and new keys: the beginning of a `.env` |
| | `prepare` | makes the logins and the database |
| | `migrate` | brings the tables to what this program needs |
| | `admin <login>` | makes the first administrator, with the password on stdin |
| before it is run anywhere | `check` | whether the settings and the database are as the program needs them; `check --settings` asks no database |
| | `files try` | does once all that is asked of the place files are kept in, or of ClamAV, and says what to change |
| [another version](database.md#before-a-version-comes-and-before-one-goes-back) | `migrate --try` | on a copy without rows: whom each migration would keep waiting, and what the program before cannot go on with |
| | `fits` | whether this program can work with the tables as they are, which may be a later one's |
| | `serve --tried` | only answers: to see whether the new one stands |
| | `machines` | whether requests or rounds would be left to nobody, once some [instances](instances.md) have taken the place of others |
| | `ready` | whether the running one says it is ready: a health check |
| while you write | `tables <kind>` | a draft of the migration for a kind of record |
| | `parts` | what the system is made of, as JSON |
| for who calls it | `openapi`, `client`, `proto` | the description of the interface; a client in TypeScript; the `.proto` for [gRPC](grpc.md) |
| | `openapi --since <file>`, `proto --since <file>` | what was taken away, renamed or made required since the one that was given out; any fails |
| [a system for trying](develop.md) | `seed <name>`, `reset` | fills it by a seed you wrote; says what goes when it is emptied, or does it (`--yes`) |
| to look after it | `watch` | [how the system is](watch.md): what is wrong with it, and whether somebody is told |
| | `rounds`, `tasks` | [what is done by the clock, and what waits for a person](tasks.md): do it now, have it wait, try again, give up |
| | `audit check`, `audit restored` | [whether what is proved of the audit was altered](traces.md#whether-it-was-altered); that the database was put back to an earlier day |
| | `files copy`, `files clear` | [moves the files to another place](files.md) while the system goes on |
| | `keys rewrap`, `keys renew-signing` | seals anew by the new key; signs from now on by another |
| | `database` | which system the database says it is of, and which migrations ran on it |
