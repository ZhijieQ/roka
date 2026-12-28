# The people of a firm, as its own directory has them

A firm has its own list of who works there: in a directory, in what its human resources go by, in a table. Roka gets that list and gives it in one form. What a
system does with it, whom it adds and whom it shuts out, is its own. Cargo feature `directory`; with it on, nobody can send anything before an account holds the
role for it.

## SCIM 2.0: the directory sends

The directory is the client, the system the server: `/scim/v2/Users` and `/scim/v2/Groups`, with `/ServiceProviderConfig`, `/ResourceTypes` and `/Schemas`, as RFC 7643
and RFC 7644 have them. An account for a program with the role `directory` (it holds `directory.send` and nothing else) and a [key](passes.md) are all the directory
is given.

- What it sends is kept as it was said, fields that nobody knows too, and given back so. A password is never kept.
- Every filter of the standard, pages, `attributes` and `excludedAttributes`; `PATCH` with every kind of path, done whole or not at all. No `/Bulk`, no sorting, no
  `ETag`, no `/Me`, no `/.search`: `/ServiceProviderConfig` says so.
- Who is deleted is remembered as gone, with no more than he is known by, until the system says `directory::forget(&tx, key)`.
- What is refused before it comes in (401, 403, 429) is answered in the form of Roka, the rest in that of SCIM.

Its tests send what the standard has. No directory that firms use, as Entra ID or Okta, has sent to it yet.

Whoever goes by the list hears `directory::Changed`, in the same transaction, and starts a [task](tasks.md) that compares; what is written as it was tells nothing:

```rust
Module::new("staff").hears(async |tx: Tx, _: directory::Changed| { … })
```

## A directory that is asked

```rust
struct Theirs;

impl Directory for Theirs {
    fn name(&self) -> &'static str { "theirs" }
    fn title(&self) -> &str { "Their address book" }
    fn list<'a>(&'a self, cx: &'a Context) -> BoxFuture<'a, Result<List>> {
        Box::pin(async move { Ok(List { people: …, is_whole: true }) })
    }
}

App::new("shop", "0.1.0").directory(Arc::new(Theirs))
```

- `db.shared::<Directories>()?` has them all, `scim` first: `.get("theirs")`, `.all()`. Ask one in a [task](tasks.md): it may take long, and may fail.
- `list` gives every page or an error, never a part as if it were all. `is_whole: false` where it knows that something is missing.
- `absent_has_left()`: whether who is not on the list has left. It is so by itself; of `scim` it is not, since nobody knows whether the directory has sent everybody yet. There
  only who is said to be gone has left: `is_here` is false.
- `is_simulated()`: one that is made up, for a [system for trying](develop.md).

`Listed`, one of them:

| Field | Is |
| --- | --- |
| `key` | what the directory knows him by; it never changes and is never given to another |
| `name`, `is_here` | what he is called; whether he works there |
| `number`, `mail`, `username`, `mobile` | as it was said, the mail in small letters |
| `units` | what the places he is in are called: the one that is said of him, else his groups |
| `boss` | the `key` of another, or what else the directory names him by |

What is not said is empty, and means that nobody knows: not that he is in no place.
