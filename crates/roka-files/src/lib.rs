//! Keeps what people send: the bytes in a folder or a bucket, who sent them and which record they belong to in the database. They
//! come and go through the program: what a file is, is read from its bytes and not from its name, and who may have it is asked
//! each time, by the rule of the record it belongs to.

extern crate roka_core as roka;

mod address;
mod answers;
pub mod beside;
mod clamd;
mod cleaning;
pub mod cold;
mod giving;
mod held;
mod kind;
mod made;
pub mod moving;
pub mod packs;
mod parts;
mod photo;
mod place;
mod room;
mod scaling;
mod sending;
mod trying;
mod unfinished;
mod virus;

pub use giving::{Kept, read};
pub use held::prove_clamav;
pub use kind::{DOCM, DOCX, PPTM, PPTX, XLSM, XLSX, macros, office};
pub use made::{fetched, keep, pages, whole};
pub use photo::Photos;
pub use place::{Coming, Place};
pub use virus::{Held, HeldAs, LOOK_AFTER};

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use axum::{Json, Router, routing};
use clamd::Clamd;
use kind::{Kinds, Seen};
use roka_core::{Id, Moves, Reader, Record, Refusal, Resource, Result, Round, Schema, Tx, refuse};
pub use roka_web::{FileType, Told};
use roka_web::{Module, PUBLIC, SIGNED_IN, delete, get, post, put};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use uuid::Uuid;
use virus::has_virus;

/// What is known of one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Schema)]
#[schema(name = "KeptFile")]
pub struct File {
    pub id: Id<File>,
    pub name: String,
    pub r#type: String,
    pub size: Option<i64>,
    /// Of a picture, in pixels.
    pub width: Option<i32>,
    pub height: Option<i32>,
    /// Why nobody has its content, or not yet; left out where whoever sees it has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<Held>,
}

/// How soon to come again where the place files are kept in did not answer.
const TRY_AGAIN: Duration = Duration::from_secs(5);

/// Where files are kept, and what is taken.
pub struct Files {
    place: Place,
    cold: Option<Place>,
    was: Option<Place>,
    cold_was: Option<Place>,
    clamd: Option<Clamd>,
    /// What is said of where files are was held against where they are, since the program began.
    compared: AtomicBool,
    /// The most bytes one may have; what is larger than [`Files::in_one`] comes in parts.
    pub largest: usize,
    /// The most one may have that is sent in one go, and any picture.
    pub largest_in_one: usize,
    /// The types that are taken: all a system has a use for, of those a file is told to be ([`Files::told`]). Those of its modules
    /// (`Module::files`) are among them. What one record takes less of, its handler says ([`Attach`]).
    pub types: Vec<&'static str>,
    kinds: Kinds,
    /// How pictures are kept; none: as they are sent, with all they say of where they were taken, and without a small one.
    pub photos: Option<Photos>,
    /// The most bytes one person may have here that no record has yet, and what a guest may.
    pub loose: usize,
    pub loose_of_guests: usize,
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
            clamd: None,
            compared: AtomicBool::new(false),
            largest: 1 << 30,
            largest_in_one: 15 << 20,
            types: vec!["image/jpeg", "image/png", "image/webp", "application/pdf"],
            kinds: Kinds::new(),
            photos: Some(Photos::default()),
            loose: 5 << 30,
            loose_of_guests: 200 << 20,
            at_once: Semaphore::new(2),
            memory: Semaphore::new(photo::MEMORY as usize),
            room: room::Room::default(),
        })
    }
    pub fn place(&self) -> &Place {
        &self.place
    }
    /// Where browsers reach the bucket, to put the parts of large files there themselves (APP_FILES_BROWSER).
    pub fn set_browser(&mut self, at: &str) -> anyhow::Result<()> {
        self.place.reached_by_browsers_at(at)
    }
    /// The most one may have that is sent in one go, and any picture.
    pub fn in_one(&self) -> usize {
        self.largest_in_one.min(self.largest)
    }
    /// How large one may be, by its type.
    pub fn most(&self) -> roka_core::LargestFile {
        let pictures = self
            .types
            .iter()
            .filter(|kind| self.photos.is_some() && photo::format(kind).is_some());
        roka_core::LargestFile {
            any: self.largest,
            less: pictures.map(|kind| (*kind, self.in_one())).collect(),
        }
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
    /// What is wrong with what is to be taken: a size that does not fit in the parts a store takes, or in what one may have here; a type that no file is ever told to be would never be taken, and one that a page would
    /// run is not to be, for a file is given on the system's own address.
    pub fn unfit(&self) -> Option<String> {
        let most = parts::MOST * place::PART as u64;
        if self.largest as u64 > most {
            return Some(format!(
                "files.largest (APP_FILES_LARGEST) is {}: no file comes in more than {} parts, {most} bytes",
                self.largest,
                parts::MOST
            ));
        }
        if self.loose < self.largest {
            return Some(format!(
                "files.loose (APP_FILES_LOOSE) is {} and files.largest (APP_FILES_LARGEST) {}: nobody could send one so large",
                self.loose, self.largest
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

/// The routes: sending one (`POST /api/files?name=…`, the bytes as the body; a large one in parts from `POST /api/files/unfinished` on),
/// and having it (`GET /api/files/{id}`, `?small` for the
/// small one of a picture). Those for whoever looks after what did not pass the check for viruses are there where nothing is checked
/// too (`scans`: [`Files::scans`]): what was found before stays.
pub fn module(scans: bool) -> Module {
    let download = Router::new().route("/api/files/{id}", routing::get(giving::download));
    let module = Module::new("files")
        .routes([
            post("/api/files", SIGNED_IN, sending::upload)
                .refuses(&[
                    "file_has_virus",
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
            get("/api/files/unfinished", SIGNED_IN, unfinished::unfinished)
                .refuses(&["file_not_kept"]),
            post("/api/files/unfinished", SIGNED_IN, unfinished::begin)
                .refuses(&[
                    "file_not_kept",
                    "file_too_large",
                    "too_many_loose",
                    "too_many_unsent",
                ])
                .repeatable("the same mark and size go on with the same file"),
            put("/api/files/{id}/parts/{number}", SIGNED_IN, unfinished::part)
                .refuses(&[
                    "file_being_looked_at",
                    "file_not_kept",
                    "file_type_not_allowed",
                    "part_unknown",
                    "too_many_at_once",
                    "upload_broken",
                ])
                .repeatable("a part sent twice is kept once"),
            post("/api/files/{id}/addresses", SIGNED_IN, unfinished::addresses)
                .refuses(&["file_being_looked_at", "file_not_kept", "part_unknown"])
                .repeatable("only addresses are given out"),
            post("/api/files/{id}/sent", SIGNED_IN, unfinished::sent)
                .refuses(&[
                    "file_being_looked_at",
                    "file_has_virus",
                    "file_not_kept",
                    "file_too_large",
                    "file_type_not_allowed",
                    "parts_missing",
                    "picture_unreadable",
                ])
                .repeatable("what is looked at once is not looked at again"),
            get("/api/files/{id}/known", SIGNED_IN, held::known)
                .live()
                .for_guests(),
            delete("/api/files/{id}", SIGNED_IN, sending::let_go).for_guests(),
            get("/api/files/held", LOOK_AFTER, held::list).live(),
            get("/api/files/checking", LOOK_AFTER, held::stands).live(),
            post("/api/files/held/give", LOOK_AFTER, held::give)
                .named("give")
                .confirmed()
                .refuses(held::REFUSED),
            post("/api/files/held/take-away", LOOK_AFTER, held::take_away)
                .named("take_away")
                .confirmed()
                .refuses(held::REFUSED)
                .repeatable("what is gone already is refused, and nothing else goes"),
            post("/api/files/held/check-again", LOOK_AFTER, held::check_again)
                .named("check_again")
                .refuses(held::REFUSED_AGAIN),
        ])
        .axum_for_guests(PUBLIC, download)
        .describes(
            "GET /api/files/{id}",
            serde_json::json!({
                "operationId": "files.download",
                "description": "The bytes of a file, for whoever sees the record it belongs to: with its name in Content-Disposition. A part of it is had by Range. 409 where it did not pass the check for viruses (file_has_virus, file_not_checked), or not yet (file_not_checked_yet).",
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
        .setting(&virus::GIVE_UNCHECKED)
        .setting(&virus::VIRUS_KEPT)
        .setting(&virus::SIGNATURES_OLD)
        .settings_by(LOOK_AFTER)
        .notices(&[virus::FOUND, virus::WRONG])
        .task::<virus::Check>()
        .check("files", async |cx| held::told(&cx).await);
    if !scans {
        return module;
    }
    module.round(
        Round::every(Duration::from_mins(1), "files.checks", virus::checks)
            .at_least_every(Duration::from_mins(5)),
    )
}

/// The types that are taken: a page says them before one is chosen, and not only once it was the wrong one.
async fn types(db: Reader) -> Result<Json<Vec<String>>> {
    let files: Arc<Files> = db.shared()?;
    Ok(Json(files.types.iter().map(|&t| t.to_owned()).collect()))
}

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Set = roka_core::migrations!("migrations", "files");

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

/// Ties files to a record and takes them off it, in the transaction that has the record: where it may have several. One that a
/// field of the record names comes and goes with the field, and needs neither.
pub trait Attach {
    /// Only what he sent himself, that is whole and nothing has yet, that has no virus as far as is known, and of the types the operation says that the record was locked for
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
        if let Some(one) = found.iter().find(|f| f.has_virus) {
            return Err(has_virus(one.held_by.clone().unwrap_or_default()));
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
    /// It comes, and has a virus.
    has_virus: bool,
    held_by: Option<String>,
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
    let by: Option<Vec<_>> = if tx.caller().is_system() {
        None
    } else {
        // What he says as himself while he sits in the seat of another has a picture that was sent from there.
        let sent = [Some(tx.account()?), tx.caller().seat];
        Some(sent.into_iter().flatten().collect())
    };
    let (records, files): (Vec<Uuid>, Vec<Uuid>) = all.iter().copied().unzip();
    tx.all(
        "UPDATE roka_files.file f SET kind = $3, record_id = t.record FROM unnest($4::uuid[], $1::uuid[]) AS t (record, file) WHERE f.id = t.file AND ((f.kind, f.record_id) = ($3, t.record) OR (f.record_id IS NULL AND (f.emptied_at IS NULL OR f.held = 'virus') AND (($2::uuid[] IS NULL AND f.kept) OR f.sent_by = ANY ($2)))) AND f.size IS NOT NULL AND NOT f.goes RETURNING t.record AS of, f.id, f.name, f.type, old.record_id IS NULL AS comes, old.record_id IS NULL AND f.held IS NOT DISTINCT FROM 'virus' AS has_virus, f.held_by",
        &[&files, &by, &kind, &records],
    )
    .await
}

/// Takes files off the records that have them, each `(record, file)`: they are loose again, as if just sent.
async fn untie(tx: &Tx, kind: &str, all: &[(Uuid, Uuid)]) -> Result<Vec<Typed>> {
    let (records, files): (Vec<Uuid>, Vec<Uuid>) = all.iter().copied().unzip();
    tx.all(
        "UPDATE roka_files.file f SET kind = NULL, record_id = NULL, sent_at = $4 FROM unnest($3::uuid[], $1::uuid[]) AS t (record, file) WHERE f.id = t.file AND (f.kind, f.record_id) = ($2, t.record) RETURNING t.record AS of, f.id, f.name, f.type, false AS comes, false AS has_virus, f.held_by",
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
        if file.has_virus {
            let no = Refusal::new(422, "file_has_virus");
            return Err(no.at_field(one.field).into());
        }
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

/// The files of records that go for good: what nothing has any more goes with the next round.
pub const GO_ALONG: roka_core::Along = roka_core::Along {
    name: "files",
    table: "roka_files.file",
    kind: "kind",
    record: "record_id",
    lets_go: Some(
        "UPDATE roka_files.file SET kind = NULL, record_id = NULL, sent_at = '-infinity' WHERE kind = $1 AND record_id = ANY ($2)",
    ),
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
    fn what_could_never_be_sent_is_not_to_be_taken() {
        let mut files = Files::open(".").unwrap();
        assert_eq!(files.unfit(), None);
        files.loose = files.largest - 1;
        assert!(files.unfit().unwrap().contains("APP_FILES_LOOSE"));
        files.loose = usize::MAX;
        files.largest = 100 << 30;
        assert!(files.unfit().unwrap().contains("APP_FILES_LARGEST"));
    }

    #[test]
    fn browsers_are_sent_to_the_same_bucket_and_told_no_key() {
        let open = || Files::open("https://key:secret@s3.inner.example/files?region=eu").unwrap();
        let mut files = open();
        assert_eq!(files.place().put_to_by_browsers(), None);
        files
            .set_browser("https://files.example.com:8443/files?region=eu")
            .unwrap();
        assert_eq!(
            files.place().put_to_by_browsers(),
            Some("https://files.example.com:8443")
        );
        files
            .set_browser("https://files.example.com?bucket=files&region=eu")
            .unwrap();
        for (at, wrong) in [
            ("https://a:b@files.example.com/files?region=eu", "no KEY"),
            ("https://files.example.com/others?region=eu", "others"),
            ("https://files.example.com/files", "?region=eu"),
            ("files.example.com/files", "not an address"),
        ] {
            let no = format!("{:#}", open().set_browser(at).unwrap_err());
            assert!(no.contains(wrong), "{no}");
        }
        assert!(
            Files::open(".")
                .unwrap()
                .set_browser("https://files.example.com/files")
                .is_err()
        );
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
