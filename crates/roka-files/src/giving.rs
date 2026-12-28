//! What is kept is given to whoever may see the record it belongs to.

use std::{collections::BTreeMap, sync::Arc};

use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use jiff::Timestamp;
use roka_core::{Account, Context, Id, Reader, Record, Refusal, Resource, Result, Topic, refuse};
use roka_web::{Path, Problem, Query, Visit};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    Coming, File, Files, called, small,
    virus::{AsKept, Held, HeldAs, not_yet},
};

/// What a browser is given to show (`inline`); all else it is given to save (`attachment`), and never to guess at (`nosniff`, on
/// every answer).
const SHOWN: &[&str] = &[
    "image/jpeg",
    "image/png",
    "image/webp",
    "image/gif",
    "application/pdf",
];

/// A file with who may have it.
#[derive(Record)]
struct Found {
    name: String,
    r#type: String,
    size: i64,
    width: Option<i32>,
    height: Option<i32>,
    small: Option<String>,
    sent_by: Id<Account>,
    kind: Option<String>,
    record_id: Option<Uuid>,
    is_cold: bool,
    held: Option<HeldAs>,
    held_by: Option<String>,
    emptied_at: Option<Timestamp>,
}

/// The one who asks may have it: he sees the record the file belongs to, or, before it belongs to one, sent it himself. To all
/// others it is not there.
async fn found(db: &Reader, id: Id<File>) -> Result<(Found, Option<Held>)> {
    let sql = "SELECT name, type, size, width, height, small, sent_by, kind, record_id, coalesce(cold IN ('comes', 'there'), false) AS is_cold, held, held_by, emptied_at FROM roka_files.file WHERE id = $1 AND size IS NOT NULL AND NOT goes";
    let mut found: Found = db.one(sql, &[&id]).await?;
    let sees = match (&found.kind, found.record_id) {
        (Some(kind), Some(record)) => match db.context().kinds.get(kind) {
            Some(kind) if kind.for_guests || !db.caller().guest => {
                if !(kind.sees)(db.clone(), record).await? {
                    return Err(Refusal::unseen(kind.name, [record]).into());
                }
                true
            }
            Some(_) | None => false,
        },
        _ => db.caller().account == Some(found.sent_by),
    };
    if !sees {
        return Err(Refusal::not_found().into());
    }
    let kept = AsKept {
        is: found.held,
        what: found.held_by.take(),
        gone_at: found.emptied_at,
    };
    let held = db.shared::<Files>()?.held(db, kept).await?;
    Ok((found, held))
}

/// The files of the records one sees.
pub trait Kept {
    /// What is known of a file, by the rule it is downloaded by: `not_found` for who may not have it. Its bytes come by [`read`],
    /// once this has been let go of: no connection to the database is held while the store is waited for. One that did not pass
    /// the check for viruses, or not yet, is given with why ([`File::held`]), and its bytes are not to be had.
    fn file(&self, id: Id<File>) -> impl Future<Output = Result<File>> + Send;

    /// The files each of these records has, the one sent first in front; none of a record the caller does not see.
    fn attached<T: Resource>(
        &self,
        records: &[Id<T>],
    ) -> impl Future<Output = Result<BTreeMap<Id<T>, Vec<File>>>> + Send;
}

impl Kept for Reader {
    async fn file(&self, id: Id<File>) -> Result<File> {
        let (found, held) = found(self, id).await?;
        Ok(File {
            id,
            name: found.name,
            r#type: found.r#type,
            size: Some(found.size),
            width: found.width,
            height: found.height,
            held,
        })
    }

    async fn attached<T: Resource>(&self, records: &[Id<T>]) -> Result<BTreeMap<Id<T>, Vec<File>>> {
        for id in records {
            self.watch(Topic::of(T::NAME, id.uuid()));
        }
        let ids = records.iter().map(|id| id.uuid()).collect();
        let seen = self.which_visible::<T>(ids).await?;
        let sql = "SELECT record_id, id, name, type, size, width, height, held, held_by, emptied_at FROM roka_files.file WHERE kind = $1 AND record_id = ANY ($2) ORDER BY sent_at, id";
        let files: Arc<Files> = self.shared()?;
        let mut all = BTreeMap::<_, Vec<_>>::new();
        for one in self.all::<Of>(sql, &[&T::NAME, &seen]).await? {
            let kept = AsKept {
                is: one.held,
                what: one.held_by,
                gone_at: one.emptied_at,
            };
            let file = File {
                id: one.id,
                name: one.name,
                r#type: one.r#type,
                size: Some(one.size),
                width: one.width,
                height: one.height,
                held: files.held(self, kept).await?,
            };
            all.entry(Id::new(one.record_id)).or_default().push(file);
        }
        Ok(all)
    }
}

/// A file with the record that has it.
#[derive(Record)]
struct Of {
    record_id: Uuid,
    id: Id<File>,
    name: String,
    r#type: String,
    size: i64,
    width: Option<i32>,
    height: Option<i32>,
    held: Option<HeldAs>,
    held_by: Option<String>,
    emptied_at: Option<Timestamp>,
}

#[derive(Deserialize)]
pub(crate) struct Which {
    small: Option<String>,
}

/// What a file is answered with: what of it, as what.
struct Given {
    name: String,
    kind: String,
    /// Of the small one it is not known.
    size: Option<u64>,
    print: String,
    what: What,
}

enum What {
    Whole(Coming),
    Part(Coming, u64, u64),
    /// Begins after its end.
    Beyond,
    /// He has it already.
    Same,
}

/// Gives the bytes to whoever may have the file ([`Kept::file`]).
pub(crate) async fn download(
    visit: Visit,
    Path(id): Path<Id<File>>,
    Query(which): Query<Which>,
    asked: HeaderMap,
) -> Response {
    match give(&visit, id, which, &asked).await {
        Ok(given) => given.answer(),
        Err(error) => Problem(error).into_response(),
    }
}

async fn give(visit: &Visit, id: Id<File>, which: Which, asked: &HeaderMap) -> Result<Given> {
    let said = |name| asked.get(name).and_then(|v: &HeaderValue| v.to_str().ok());
    let db = visit.reader().await?;
    let (found, held) = found(&db, id).await?;
    drop(db); // the store may take its time
    if let Some(held) = held {
        return Err(held.refusal().into());
    }
    let files: Arc<Files> = visit.context().shared()?;
    let size = found.size.unsigned_abs();
    let (name, kind, at, long, range) = match which.small {
        None => (
            found.name,
            found.r#type,
            id.to_string(),
            Some(size),
            said(header::RANGE),
        ),
        Some(_) => {
            let kind = found.small.ok_or_else(Refusal::not_found)?;
            (
                called(&found.name, &kind),
                kind,
                small(id.uuid()),
                None,
                None,
            )
        }
    };
    // What is kept under a name never changes: the name says what it is.
    let print = format!("\"{at}\"");
    let has = said(header::IF_NONE_MATCH).is_some_and(|said| {
        said.split(',')
            .any(|one| one.trim().trim_start_matches("W/") == print)
    });
    let what = match range.map_or(Part::Whole, |r| part(r, size)) {
        _ if has => What::Same,
        Part::Whole => What::Whole(files.coming(&at, found.is_cold, None).await?),
        Part::Some(from, to) => What::Part(
            files.coming(&at, found.is_cold, Some((from, to))).await?,
            from,
            to,
        ),
        Part::Beyond => What::Beyond,
    };
    Ok(Given {
        name,
        kind,
        size: long,
        print,
        what,
    })
}

impl Given {
    fn answer(self) -> Response {
        let Self {
            name,
            kind,
            size,
            print,
            what,
        } = self;
        let mut headers = HeaderMap::new();
        let mut says = |name, value: &str| {
            if let Ok(value) = HeaderValue::from_str(value) {
                headers.insert(name, value);
            }
        };
        says(header::ETAG, &print);
        says(header::CACHE_CONTROL, "private, max-age=300");
        let (status, long, body) = match what {
            What::Same => return (StatusCode::NOT_MODIFIED, headers).into_response(),
            What::Beyond => {
                let size = size.unwrap_or_default();
                let said = [(header::CONTENT_RANGE, format!("bytes */{size}"))];
                return (StatusCode::RANGE_NOT_SATISFIABLE, said).into_response();
            }
            What::Whole(coming) => (StatusCode::OK, size, coming),
            What::Part(coming, from, to) => {
                let size = size.unwrap_or_default();
                says(header::CONTENT_RANGE, &format!("bytes {from}-{to}/{size}"));
                (StatusCode::PARTIAL_CONTENT, Some(to - from + 1), coming)
            }
        };
        if let Some(long) = long {
            says(header::CONTENT_LENGTH, &long.to_string());
        }
        says(header::ACCEPT_RANGES, "bytes");
        says(header::CONTENT_TYPE, &kind);
        let name = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC);
        let how = if SHOWN.contains(&kind.as_str()) {
            "inline"
        } else {
            "attachment"
        };
        says(
            header::CONTENT_DISPOSITION,
            &format!("{how}; filename*=UTF-8''{name}"),
        );
        (status, headers, Body::from_stream(body)).into_response()
    }
}

/// A file as it is kept, for what the system itself does with it (it goes on to another system, it is read by a task): what is
/// known of it, and its bytes as they come. Nobody is asked who may see it; whoever gives them to a person asks for the record
/// first. One that is not there, or not whole, is `not_found`. One that still waits to be checked for viruses puts the task off, which is
/// no try; one that did not pass is `file_held`.
pub async fn read(cx: &Context, id: Id<File>) -> Result<(File, Coming)> {
    let files: Arc<Files> = cx.shared()?;
    let caller = roka_core::Caller::system("files.read");
    let kept = files.clone();
    let (known, held) = cx
        .transaction(&caller, &roka_core::Action::new("files.read"), |tx| {
            let files = kept.clone();
            async move {
                let sql = "SELECT id, name, type, size, width, height, coalesce(cold IN ('comes', 'there'), false) AS is_cold, held, held_by, emptied_at FROM roka_files.file WHERE id = $1 AND size IS NOT NULL AND NOT goes";
                let Some(mut known) = tx.maybe::<Known>(sql, &[&id]).await? else {
                    return Err(Refusal::not_found().into());
                };
                let kept = AsKept {
                    is: known.held,
                    what: known.held_by.take(),
                    gone_at: known.emptied_at,
                };
                let held = files.held(&tx, kept).await?;
                Ok((known, held))
            }
        })
        .await?;
    match held.map(|held| held.is) {
        None => {}
        Some(HeldAs::Checking) => return Err(not_yet()),
        Some(HeldAs::Virus | HeldAs::NotChecked) => return Err(refuse("file_held")),
    }
    let coming = files.coming(&id.to_string(), known.is_cold, None).await?;
    let known = File {
        id: known.id,
        name: known.name,
        r#type: known.r#type,
        size: Some(known.size),
        width: known.width,
        height: known.height,
        held: None,
    };
    Ok((known, coming))
}

#[derive(Record)]
struct Known {
    id: Id<File>,
    name: String,
    r#type: String,
    size: i64,
    width: Option<i32>,
    height: Option<i32>,
    is_cold: bool,
    held: Option<HeldAs>,
    held_by: Option<String>,
    emptied_at: Option<Timestamp>,
}

/// What part of a file is asked for (`Range: bytes=…`).
#[derive(Debug, PartialEq, Eq)]
enum Part {
    /// Several parts, or what cannot be read: the whole is given, as a server may.
    Whole,
    /// From and to, both in it.
    Some(u64, u64),
    /// Begins after its end.
    Beyond,
}

fn part(said: &str, size: u64) -> Part {
    let Some(range) = said.strip_prefix("bytes=").filter(|r| !r.contains(',')) else {
        return Part::Whole;
    };
    let Some((from, to)) = range.trim().split_once('-') else {
        return Part::Whole;
    };
    let last = size.saturating_sub(1);
    match (from.parse::<u64>(), to.parse::<u64>()) {
        (Ok(from), _) if from >= size => Part::Beyond,
        (Ok(from), Ok(to)) if from <= to => Part::Some(from, to.min(last)),
        (Ok(from), Err(_)) if to.is_empty() => Part::Some(from, last),
        (Err(_), Ok(0)) if from.is_empty() => Part::Beyond,
        (Err(_), Ok(n)) if from.is_empty() => Part::Some(size.saturating_sub(n), last),
        _ => Part::Whole,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_read_as_a_server_reads_it() {
        assert_eq!(part("bytes=0-9", 100), Part::Some(0, 9));
        assert_eq!(part("bytes=90-200", 100), Part::Some(90, 99));
        assert_eq!(part("bytes=95-", 100), Part::Some(95, 99));
        assert_eq!(part("bytes=-10", 100), Part::Some(90, 99));
        assert_eq!(part("bytes=-500", 100), Part::Some(0, 99));
        assert_eq!(part("bytes=100-", 100), Part::Beyond);
        assert_eq!(part("bytes=0-1,5-6", 100), Part::Whole);
        assert_eq!(part("bytes=9-1", 100), Part::Whole);
        assert_eq!(part("lines=1-2", 100), Part::Whole);
    }
}
