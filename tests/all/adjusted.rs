#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use roka::{SettingChanged, prelude::*};
use roka_testing::TestApp;

const OFFICE: Place = Place::new("office");
const NORTH: &str =
    "/api/settings/papers.most?place_kind=office&place_id=00000000-0000-0000-0000-000000000001";
const ALL: &str = "/api/settings/papers.most";
static MOST: Setting<i32> = Setting::new("papers.most", "Most papers in one go", || 10).least(1);
static OTHER: Setting<bool> = Setting::new("papers.other", "Something else", || false);

#[tokio::test]
async fn a_changed_setting_is_told_with_what_it_was() {
    let (heard, refuses) = (
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(AtomicBool::new(false)),
    );
    let (hears, no) = (heard.clone(), refuses.clone());
    let papers = Module::new("papers")
        .place(OFFICE)
        .setting(&MOST)
        .setting(&OTHER)
        .hears(move |tx: Tx, it: Arc<SettingChanged>| {
            let (hears, no) = (hears.clone(), no.clone());
            async move {
                check(!no.load(Ordering::Relaxed), "not_now")?;
                let whose = it.at.map_or("all", |at| at.place.name);
                let Some((was, is)) = it.of(&MOST)? else {
                    hears
                        .lock()
                        .unwrap()
                        .push(format!("{} for {whose}", it.name));
                    return Ok(());
                };
                assert_eq!(tx.setting(&MOST, it.at).await?, is, "it counts already");
                hears
                    .lock()
                    .unwrap()
                    .push(format!("{whose}: {was} -> {is}"));
                Ok(())
            }
        })
        .refuses(&["not_now"]);
    let app = TestApp::start(App::new("papers", "0.1.0").module(papers), &[]).await;
    let boss = app.admin().await;
    let said = || std::mem::take(&mut *heard.lock().unwrap());
    boss.put(ALL, json!({"value": 20})).await.ok();
    assert_eq!(said(), ["all: 10 -> 20"]);
    boss.put(NORTH, json!({"value": 5})).await.ok();
    assert_eq!(
        said(),
        ["office: 20 -> 5"],
        "what counted there was that of all"
    );
    boss.put(ALL, json!({"value": 20})).await.ok();
    assert_eq!(said(), [""; 0], "it is as it was");
    boss.delete(NORTH).await.ok();
    assert_eq!(said(), ["office: 5 -> 20"]);
    boss.put("/api/settings/papers.other", json!({"value": true}))
        .await
        .ok();
    assert_eq!(said(), ["papers.other for all"]);
    refuses.store(true, Ordering::Relaxed);
    boss.put(ALL, json!({"value": 30}))
        .await
        .refused(422, "not_now");
    let changes = boss.get("/api/settings/papers.most/changes").await.ok();
    assert_eq!(changes["data"][0]["became"], json!([]), "{changes}");
    refuses.store(false, Ordering::Relaxed);
    boss.delete(ALL).await.ok();
    assert_eq!(said(), ["all: 20 -> 10"]);
}
