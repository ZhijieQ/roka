# Files with a virus

`APP_FILES_CLAMAV` names a ClamAV that whoever runs the system installs and keeps up to date: `tcp://clamav:3310`, or `unix:/run/clamav/clamd.sock`. Then nobody has a file
people sent before it has passed. Left out, nothing is looked at, and nothing is asked of the database for it. No code of a system is another for it.

- Looked at is what people send, in one go or in parts, and what a task fetched from outside and kept by `roka::files::fetched(…)`, called as `keep` is. What the system made itself (`keep`) is not.
- What goes there is not encrypted, and it lets in whoever comes: this machine or the inner network. With an address of the open internet the program does not start.
- It is not needed to start, nor to be ready. While it is away files are taken as ever, and wait.
- The bytes go through as they come. Over all instances three files are looked at at once, and of those of 15 MB and more one.

## What becomes of a file

Whoever sends one waits up to three seconds for what comes of it.

| `held` of a file | It | Its bytes |
| --- | --- | --- |
| left out | passed, or was never to be looked at | as ever |
| `{"is": "checking"}` | waits, or is being looked at | 409 `file_not_checked_yet`, `Retry-After` |
| `{"is": "virus", "what": "Win.Test.EICAR_HDB-1"}` | has one | 409 `file_has_virus` |
| `{"is": "not_checked", "what": "encrypted"}` | cannot be looked at: `too_large`, `over_limits` (archives in archives), `encrypted`, `unreadable`, `scanner_broke` (three times at this file) | 409 `file_not_checked`, unless the setting `files.give_unchecked` is on |

- A virus found while he waits is a 422 `file_has_virus` whose `reason` is what it is called; nothing of the file stays but a line in the audit.
- One that waits can be put on a record. One that is known to have a virus cannot: 422 `file_has_virus` (one of `roka::files::ATTACHING`).
- `held` stands wherever a `File` does. `GET /api/files/{id}/known` is a file as it is now, live, for whoever may have it; a live answer about a record comes again when one of its files becomes another.
- `roka::files::read` of one that waits puts the task off, and that is no try. Of one that did not pass it is refused with `file_held`; a letter that takes it along stops with `mail_file_held`.
- One that passed is looked at again on the first, the seventh and the thirtieth day after it came, if the signatures are newer: new viruses are known some days later. It can be had meanwhile.
- What was there before `APP_FILES_CLAMAV` was set is looked at after all else, the newest first, and can be had until then.
- Where it is taken out again, what waits and what could not be looked at can be had, and what has a virus cannot.

## Who looks after them

`files.look_after` is held over everything; the administrator has it.

- `GET /api/files/held`, live, the newest first (`?state=virus`, `not_checked`, `checking`), and `GET /api/files/checking`: how it stands with the scanner, and how many wait.
- `POST /api/files/held/give` lets some through, `…/take-away` removes what is in them, `…/check-again` has them looked at once more, without `files` all that could not be. Each asks `why`, which the audit keeps.
- Told (`roka.files.virus_found`): whoever holds the permission and who sent it, of what one person sends the first within an hour. The history of the record has a line `files.virus_found`.
  One that could be had before is told with from when to when: who downloaded it is not written down.
- Told once (`roka.files.scanner_wrong`): ClamAV has not answered for ten minutes, or does not count; its signatures are older than `files.virus_db_days`.
- What is in a file with a virus goes after `files.virus_kept_days`; that it was there stays.

## Setting it up

ClamAV 1.4 or newer, with this in its `clamd.conf`:

```conf
TCPSocket 3310
AlertExceedsMax yes
StreamMaxLength 1024M
MaxFileSize 1024M
MaxScanSize 4096M
MaxThreads 5
ConcurrentDatabaseReload no
```

- `AlertExceedsMax yes`: without it, it says of what it did not look at that all is well. Such a one does not count, and files wait; this is tried when it is reached, and every ten minutes.
- `StreamMaxLength` and `MaxFileSize`: no less than `APP_FILES_LARGEST`, and no more than 2 GB, which is the most it looks at; what is larger is `too_large`. `MaxScanSize`: four times that.
- Its signatures take some 1.2 GB of memory, twice that where it reads new ones beside the old (`ConcurrentDatabaseReload yes`), and a large archive takes as much again as it is large.
- `freshclam` fetches new signatures. Without the internet they are brought by hand, and `files.virus_db_days` says how often that is.

`files try APP_FILES_CLAMAV` does once all that is asked of it, sends a file as large as may be sent, and says which line to change. `check` says whether it answers, how old its signatures are and what waits.
