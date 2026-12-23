//! A file the system makes itself (`roka::files::keep`): kept for whom it is, attached by the task that made it, downloaded by
//! the record's rule like any sent one.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{Body, Method, TestApp, json};

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Consignment {
    id: Id<Consignment>,
    name: String,
}

impl Resource for Consignment {
    const NAME: &'static str = "consignment";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

/// Writes down a consignment as a sheet, afterwards.
#[derive(Serialize, Deserialize)]
struct Sheet {
    consignment: Id<Consignment>,
    by: Id<Account>,
}

impl Task for Sheet {
    const NAME: &'static str = "parcels.sheet";

    async fn run(self, job: Job) -> Result<()> {
        let id = self.consignment;
        let it: Consignment = job
            .transaction(|tx| async move { tx.find(id).await })
            .await?;
        let bytes = format!("id,name\n{},{}\n", it.id, it.name).into_bytes();
        let file = roka::files::keep(
            job.context(),
            self.by,
            "consignment.csv",
            "text/csv",
            roka::files::whole(bytes),
        )
        .await?;
        job.transaction(|tx| {
            let it = it.clone();
            async move { tx.attach(&it, &[file.id], None).await }
        })
        .await
    }
}

async fn sheet(tx: Tx, Path(id): Path<Id<Consignment>>) -> Result<()> {
    let _: Consignment = tx.find(id).await?;
    tx.enqueue(Sheet {
        consignment: id,
        by: tx.account()?,
    })
}

/// Attaches, as the system, a file somebody sent: which the system may not.
#[derive(Serialize, Deserialize)]
struct Adopt {
    consignment: Id<Consignment>,
    file: Id<roka::files::File>,
}

impl Task for Adopt {
    const NAME: &'static str = "parcels.adopt";

    async fn run(self, job: Job) -> Result<()> {
        let (id, file) = (self.consignment, self.file);
        job.transaction(|tx| async move {
            let it: Consignment = tx.find(id).await?;
            tx.attach(&it, &[file], None).await
        })
        .await
    }
}

async fn adopt(
    tx: Tx,
    Path(consignment): Path<Id<Consignment>>,
    Json(file): Json<Id<roka::files::File>>,
) -> Result<()> {
    tx.enqueue(Adopt { consignment, file })
}

#[derive(Deserialize, Schema)]
struct Asked {
    to: String,
    note: usize,
}

/// The sheets of a consignment, to whoever is named, with a note made just now of so many bytes.
async fn letter(tx: Tx, Path(id): Path<Id<Consignment>>, Json(asked): Json<Asked>) -> Result<()> {
    let mut mail = Mail::to_address(asked.to, "Your consignment", "The sheet is with this.")
        .with_bytes("note.txt", "text/plain", &vec![b'n'; asked.note]);
    for file in tx.attached(&[id]).await?.remove(&id).unwrap_or_default() {
        mail = mail.with(&file);
    }
    tx.mail(mail)
}

fn parcels() -> App {
    App::new("kept", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("parcels")
                .resource::<Consignment>()
                .task::<Sheet>()
                .task::<Adopt>()
                .routes([
                    post("/api/consignments/{id}/sheet", SIGNED_IN, sheet),
                    post("/api/consignments/{id}/adopt", SIGNED_IN, adopt),
                    post("/api/consignments/{id}/letter", SIGNED_IN, letter)
                        .refuses(roka::mail::SENDING)
                        .refuses(roka::mail::SENDING),
                ]),
        )
}

#[tokio::test]
async fn the_system_keeps_only_types_it_may_and_what_a_page_would_run_is_downloaded() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    let by: Id<Account> = Id::new(ann.account().await.parse().unwrap());
    for kind in ["text/html", "image/svg+xml", "application/javascript"] {
        let kept = roka::files::keep(
            app.context(),
            by,
            "page",
            kind,
            roka::files::whole("<script>"),
        )
        .await;
        assert!(
            format!("{:?}", kept.err().unwrap()).contains("file_type_not_kept"),
            "{kind}"
        );
    }
    let c = uuid::Uuid::new_v4();
    let db = app.owner_connection().await;
    db.execute(
        "INSERT INTO through.consignment VALUES ($1, 'crates')",
        &[&c],
    )
    .await
    .unwrap();
    ann.post(&format!("/api/consignments/{c}/sheet"), json!({}))
        .await
        .ok();
    app.work().await;
    let files: Vec<uuid::Uuid> = app
        .sql(
            "SELECT id FROM roka_files.file WHERE kind = 'consignment'",
            &[],
        )
        .await;
    let (answer, _) = ann
        .raw(
            Method::GET,
            &format!("/api/files/{}", files[0]),
            Body::empty(),
            "",
        )
        .await;
    let said = |name| answer.headers[name].to_str().unwrap().to_owned();
    assert!(said("content-disposition").starts_with("attachment;"));
    assert_eq!(said("x-content-type-options"), "nosniff");
}

/// An export far larger than anyone may send (15 MB) is kept as it comes, a megabyte at a time, and downloaded whole.
#[tokio::test]
async fn what_the_system_makes_is_kept_as_it_comes_however_large() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    let by: Id<Account> = Id::new(ann.account().await.parse().unwrap());
    let megabytes = 40;
    let pieces = roka::files::pages(0, move |n: i64| async move {
        let page = vec![b'a' + u8::try_from(n % 26).unwrap(); 1 << 20];
        Ok((n < megabytes).then(|| (page.into(), n + 1)))
    });
    let file = roka::files::keep(app.context(), by, "large.csv", "text/csv", pieces)
        .await
        .unwrap();
    assert_eq!(file.size, Some(megabytes << 20));
    let sizes: Vec<i64> = app
        .sql(
            "SELECT size FROM roka_files.file WHERE id = $1",
            &[&file.id.uuid()],
        )
        .await;
    assert_eq!(sizes, [megabytes << 20]);
}

#[tokio::test]
async fn the_system_attaches_only_what_it_kept_itself() {
    let app = TestApp::start(parcels(), &[]).await;
    let c = uuid::Uuid::new_v4();
    let db = app.owner_connection().await;
    db.execute(
        "INSERT INTO through.consignment VALUES ($1, 'crates')",
        &[&c],
    )
    .await
    .unwrap();
    let ann = app.person("ann").await;
    let sent = ann
        .upload("note.pdf", b"%PDF-1.4\n%%EOF\n".to_vec())
        .await
        .ok();
    let file: uuid::Uuid = sent["id"].as_str().unwrap().parse().unwrap();
    ann.post(&format!("/api/consignments/{c}/adopt"), json!(file))
        .await
        .ok();
    app.work().await;
    let attached: Vec<uuid::Uuid> = app
        .sql(
            "SELECT id FROM roka_files.file WHERE record_id IS NOT NULL",
            &[],
        )
        .await;
    assert!(attached.is_empty());
}

#[tokio::test]
async fn a_file_the_system_made_is_kept_attached_by_its_task_and_downloaded_by_the_record_s_rule() {
    let app = TestApp::start(parcels(), &[]).await;
    let c = uuid::Uuid::new_v4();
    let db = app.owner_connection().await;
    db.execute(
        "INSERT INTO through.consignment VALUES ($1, 'crates')",
        &[&c],
    )
    .await
    .unwrap();
    let ann = app.person("ann").await;
    ann.post(&format!("/api/consignments/{c}/sheet"), json!({}))
        .await
        .ok();
    app.work().await;
    let files: Vec<uuid::Uuid> = app
        .sql(
            "SELECT id FROM roka_files.file WHERE kind = 'consignment' AND record_id IS NOT NULL",
            &[],
        )
        .await;
    assert_eq!(files.len(), 1);
    let (status, bytes) = ann.bytes(&format!("/api/files/{}", files[0])).await;
    assert_eq!(status, 200);
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        format!("id,name\n{c},crates\n")
    );
}

#[tokio::test]
async fn the_files_of_a_record_go_with_a_letter_within_a_limit() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    let c = uuid::Uuid::new_v4();
    let db = app.owner_connection().await;
    let sql = "INSERT INTO through.consignment VALUES ($1, 'crates')";
    db.execute(sql, &[&c]).await.unwrap();
    ann.post(&format!("/api/consignments/{c}/sheet"), json!({}))
        .await
        .ok();
    app.work().await;
    let letter = format!("/api/consignments/{c}/letter");
    let with = |note: usize| json!({"to": "bob@example.com", "note": note});
    ann.post(&letter, with(300_000))
        .await
        .refused(422, "mail_too_large");
    ann.post(&letter, with(5)).await.ok();
    app.work().await;
    let mails = app.mails();
    let went: Vec<(&str, &str, &[u8])> = mails[0]
        .with
        .iter()
        .map(|part| {
            (
                part.name.as_str(),
                part.r#type.as_str(),
                part.bytes.as_slice(),
            )
        })
        .collect();
    let sheet = format!("id,name\n{c},crates\n");
    assert_eq!(
        went,
        [
            ("note.txt", "text/plain", b"nnnnn".as_slice()),
            ("consignment.csv", "text/csv", sheet.as_bytes()),
        ]
    );
    // Gone before it went: it waits for a person.
    ann.post(&letter, with(5)).await.ok();
    let gone = "DELETE FROM roka_files.file WHERE record_id = $1";
    db.execute(gone, &[&c]).await.unwrap();
    app.work().await;
    assert!(app.mails().is_empty());
    let why: Vec<String> = app
        .sql(
            "SELECT failed FROM roka_tasks.task WHERE name = 'mail'",
            &[],
        )
        .await;
    assert!(why[0].contains("mail_file_gone"), "{why:?}");
}
