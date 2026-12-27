# Files: sent by people, made by the system

- People send them to `/api/files` first, and then their ids with the record. [Large ones](#large-ones) go in parts.
- One that has its place in the record is a field: `photo_id: Option<Id<File>>`. `insert`, `save`, `delete` and the calls for its rows do the rest: the file is
  the record's from when the field names it, seen by who sees the record, and nobody's once it names another; after a day it goes. `#[record(types = PICTURES)]`
  says which it takes. A field that names a file of another record says `#[record(elsewhere)]`.
- Any number of them, in no field: `tx.attach(&record, &[file])` and `tx.detach(&record, &[file])`, of a record it has locked or made for an operation that says `.takes_files(PICTURES)`. That is
  said once: the page is told of it in `can`, what puts them there goes by it, and the codes are the route's. The history has what was put there and taken away, by name.
- A route that takes one in a field, or only takes some away, says `.refuses(roka::files::ATTACHING)`.
- `db.attached::<Order>(&ids)` gives the files of several records at once; `db.file(id)` what is known of one, by who is looking;
  `roka::files::read(cx, id)` its bytes, asking nobody's right: for the system, or once `db.file(id)` said yes and `db` is dropped.
- What the system makes: `roka::files::keep(cx, for_whom, "orders.csv", "text/csv", bytes)`, with `roka::files::whole(bytes)` or page by page
  `roka::files::pages(first, |at| …)`. A route that does so says `.refuses(roka::files::MAKING)`. What it fetched from outside: `fetched`, called alike.
- With a ClamAV set, nobody has a file before it has passed ([files with a virus](virus.md)): `File::held`.
- What is taken: `App::files(|files| { files.types = vec![…]; files.largest = …; files.loose = …; })`; the deployment says the two sizes otherwise with `APP_FILES_LARGEST` and `APP_FILES_LOOSE`. A module adds a type by
  `.files(&[FileType { name, told }])` (both of `roka::files`), told by `Told::Begins` (bytes at a place), `Told::Holds` (names within a ZIP) or `Told::By` (the first 512 bytes).
- Those of old records can lie in a second place ([what is old](warm.md#its-files)); no code says so.
- `APP_FILES` is a folder, or a bucket by the address its store gives it, with `KEY:SECRET@` before the host; within those two a `/` is written `%2F`, an `@` `%40`, a `:` `%3A`.
  Where the bucket is the address says by itself:

  | Address | The bucket is |
  | --- | --- |
  | `https://KEY:SECRET@s3.example.com/files` | in the path |
  | `https://KEY:SECRET@files.s3.oss-cn-hangzhou.aliyuncs.com` | in the host, of a store that is known: Alibaba Cloud OSS, Tencent Cloud COS, Huawei Cloud OBS, Volcengine TOS, Amazon S3, Qiniu, Cloudflare R2, Backblaze B2. The first four take it only there |
  | `https://KEY:SECRET@files.example.com?bucket=files` | the host itself |

  The region of a known store is in its host; of others `?region=` says it, `us-east-1` where it is left out. An address its store would not take stops the program at its start,
  with what to write instead.
- `files try` does once all that is asked of such a place, says of each step whether it went well and what to change, and takes away what it put there: for `APP_FILES`, or
  for any setting named behind it. It needs no database and no other setting. `check` only looks whether the places answer. In code: `roka::files::Place::prove`.
- To keep files somewhere else than until now, the address of the other place on stdin each time:
  1. `files copy APP_FILES`, while the system goes on. Each is read again whole where it was put; broken off, the same command goes on. What is in the place goes, whatever it is called. What is still coming in parts does not: it keeps its id, and is sent again from its beginning.
  2. Stop the program, and once more `files copy APP_FILES`: what came since, and what went. It ends well only where all is there.
  3. `APP_FILES` says the other place and `APP_FILES_WAS` the one before; start. Until that is cleared, what goes from the one goes from both, and what one lacks is read from the other.
  4. When somebody is sure: `files clear APP_FILES` says what would go from the place before, with `--yes` it goes. No program does that by itself.

  The same for `APP_FILES_COLD`. Whoever writes a file anew under the name it had takes the one in `APP_FILES_WAS` away himself: `Files::before`.

## Large ones

`POST /api/files` takes 15 MB in one go. What is larger, up to 1 GB, comes in parts of 8 MB, each a request of its own, any of them first; what broke off goes on where it
was: after a reload, at another machine, after the program was started anew. For who is signed in, not for guests.

1. `POST /api/files/unfinished` with `name`, `size` and a `mark` by which whoever sends it knows the file again. The answer has `id`, `part_size`, how many `parts`, which are
   `there`, `until` when they are kept, and whether they go `straight` to the bucket. The same mark and size of the same person are the same file: to go on is to ask this again.
   `GET /api/files/unfinished` has all of his.
2. `PUT /api/files/{id}/parts/{number}` with the bytes. 204: it is on the disk. Sent again, the last one counts. Where `straight`: `POST /api/files/{id}/addresses` with up to twenty
   `parts`, and each is `PUT` to its own `url`, good for fifteen minutes. A 404 of either: ask the first step again.
3. `POST /api/files/{id}/sent`: they are put together, and looked at as any other file. 422 `parts_missing` has in `about` which are to be sent again; 409 `file_being_looked_at` says to
   ask again after `Retry-After`, which some gigabytes need. It can be said twice.

`DELETE /api/files/{id}` lets go of one; four days after it was begun it goes by itself. Twenty may be unfinished, and what they say they will have counts as sent.

Straight to the bucket is for `APP_FILES_BROWSER`, the bucket's address as browsers reach it. The bucket lets the pages do so (CORS: `PUT` from `APP_PUBLIC_URL`), and the program lets its pages
send there. `files try` does it as a browser would. A bucket is also told to let go of parts that nobody finished after seven days, not less than five.
