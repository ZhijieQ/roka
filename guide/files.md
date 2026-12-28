# Where files lie, and how they are moved

How people send them, and what a record has of them: [files](uploads.md).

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
