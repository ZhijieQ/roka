//! Files go from one place to another while people send more.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{collections::BTreeMap, path::Path};

use roka::files::{
    Place, beside,
    moving::{self, Cleared, Copied, Known},
};
use roka_testing::{Client, PASSWORD, TestApp};

use crate::{picture::PIXEL, shop::shop};

struct Moves {
    app: TestApp,
    db: roka_database::Client,
    who: Client,
    far: tempfile::TempDir,
}

async fn alone(app: &TestApp) -> roka_database::Client {
    let set = app.settings().iter();
    let mut at = set.filter(|(name, _)| name == "APP_DATABASE_URL");
    roka_database::single(&at.next_back().unwrap().1)
        .await
        .unwrap()
}

impl Moves {
    async fn begin() -> Self {
        let app = shop().await;
        Self {
            db: alone(&app).await,
            who: app.sign_up("ann@example.com").await,
            app,
            far: tempfile::tempdir().unwrap(),
        }
    }
    async fn sends(&self) -> String {
        let sent = self.who.upload("a.png", PIXEL.to_vec()).await.ok();
        sent["id"].as_str().unwrap().to_owned()
    }
    fn here(&self) -> Place {
        Place::open(self.app.files().to_str().unwrap()).unwrap()
    }
    fn there(&self) -> Place {
        Place::open(self.far.path().to_str().unwrap()).unwrap()
    }
    async fn known(&self) -> Known {
        let all = beside::kept(&self.db).await.unwrap().into_iter();
        all.map(|one| (one.id.to_string(), one.size)).collect()
    }
    async fn copy(&self, from: &Place, to: &Place, back: bool) -> anyhow::Result<Copied> {
        // Each run is a program of its own.
        let db = alone(&self.app).await;
        moving::copy(&db, (from, to), back, &self.known().await, |_| ()).await
    }
    async fn clear(&self, was: &Place, now: &Place, really: bool) -> anyhow::Result<Cleared> {
        let db = alone(&self.app).await;
        moving::clear(&db, (was, now), &self.known().await, really, |_| ()).await
    }
}

fn in_it(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let all = std::fs::read_dir(folder).unwrap().map(Result::unwrap);
    all.filter(|one| one.file_type().unwrap().is_file() && one.file_name() != "roka-moved")
        .map(|one| {
            let name = one.file_name().into_string().unwrap();
            (name, std::fs::read(one.path()).unwrap())
        })
        .collect()
}

#[tokio::test]
async fn a_run_goes_on_where_the_one_before_it_stopped() {
    let moves = Moves::begin().await;
    let (here, there) = (moves.here(), moves.there());
    let (at, far) = (moves.app.files(), moves.far.path());
    let (first, second, third) = (
        moves.sends().await,
        moves.sends().await,
        moves.sends().await,
    );
    let all = in_it(&at);
    let went = moves.copy(&here, &there, false).await.unwrap();
    assert_eq!((went.there, went.now), (6, 6));
    assert_eq!(in_it(far), all);
    let went = moves.copy(&here, &there, false).await.unwrap();
    assert_eq!((went.there, went.now), (6, 0));

    // Broken off after one was there and before it was noted; another went, one is spoiled there, one was written anew here, one came.
    let sql = "DELETE FROM roka_files.moved WHERE name = $1";
    moves.db.execute(sql, &[&first]).await.unwrap();
    let gone = format!("/api/files/{second}");
    moves.who.delete(&gone).await.ok();
    std::fs::write(far.join(&third), b"half").unwrap();
    std::fs::write(at.join("pack-1"), b"as it was").unwrap();
    moves.copy(&here, &there, false).await.unwrap();
    assert_eq!(in_it(far), in_it(&at));
    std::fs::write(at.join("pack-1"), b"as it is!").unwrap();
    moves.sends().await;
    let went = moves.copy(&here, &there, false).await.unwrap();
    assert_eq!(went.now, 3);
    assert_eq!(in_it(far), in_it(&at));
    assert_eq!(went.lost, Vec::<String>::new());

    // One that is nowhere is told of.
    std::fs::remove_file(at.join(&third)).unwrap();
    std::fs::remove_file(far.join(&third)).unwrap();
    let went = moves.copy(&here, &there, false).await.unwrap();
    assert_eq!(went.lost, [third]);
}

/// What is missing or cut off where it came from is no reason to take the copy away: it may be the only one.
#[tokio::test]
async fn a_first_place_that_loses_some_takes_none_from_the_other() {
    let moves = Moves::begin().await;
    let (here, there) = (moves.here(), moves.there());
    let (at, far) = (moves.app.files(), moves.far.path());
    let (lost, cut) = (moves.sends().await, moves.sends().await);
    moves.sends().await;
    std::fs::write(at.join("pack-1"), b"packed").unwrap();
    moves.copy(&here, &there, false).await.unwrap();
    let before = in_it(far);
    for name in [&lost, &format!("{lost}.small"), "pack-1"] {
        std::fs::remove_file(at.join(name)).unwrap();
    }
    std::fs::write(at.join(&cut), b"cut").unwrap();
    let went = moves.copy(&here, &there, false).await.unwrap();
    assert_eq!((went.lost.len(), went.left), (0, 1));
    assert_eq!(in_it(far), before);

    // What the system knows nothing of and is only in the first place stays when that is cleared.
    std::fs::write(at.join("pack-1"), b"packed").unwrap();
    std::fs::remove_file(far.join("pack-1")).unwrap();
    let went = moves.clear(&here, &there, true).await.unwrap();
    assert_eq!(went.others, 1);
    assert_eq!(in_it(&at).into_keys().collect::<Vec<_>>(), ["pack-1"]);
}

/// Another disk, or none, where all of it was.
#[tokio::test]
async fn a_first_place_that_is_empty_all_at_once_stops_it() {
    let moves = Moves::begin().await;
    let (here, there) = (moves.here(), moves.there());
    let (at, far) = (moves.app.files(), moves.far.path());
    moves.sends().await;
    moves.copy(&here, &there, false).await.unwrap();
    let before = in_it(far);
    std::fs::remove_dir_all(&at).unwrap();
    std::fs::create_dir(&at).unwrap();
    let no = moves.copy(&here, &there, false).await;
    assert!(no.unwrap_err().to_string().contains("is its disk there"));
    assert_eq!(in_it(far), before);
}

#[tokio::test]
async fn what_is_in_another_place_already_is_not_written_over() {
    let moves = Moves::begin().await;
    moves.sends().await;
    std::fs::write(moves.far.path().join("somebody's"), b"else").unwrap();
    let no = moves.copy(&moves.here(), &moves.there(), false).await;
    assert!(no.unwrap_err().to_string().contains("is not empty"));
    let no = moves.copy(&moves.here(), &moves.here(), false).await;
    assert!(no.unwrap_err().to_string().contains("where they are"));
}

#[tokio::test]
async fn nothing_goes_from_the_first_place_unless_all_is_in_the_other() {
    let moves = Moves::begin().await;
    let (here, there) = (moves.here(), moves.there());
    let one = moves.sends().await;
    let no = moves.clear(&here, &there, true).await;
    assert!(no.unwrap_err().to_string().contains("nothing says"));
    moves.copy(&here, &there, false).await.unwrap();
    let whole = std::fs::read(moves.far.path().join(&one)).unwrap();
    std::fs::remove_file(moves.far.path().join(&one)).unwrap();
    let no = moves.clear(&here, &there, true).await;
    assert!(
        no.unwrap_err()
            .to_string()
            .contains("nothing is taken away")
    );
    std::fs::write(moves.far.path().join(&one), whole).unwrap();
    std::fs::write(moves.app.files().join("not ours"), b"stays").unwrap();
    let would = moves.clear(&here, &there, false).await.unwrap();
    assert_eq!((would.files, would.others), (2, 1));
    assert_eq!(in_it(&moves.app.files()).len(), 3);
    assert_eq!(moves.clear(&here, &there, true).await.unwrap(), would);
    assert_eq!(
        in_it(&moves.app.files()).into_keys().collect::<Vec<_>>(),
        ["not ours"]
    );
    assert_eq!(in_it(moves.far.path()).len(), 2);
}

/// Until the first place is cleared, what goes, goes there too, and what is not found is read from there.
#[tokio::test]
async fn the_first_place_is_heeded_until_it_is_cleared() {
    let moves = Moves::begin().await;
    let (goes, stays) = (moves.sends().await, moves.sends().await);
    moves
        .copy(&moves.here(), &moves.there(), false)
        .await
        .unwrap();
    let (at, far) = (moves.app.files(), moves.far.path().to_owned());
    let set = [
        ("APP_FILES", far.to_str().unwrap()),
        ("APP_FILES_WAS", at.to_str().unwrap()),
    ];
    let app = moves.app.again(shop::app(), &set).await;
    let ann = app.anyone().signed_in("ann@example.com", PASSWORD).await;
    ann.delete(&format!("/api/files/{goes}")).await.ok();
    assert!(!in_it(&far).contains_key(&goes));
    assert!(!in_it(&at).contains_key(&goes));
    std::fs::remove_file(far.join(&stays)).unwrap();
    assert_eq!(ann.get(&format!("/api/files/{stays}")).await.status, 200);
    let mut said = Vec::new();
    let check = app.program.check(|line| said.push(line.to_owned()));
    check.await.unwrap();
    assert!(
        said.iter()
            .any(|line| line.contains("files clear APP_FILES")),
        "{said:?}"
    );

    // Back again: what was there is looked at, and only what came since is written.
    std::fs::write(far.join(&stays), std::fs::read(at.join(&stays)).unwrap()).unwrap();
    let sent = ann.upload("b.png", PIXEL.to_vec()).await.ok();
    let new = sent["id"].as_str().unwrap().to_owned();
    assert!(!in_it(&at).contains_key(&new));
    moves
        .copy(&moves.there(), &moves.here(), true)
        .await
        .unwrap();
    assert_eq!(in_it(&at), in_it(&far));
}
