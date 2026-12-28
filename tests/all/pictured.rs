//! Files that have their place in a record: a field names one, and it is the record's from then until another is named.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{Client, TestApp, json};

const PICTURES: &[&str] = &["image/png"];

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Album {
    id: Id<Album>,
    account_id: Id<Account>,
    #[record(personal, types = PICTURES)]
    cover_id: Option<Id<File>>,
    back_id: Option<Id<File>>,
    /// That of another album, only named here.
    #[record(elsewhere)]
    like_id: Option<Id<File>>,
}

impl Resource for Album {
    const NAME: &'static str = "album";
    const TABLE: &'static str = "through.album";
    fn subject() -> Option<OwnerColumn<Self>> {
        Some(Album::account_id.into())
    }
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Schema, Record)]
struct Sheet {
    album_id: Id<Album>,
    page_no: i32,
    #[record(types = PICTURES)]
    scan_id: Option<Id<File>>,
}

impl Part for Sheet {
    const TABLE: &'static str = "through.album_page";
    const OF: &'static str = "album_id";
    const ORDER_BY: &'static str = "page_no";
    const KEY: &'static [&'static str] = &["page_no"];
    type Of = Album;
}

#[derive(Deserialize, Schema)]
struct Input {
    cover_id: Option<Id<File>>,
    back_id: Option<Id<File>>,
    like_id: Option<Id<File>>,
    #[serde(default)]
    pages: Vec<Option<Id<File>>>,
}

impl Input {
    fn sheets(&self, album: Id<Album>) -> Vec<Sheet> {
        let numbered = (1..).zip(&self.pages);
        let each = numbered.map(|(page_no, scan)| Sheet {
            album_id: album,
            page_no,
            scan_id: *scan,
        });
        each.collect()
    }
}

/// Made with one of them, and saved with another in the same transaction.
async fn make(tx: Tx, Json(input): Json<Input>) -> Result<Created<Album>> {
    let mut it = Album {
        id: tx.new_id(),
        account_id: tx.account()?,
        cover_id: input.cover_id,
        back_id: None,
        like_id: input.like_id,
    };
    tx.insert(&it).await?;
    it.back_id = input.back_id;
    tx.save(&mut it).await?;
    tx.insert_parts(&input.sheets(it.id)).await?;
    Ok(Created(it))
}

async fn change(tx: Tx, Path(id): Path<Id<Album>>, Json(input): Json<Input>) -> Result<()> {
    let mut it = tx.lock(id, anyone()).await?;
    it.cover_id = input.cover_id;
    it.back_id = input.back_id;
    it.like_id = input.like_id;
    tx.save(&mut it).await?;
    tx.replace_parts(id, &input.sheets(id)).await
}

/// Two at once that name the same one.
async fn two(tx: Tx, Json(input): Json<Input>) -> Result<()> {
    let one = |id| Album {
        id,
        account_id: roka::core::Id::new(id.uuid()),
        cover_id: input.cover_id,
        back_id: None,
        like_id: None,
    };
    tx.insert_all(&[one(tx.new_id()), one(tx.new_id())]).await
}

async fn remove(tx: Tx, Path(id): Path<Id<Album>>) -> Result<()> {
    let it = tx.lock(id, anyone()).await?;
    tx.delete(&it).await
}

fn albums() -> App {
    App::new("pictured", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("albums")
                .resource::<Album>()
                .part::<Sheet>()
                .routes([
                    post("/api/albums", SIGNED_IN, make).refuses(roka::files::ATTACHING),
                    post("/api/albums/two", SIGNED_IN, two).refuses(roka::files::ATTACHING),
                    put("/api/albums/{id}", SIGNED_IN, change).refuses(roka::files::ATTACHING),
                    delete("/api/albums/{id}", SIGNED_IN, remove),
                ]),
        )
}

async fn picture(who: &Client) -> String {
    let sent = who
        .upload("a.png", crate::picture::PIXEL.to_vec())
        .await
        .ok();
    sent["id"].as_str().unwrap().to_owned()
}

/// Whose these are now: the id of the record, or nothing.
async fn whose(app: &TestApp, files: &[&String]) -> Vec<String> {
    let ids: Vec<uuid::Uuid> = files.iter().map(|id| id.parse().unwrap()).collect();
    app.sql(
        "SELECT coalesce(kind || ' ' || record_id, '') FROM roka_files.file JOIN unnest($1::uuid[]) WITH ORDINALITY AS t (id, nth) USING (id) ORDER BY nth",
        &[&ids],
    )
    .await
}

#[tokio::test]
async fn a_file_is_the_record_s_while_a_field_names_it() {
    let app = TestApp::start(albums(), &[]).await;
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    let (cover, back, scan, other) = (
        picture(&ann).await,
        picture(&ann).await,
        picture(&ann).await,
        picture(&bob).await,
    );
    let body = json!({"cover_id": cover, "back_id": back, "like_id": null, "pages": [scan, null]});
    let made = ann.post("/api/albums", body).await.ok();
    let (its, at) = (
        format!("album {}", made["id"].as_str().unwrap()),
        format!("/api/albums/{}", made["id"].as_str().unwrap()),
    );
    let all = [&cover, &back, &scan, &other];
    assert_eq!(whose(&app, &all).await, [&its, &its, &its, ""]);

    // Somebody else saves it: what it has stays, wherever in it that stands now, and only his own comes to it.
    let body = json!({"cover_id": back, "back_id": other, "like_id": null, "pages": [null, scan]});
    bob.put(&at, body).await.ok();
    assert_eq!(whose(&app, &all).await, ["", &its, &its, &its]);
    let body = json!({"cover_id": cover, "back_id": other, "like_id": null});
    let no = bob.put(&at, body.clone()).await;
    assert_eq!(no.body["faults"][0]["field"], "cover_id", "{}", no.body);
    no.refused(422, "file_unknown");
    ann.put(&at, body).await.ok();
    assert_eq!(whose(&app, &all).await, [&its, "", "", &its]);

    // Another only names it.
    let like = json!({"cover_id": null, "back_id": null, "like_id": cover});
    let like = ann.post("/api/albums", like).await.ok();
    let like = format!("/api/albums/{}", like["id"].as_str().unwrap());
    assert_eq!(whose(&app, &[&cover]).await, [its.as_str()]);
    ann.delete(&like).await.ok();
    assert_eq!(whose(&app, &[&cover]).await, [its.as_str()]);
    // They lie in the bin with it.
    ann.delete(&at).await.ok();
    assert_eq!(whose(&app, &all).await, [&its, "", "", &its]);
    let held = "SELECT count(*) FROM roka.bin WHERE kind = 'album'";
    assert_eq!(app.sql::<i64>(held, &[]).await, [2]);
}

#[tokio::test]
async fn a_file_is_of_one_record_and_of_a_type_the_field_takes() {
    let app = TestApp::start(albums(), &[]).await;
    let ann = app.person("ann").await;
    let paper = ann.upload("a.pdf", b"%PDF-1.4\n%%EOF\n".to_vec()).await;
    let paper = paper.ok()["id"].as_str().unwrap().to_owned();
    let cover = picture(&ann).await;
    for (body, field) in [
        (
            json!({"cover_id": paper, "back_id": null, "like_id": null}),
            "cover_id",
        ),
        (
            json!({"cover_id": null, "back_id": null, "like_id": null, "pages": [paper]}),
            "scan_id",
        ),
    ] {
        let no = ann.post("/api/albums", body).await;
        assert_eq!(no.body["faults"][0]["field"], field, "{}", no.body);
        no.refused(422, "file_type_not_allowed");
    }
    let body = json!({"cover_id": cover, "back_id": null, "like_id": null});
    let no = ann.post("/api/albums/two", body).await;
    no.refused(422, "file_unknown");
    assert_eq!(whose(&app, &[&cover, &paper]).await, ["", ""]);
    // Where no type is said, it takes all the system does.
    let body = json!({"cover_id": null, "back_id": paper, "like_id": null});
    ann.post("/api/albums", body).await.ok();
    assert_ne!(whose(&app, &[&paper]).await, [""]);
}

#[tokio::test]
async fn a_picture_of_somebody_goes_with_him() {
    let app = TestApp::start(albums(), &[]).await;
    let ann = app.person("ann").await;
    let (cover, back) = (picture(&ann).await, picture(&ann).await);
    let body = json!({"cover_id": cover, "back_id": back, "like_id": null});
    ann.post("/api/albums", body).await.ok();
    ann.post("/api/me/close", json!({})).await.ok();
    let whose = whose(&app, &[&cover, &back]).await;
    assert_eq!(whose[0], "");
    assert!(whose[1].starts_with("album "), "{whose:?}");
    let named: Vec<Option<uuid::Uuid>> = app.sql("SELECT cover_id FROM through.album", &[]).await;
    assert_eq!(named, [None]);
}

#[tokio::test]
async fn a_pdf_may_stand_in_a_page_of_ours_and_nothing_else_may() {
    let app = TestApp::start(albums(), &[]).await;
    let ann = app.person("ann").await;
    let paper = ann.upload("a.pdf", b"%PDF-1.4\n%%EOF\n".to_vec()).await;
    let paper = paper.ok()["id"].as_str().unwrap().to_owned();
    let cover = picture(&ann).await;
    for (file, options, ancestors) in [
        (paper, "SAMEORIGIN", "frame-ancestors 'self'"),
        (cover, "DENY", "frame-ancestors 'none'"),
    ] {
        let answer = ann.get(&format!("/api/files/{file}")).await;
        assert_eq!(
            (answer.status, &answer.headers["x-frame-options"]),
            (200, &options.parse().unwrap())
        );
        let policy = answer.headers["content-security-policy"].to_str().unwrap();
        assert!(policy.contains(ancestors), "{policy}");
        // A browser that has it asks whether it is still the same, and puts the headers of that answer over those it has.
        let has = answer.headers["etag"].to_str().unwrap();
        let ann = ann.copied().with_header("if-none-match", has);
        let same = ann.get(&format!("/api/files/{file}")).await;
        assert_eq!(same.status, 304);
        for name in ["x-frame-options", "content-security-policy"] {
            assert_eq!(same.headers.get(name), None, "{name}");
        }
    }
}
