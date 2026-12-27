# Files: sent by people, made by the system

- People send them to `/api/files` first, and then their ids with the record.
- One that has its place in the record is a field: `photo_id: Option<Id<File>>`. `insert`, `save`, `delete` and the calls for its rows do the rest: the file is
  the record's from when the field names it, seen by who sees the record, and nobody's once it names another; after a day it goes. `#[record(types = PICTURES)]`
  says which it takes. A field that names a file of another record says `#[record(elsewhere)]`.
- Any number of them, in no field: `tx.attach(&record, &[file])` and `tx.detach(&record, &[file])`, of a record it has locked or made for an operation that says `.takes_files(PICTURES)`. That is
  said once: the page is told of it in `can`, what puts them there goes by it, and the codes are the route's. The history has what was put there and taken away, by name.
- A route that takes one in a field, or only takes some away, says `.refuses(roka::files::ATTACHING)`.
- `db.attached::<Order>(&ids)` gives the files of several records at once; `db.file(id)` what is known of one, by who is looking;
  `roka::files::read(cx, id)` its bytes, asking nobody's right: for the system, or once `db.file(id)` said yes and `db` is dropped.
- What the system makes: `roka::files::keep(cx, for_whom, "orders.csv", "text/csv", bytes)`, with `roka::files::whole(bytes)` or page by page
  `roka::files::pages(first, |at| …)`. A route that does so says `.refuses(roka::files::MAKING)`.
- What is taken: `App::files(|files| { files.largest = …; files.loose = …; files.types = vec![…]; })`. A module adds a type by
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
  1. `files copy APP_FILES`, while the system goes on. Each is read again whole where it was put; broken off, the same command goes on. What is in the place goes, whatever it is called; `direct-…`, sent straight into a bucket and not looked at yet, does not.
  2. Stop the program, and once more `files copy APP_FILES`: what came since, and what went. It ends well only where all is there.
  3. `APP_FILES` says the other place and `APP_FILES_WAS` the one before; start. Until that is cleared, what goes from the one goes from both, and what one lacks is read from the other.
  4. When somebody is sure: `files clear APP_FILES` says what would go from the place before, with `--yes` it goes. No program does that by itself.

  The same for `APP_FILES_COLD`. Whoever writes a file anew under the name it had takes the one in `APP_FILES_WAS` away himself: `Files::before`.
