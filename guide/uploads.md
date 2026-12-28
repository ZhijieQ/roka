# Files: sent by people, made by the system

Where they lie, and how they are moved: [the place](files.md).

- People send them to `/api/files` first, and then their ids with the record. [Large ones](#large-ones) go in parts.
- One that has its place in the record is a field: `photo_id: Option<Id<File>>`. `insert`, `save`, `delete` and the calls for its rows do the rest: the file is
  the record's from when the field names it, seen by who sees the record, and nobody's once it names another; after a day it goes. Those of a record that was deleted stay as long as it lies in [the bin](bin.md). `#[record(types = PICTURES)]`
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

## Pictures

A photograph (JPEG, PNG, WebP) is looked at as it comes in: turned as it was held, rid of the place, the time and the camera it was taken with, made smaller where a side is over 4096 pixels. A small one of 480
pixels is kept beside it for lists: `GET /api/files/{id}?small=1`. One that needs neither turning nor shrinking loses nothing of the picture. More than 64 million pixels is a 413 `file_too_large`, one that does not open a 422 `picture_unreadable`. Not there:
other sizes, cutting, HEIC.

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
