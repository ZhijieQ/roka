//! Keeps what people send: the bytes in a folder or a bucket, who sent them and which record they belong to in the database. They
//! come and go through the program: what a file is, is read from its bytes and not from its name, and who may have it is asked
//! each time, by the rule of the record it belongs to.

extern crate roka_core as roka;

mod address;
mod answers;
pub mod beside;
mod cleaning;
pub mod cold;
mod giving;
mod kind;
mod made;
pub mod moving;
mod photo;
mod place;
mod room;
mod scaling;
mod sending;
mod trying;

pub use giving::{Kept, read};
pub use kind::{DOCM, DOCX, PPTM, PPTX, XLSM, XLSX, macros, office};
pub use made::{keep, pages, whole};
pub use photo::Photos;
pub use place::{Coming, Place};

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use axum::{Json, Router, routing};
use kind::{Kinds, Seen};
use roka_core::{Id, Moves, Reader, Record, Refusal, Resource, Result, Round, Schema, Tx, refuse};
pub use roka_web::{FileType, Told};
use roka_web::{Module, PUBLIC, SIGNED_IN, delete, get, post};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use uuid::Uuid;

/// What is known of one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Schema, Record)]
#[schema(name = "KeptFile")]
pub struct File {
    pub id: Id<File>,
    pub name: String,
    pub r#type: String,
    pub size: Option<i64>,
    /// Of a picture, in pixels.
    pub width: Option<i32>,
    pub height: Option<i32>,
}

/// Where files are kept, and what is taken.
pub struct Files {
    place: Place,
    cold: Option<Place>,
    was: Option<Place>,
    cold_was: Option<Place>,
    /// What is said of where files are was held against where they are, since the program began.
    compared: AtomicBool,
    /// The most bytes one may have that is sent through the program.
    pub largest: usize,
    /// The most one may have that its sender puts straight into the bucket.
    pub largest_direct: usize,
    /// The types that are taken: all a system has a use for, of those a file is told to be ([`Files::told`]). Those of its modules
    /// (`Module::files`) are among them. What one record takes less of, its handler says ([`Attach`]).
    pub types: Vec<&'static str>,
    kinds: Kinds,
    /// How pictures are kept; none: as they are sent, with all they say of where they were taken, and without a small one.
    pub photos: Option<Photos>,
    /// The most bytes one person may have here that no record has yet; those he put straight into the bucket himself count apart.
    pub loose: usize,
    pub loose_direct: usize,
    /// Pictures are worked on two at once, and all of them share so many megabytes.
    at_once: Semaphore,
    memory: Semaphore,
    room: room::Room,
}

impl Files {
    /// `at` is a folder or a bucket (APP_FILES).
    pub fn open(at: &str) -> anyhow::Result<Self> {
        Ok(Self {
            place: Place::open(at)?,
            cold: None,
            was: None,
            cold_was: None,
            compared: AtomicBool::new(false),
            largest: 15 << 20,
            largest_direct: 1 << 30,
            types: vec!["image/jpeg", "image/png", "image/webp", "application/pdf"],
            kinds: Kinds::new(),
            photos: Some(Photos::default()),
            loose: 200 << 20,
            loose_direct: 5 << 30,
            at_once: Semaphore::new(2),
            memory: Semaphore::new(photo::MEMORY as usize),
            room: room::Room::default(),
        })
    }
    pub fn place(&self) -> &Place {
        &self.place
    }
    /// Takes these too: a module knows them.
    pub fn add(&mut self, types: &[FileType]) {
        self.kinds.add(types);
        self.types.extend(types.iter().map(|t| t.name));
    }
    /// The types a file can be told to be, by Roka or by a module.
    pub fn told(&self) -> Vec<&'static str> {
        self.kinds.names()
    }
    /// What is wrong with the types to be taken: one that no file is ever told to be would never be taken, and one that a page would
    /// run is not to be, for a file is given on the system's own address.
    pub fn unfit(&self) -> Option<String> {
        if self.place.is_put_to() && self.largest_direct > place::MOST_IN_ONE {
            let most = place::MOST_IN_ONE;
            return Some(format!(
                "files.largest_direct is {}: a bucket takes no more than {most} bytes in one go",
                self.largest_direct
            ));
        }
        let told = self.told();
        self.types.iter().find_map(|name| {
            if kind::runs(name) {
                return Some(format!("files of the type {name} are never kept: a page would run them, or it is no type"));
            }
            (!told.contains(name)).then(|| {
                let told = told.join(", ");
                format!("files of the type {name} are to be taken, and none is ever told to be one: {told}")
            })
        })
    }
    /// What the beginning says it is, where it may be taken. An archive is looked into once it is there whole, where one that is told
    /// by what is in it is taken; none: that is yet to be seen.
    fn by_head(&self, head: &[u8]) -> Result<Option<&'static str>> {
        let kind = match self.kinds.by_head(head) {
            Seen::Archive if self.kinds.looks_inside(&self.types) => return Ok(None),
            Seen::Archive => "application/zip",
            Seen::Is(name) => name,
        };
        self.taken(kind).map(Some)
    }
    /// What the archive is that is kept whole there, where it may be taken.
    async fn by_inside(&self, at: &str, size: usize) -> Result<&'static str> {
        let size = u64::try_from(size).unwrap_or(u64::MAX);
        self.taken(self.kinds.by_inside(&self.place, at, size).await?)
    }
    fn taken(&self, kind: &'static str) -> Result<&'static str> {
        if self.types.contains(&kind) {
            Ok(kind)
        } else {
            // What it is told to be, for whoever wonders why.
            Err(Refusal {
                reason: kind.to_owned(),
                ..Refusal::new(422, "file_type_not_allowed")
            }
            .into())
        }
    }
}

/// The routes: sending one (`POST /api/files?name=…`, the bytes as the body), and having it (`GET /api/files/{id}`, `?small` for the
/// small one of a picture).
pub fn module() -> Module {
    let download = Router::new().route("/api/files/{id}", routing::get(giving::download));
    Module::new("files")
        .routes([
            post("/api/files", SIGNED_IN, sending::upload)
                .refuses(&[
                    "file_not_kept",
                    "file_too_large",
                    "file_type_not_allowed",
                    "picture_unreadable",
                    "too_many_at_once",
                    "too_many_loose",
                    "upload_broken",
                ])
                .repeatable(
                    "a file sent twice is two files, and what is not attached goes within a day",
                )
                // Of a guest it is his alone until a record that is for guests has it: he attaches it nowhere else.
                .for_guests(),
            get("/api/files/types", SIGNED_IN, types).for_guests(),
            post("/api/files/direct", SIGNED_IN, sending::direct)
                .refuses(&[
                    "direct_upload_unavailable",
                    "file_too_large",
                    "file_type_not_allowed",
                    "too_many_loose",
                    "too_many_unsent",
                ])
                .repeatable(
                    "another address for another file, and what is not attached goes within a day",
                ),
            post("/api/files/{id}/sent", SIGNED_IN, sending::sent)
                .refuses(&[
                    "file_being_looked_at",
                    "file_not_kept",
                    "file_not_sent",
                    "file_too_large",
                    "file_type_not_allowed",
                    "picture_unreadable",
                    "upload_broken",
                ])
                .repeatable("what is looked at once is not looked at again"),
            delete("/api/files/{id}", SIGNED_IN, sending::let_go).for_guests(),
        ])
        .axum_for_guests(PUBLIC, download)
        .describes(
            "GET /api/files/{id}",
            serde_json::json!({
                "operationId": "files.download",
                "description": "The bytes of a file, for whoever sees the record it belongs to: with its name in Content-Disposition. A part of it is had by Range.",
                "x-for-guests": true,
                "parameters": [
                    {"name": "id", "in": "path", "required": true, "schema": {"type": "string", "format": "uuid"}},
                    {"name": "small", "in": "query", "required": false, "schema": {"type": "integer", "enum": [1]}, "description": "The small one of a picture; 404 where there is none."},
                ],
                "responses": {
                    "200": {"description": "The file.", "content": {"*/*": {"schema": {"type": "string", "format": "binary"}}}},
                    "default": roka_web::refused(),
                },
            }),
        )
        .round(Round::every(
            Duration::from_hours(1),
            "files.clean",
            cleaning::clean_up,
        ))
}

/// The types that are taken: a page says them before one is chosen, and not only once it was the wrong one.
async fn types(db: Reader) -> Result<Json<Vec<String>>> {
    let files: Arc<Files> = db.shared()?;
    Ok(Json(files.types.iter().map(|&t| t.to_owned()).collect()))
}

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Migrations = roka_core::migrations!("migrations", "files");

/// What the system may keep besides what is taken from people ([`Files::types`]): what it writes itself. Nothing a page would
/// run (HTML, SVG, scripts): a file is given on the system's own address.
pub const MADE: &[&str] = &[
    "text/csv",
    "text/plain",
    "application/json",
    "application/zip",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
];

/// The small one of a picture is called so in the place.
fn small(id: Uuid) -> String {
    format!("{id}.small")
}

/// Where one puts a file himself, before it is looked at.
fn coming(id: Uuid) -> String {
    format!("direct-{id}")
}

/// Ties files to a record and takes them off it, in the transaction that has the record: where it may have several. One that a
/// field of the record names comes and goes with the field, and needs neither.
pub trait Attach {
    /// Only what he sent himself, that is whole and nothing has yet, and of the types the operation says that the record was locked for
    /// ([`roka_core::Operation::takes_files`]). The history of the record tells of it.
    fn attach<T: Resource>(
        &self,
        record: &T,
        files: &[Id<File>],
    ) -> impl Future<Output = Result<()>> + Send;

    /// Takes files off the record that has them: they are loose again, as if just sent, and go after a day unless whoever sent them
    /// attaches them anew. The history of the record tells of it.
    fn detach<T: Resource>(
        &self,
        record: &T,
        files: &[Id<File>],
    ) -> impl Future<Output = Result<()>> + Send;
}

/// What [`keep`] refuses with, for a route that makes a file.
pub const MAKING: &[&str] = &["file_type_not_kept"];
pub use roka_core::ATTACHING;

impl Attach for Tx {
    async fn attach<T: Resource>(&self, record: &T, files: &[Id<File>]) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        if self.context().kinds.get(T::NAME).is_none() {
            return Err(anyhow::anyhow!(
                "files are attached to a {} that is no resource of a module: Module::resource",
                T::NAME
            )
            .into());
        }
        let id = identified(record)?;
        let types = self.files_taken::<T>(id)?;
        let all: Vec<_> = files.iter().map(|file| (id, file.uuid())).collect();
        let found = tie(self, T::NAME, &all).await?;
        if found.len() != files.len() {
            return Err(refuse("file_unknown"));
        }
        if let Some(allowed) = types
            && found.iter().any(|f| !allowed.contains(&f.r#type.as_str()))
        {
            return Err(refuse("file_type_not_allowed"));
        }
        let new = found.iter().filter(|one| one.comes);
        told_of::<T>(self, id, (Vec::new(), new.map(Typed::told).collect()));
        Ok(())
    }

    async fn detach<T: Resource>(&self, record: &T, files: &[Id<File>]) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let id = identified(record)?;
        let all: Vec<_> = files.iter().map(|file| (id, file.uuid())).collect();
        let gone = untie(self, T::NAME, &all).await?;
        if gone.len() != files.len() {
            return Err(refuse("file_unknown"));
        }
        told_of::<T>(
            self,
            id,
            (gone.iter().map(Typed::told).collect(), Vec::new()),
        );
        Ok(())
    }
}

fn identified<T: Resource>(record: &T) -> Result<Uuid> {
    let id = record.id();
    Ok(id.ok_or_else(|| anyhow::anyhow!("{} has no id", T::NAME))?)
}

/// The files that came to a record and went from it stand in its history, as rows that belong to it do. A name says something of whoever
/// the record is about.
fn told_of<T: Resource>(tx: &Tx, id: Uuid, (gone, new): (Vec<Value>, Vec<Value>)) {
    if !gone.is_empty() || !new.is_empty() {
        tx.rows_changed::<T>(id, "roka_files.file", (gone.into(), new.into()), true);
    }
}

#[derive(Record)]
struct Typed {
    of: Uuid,
    id: Uuid,
    name: String,
    r#type: String,
    /// The record did not have it before.
    comes: bool,
}
impl Typed {
    fn told(&self) -> Value {
        json!({"id": self.id, "name": self.name})
    }
}

/// Has these files belong to these records, each `(record, file)`, and gives those that could: whole, and nobody's or the record's
/// already. Of those that are nobody's, whoever sent one ties it; the system (a task that made it) only what it kept itself, never
/// what somebody sent.
async fn tie(tx: &Tx, kind: &str, all: &[(Uuid, Uuid)]) -> Result<Vec<Typed>> {
    let by = if tx.caller().is_system() {
        None
    } else {
        Some(tx.account()?)
    };
    let (records, files): (Vec<Uuid>, Vec<Uuid>) = all.iter().copied().unzip();
    tx.all(
        "UPDATE roka_files.file f SET kind = $3, record_id = t.record FROM unnest($4::uuid[], $1::uuid[]) AS t (record, file) WHERE f.id = t.file AND ((f.kind, f.record_id) = ($3, t.record) OR (f.record_id IS NULL AND (($2::uuid IS NULL AND f.kept) OR f.sent_by = $2))) AND f.size IS NOT NULL AND NOT f.goes RETURNING t.record AS of, f.id, f.name, f.type, old.record_id IS NULL AS comes",
        &[&files, &by, &kind, &records],
    )
    .await
}

/// Takes files off the records that have them, each `(record, file)`: they are loose again, as if just sent.
async fn untie(tx: &Tx, kind: &str, all: &[(Uuid, Uuid)]) -> Result<Vec<Typed>> {
    let (records, files): (Vec<Uuid>, Vec<Uuid>) = all.iter().copied().unzip();
    tx.all(
        "UPDATE roka_files.file f SET kind = NULL, record_id = NULL, sent_at = $4 FROM unnest($3::uuid[], $1::uuid[]) AS t (record, file) WHERE f.id = t.file AND (f.kind, f.record_id) = ($2, t.record) RETURNING t.record AS of, f.id, f.name, f.type, false AS comes",
        &[&files, &kind, &records, &tx.now()],
    )
    .await
}

/// A field that holds the id of a file (`photo_id: Option<Id<File>>`) has the file belong to the record: as it is made, as it is
/// saved with another, and as it goes.
pub fn belonging() -> roka_core::Belonging {
    roka_core::Belonging {
        type_name: std::any::type_name::<File>(),
        moves: |tx, moves| Box::pin(async move { have_moved(&tx, moves).await }),
    }
}

async fn have_moved(tx: &Tx, moves: Moves) -> Result<()> {
    if !moves.goes.is_empty() {
        untie(tx, moves.kind, &moves.goes).await?;
    }
    if moves.comes.is_empty() {
        return Ok(());
    }
    let all: Vec<_> = moves.comes.iter().map(|one| (one.to, one.id)).collect();
    let found = tie(tx, moves.kind, &all).await?;
    for one in &moves.comes {
        let Some(file) = found
            .iter()
            .find(|file| (file.of, file.id) == (one.to, one.id))
        else {
            return Err(Refusal::new(422, "file_unknown").at_field(one.field).into());
        };
        if one
            .types
            .is_some_and(|all| !all.contains(&file.r#type.as_str()))
        {
            let no = Refusal::new(422, "file_type_not_allowed");
            return Err(no.at_field(one.field).into());
        }
    }
    Ok(())
}

/// The files of records that go: what nothing has any more goes with the next round.
pub const GO_ALONG: roka_core::Along = roka_core::Along {
    name: "files",
    sql: "UPDATE roka_files.file SET kind = NULL, record_id = NULL, sent_at = '-infinity' WHERE kind = $1 AND record_id = ANY ($2)",
};

/// A name as that of a file of another type.
fn called(name: &str, kind: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let ends = if kind == "image/png" { "png" } else { "jpg" };
    format!("{stem}.{ends}")
}

fn clean(name: &str) -> String {
    let last = name
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or_default();
    let name: String = last.chars().filter(|c| !c.is_control()).take(200).collect();
    if name.is_empty() || name == "." || name == ".." {
        "file".to_owned()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bucket_takes_no_more_than_it_can_in_one_go() {
        let mut files = Files::open("http://key:secret@127.0.0.1:9/files").unwrap();
        assert_eq!(files.unfit(), None);
        files.largest_direct = place::MOST_IN_ONE + 1;
        assert!(files.unfit().is_some());
        // Nobody puts anything straight into a folder.
        let mut files = Files::open(".").unwrap();
        files.largest_direct = place::MOST_IN_ONE + 1;
        assert_eq!(files.unfit(), None);
    }

    #[test]
    fn a_name_is_only_a_name() {
        for (typed, kept) in [
            ("../../etc/passwd", "passwd"),
            ("C:\\x\\报告.png", "报告.png"),
            ("", "file"),
            ("..", "file"),
            ("a\0\nb", "ab"),
            ("dir/", "dir"),
        ] {
            assert_eq!(clean(typed), kept, "{typed:?}");
        }
        assert_eq!(clean(&"字".repeat(300)).chars().count(), 200);
    }
}
