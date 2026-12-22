//! Keeps what people send: the bytes in a folder or a bucket, who sent them and which record they belong to in the database. They
//! come and go through the program: what a file is, is read from its bytes and not from its name, and who may have it is asked
//! each time, by the rule of the record it belongs to.

extern crate roka_core as roka;

pub mod beside;
mod cleaning;
mod giving;
mod kind;
mod made;
mod photo;
mod place;
mod sending;

pub use giving::{Kept, read};
pub use kind::{DOCM, DOCX, PPTM, PPTX, XLSM, XLSX, macros, office};
pub use made::{keep, pages, whole};
pub use photo::Photos;
pub use place::{Coming, Place};

use std::{sync::Arc, time::Duration};

use axum::{Json, Router, routing};
use kind::{Kinds, Seen};
use roka_core::{Id, Reader, Record, Refusal, Resource, Result, Schema, Topic, Tx, refuse};
pub use roka_web::{FileType, Told};
use roka_web::{Module, PUBLIC, SIGNED_IN, get, post};
use serde::Serialize;
use tokio::sync::Semaphore;
use uuid::Uuid;

/// What is known of one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Schema, Record)]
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
    /// Pictures are worked on two at once: each takes a hundred megabytes or more while it is.
    at_once: Semaphore,
    /// So many are taken in at once: a part of each is in memory.
    taken_in: Semaphore,
}

impl Files {
    /// `at` is a folder or a bucket (APP_FILES).
    pub fn open(at: &str) -> anyhow::Result<Self> {
        Ok(Self {
            place: Place::open(at)?,
            largest: 15 << 20,
            largest_direct: 1 << 30,
            types: vec!["image/jpeg", "image/png", "image/webp", "application/pdf"],
            kinds: Kinds::new(),
            photos: Some(Photos::default()),
            at_once: Semaphore::new(2),
            taken_in: Semaphore::new(32),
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
            post("/api/files", SIGNED_IN, sending::upload).repeatable(
                "a file sent twice is two files, and what is not attached goes within a day",
            ),
            get("/api/files/types", SIGNED_IN, types),
            post("/api/files/direct", SIGNED_IN, sending::direct).repeatable(
                "another address for another file, and what is not attached goes within a day",
            ),
            post("/api/files/{id}/sent", SIGNED_IN, sending::sent)
                .repeatable("what is looked at once is not looked at again"),
        ])
        .axum(PUBLIC, download)
        .every(Duration::from_hours(1), "files.clean", cleaning::clean_up)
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

/// Ties files to a record and takes them off it, in the transaction that has the record.
pub trait Attach {
    /// Only what he sent himself, that is whole and nothing has yet. `types` are those the record takes, where that is less than
    /// all.
    fn attach<T: Resource>(
        &self,
        record: &T,
        files: &[Id<File>],
        types: Option<&[&str]>,
    ) -> impl Future<Output = Result<()>> + Send;

    /// Takes files off the record that has them: they are loose again, as if just sent, and go after a day unless whoever sent them
    /// attaches them anew.
    fn detach<T: Resource>(
        &self,
        record: &T,
        files: &[Id<File>],
    ) -> impl Future<Output = Result<()>> + Send;
}

impl Attach for Tx {
    async fn attach<T: Resource>(
        &self,
        record: &T,
        files: &[Id<File>],
        types: Option<&[&str]>,
    ) -> Result<()> {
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
        let id = record
            .id()
            .ok_or_else(|| anyhow::anyhow!("{} has no id", T::NAME))?;
        // Who sent it attaches it; the system (a task that made it) only what it kept itself, never what somebody sent.
        let by = if self.caller().is_system() {
            None
        } else {
            Some(self.account()?)
        };
        let found: Vec<Typed> = self
            .all(
                "UPDATE roka_files.file SET kind = $3, record_id = $4 WHERE id = ANY ($1) AND (($2::uuid IS NULL AND kept) OR sent_by = $2) AND (record_id IS NULL OR (kind, record_id) = ($3, $4)) AND size IS NOT NULL RETURNING type",
                &[&files, &by, &T::NAME, &id],
            )
            .await?;
        if found.len() != files.len() {
            return Err(refuse("file_unknown"));
        }
        if let Some(allowed) = types
            && found.iter().any(|f| !allowed.contains(&f.r#type.as_str()))
        {
            return Err(refuse("file_type_not_allowed"));
        }
        self.changed(Topic::of(T::NAME, id));
        Ok(())
    }

    async fn detach<T: Resource>(&self, record: &T, files: &[Id<File>]) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let id = record
            .id()
            .ok_or_else(|| anyhow::anyhow!("{} has no id", T::NAME))?;
        let sql = "UPDATE roka_files.file SET kind = NULL, record_id = NULL, sent_at = $4 WHERE id = ANY ($1) AND (kind, record_id) = ($2, $3)";
        let gone = self
            .execute(sql, &[&files, &T::NAME, &id, &self.now()])
            .await?;
        if usize::try_from(gone).ok() != Some(files.len()) {
            return Err(refuse("file_unknown"));
        }
        self.changed(Topic::of(T::NAME, id));
        Ok(())
    }
}

#[derive(Record)]
struct Typed {
    r#type: String,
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
