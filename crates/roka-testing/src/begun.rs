use std::{os::unix::fs::MetadataExt, sync::Arc};

use jiff::Timestamp;
use roka::App;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{TestApp, begins, database_of, did, given, on_heap, places, system_of, usual};

impl TestApp {
    /// A system in which `does` was done: people came, a firm was set up. `does` is given the system `app` puts together on a new database,
    /// and gives it back with what the tests go by from there: ids, and who is signed in by his [`session`](crate::Client::session). It is
    /// done once for all tests of this program that ask for `name` with these settings, as long as the program is not built anew. Each has a
    /// copy of its own, by the clock as it stood; the mail that would have gone out is not there, and `does` leaves no files.
    pub async fn begun(
        name: &str,
        app: impl Fn() -> App,
        settings: &[(&str, &str)],
        does: impl AsyncFnOnce(Self) -> (Self, Value),
    ) -> (Self, Value) {
        begins();
        let program = std::env::current_exe().unwrap();
        let built = std::fs::metadata(&program).unwrap();
        let whose = format!(
            "begun {name} {settings:?} {} {}\n",
            did::is_kept(),
            program.display()
        );
        let of = app().tables().fingerprint(system_of(settings));
        let of = format!(
            "{whose}{} {} {}\n{of}",
            built.mtime(),
            built.mtime_nsec(),
            built.size()
        );
        let database = format!("roka_{}", hex::encode(&Sha256::digest(of)[..8]));
        let makes = || async {
            let begun = Self::start(app(), settings).await;
            let (begun, came_to) = does(begun).await;
            let left = begun.leave().await;
            let mut files = std::fs::read_dir(left.made.files()).unwrap();
            assert!(
                files.next().is_none(),
                "{name} leaves files, which the tests that begin with it would not have"
            );
            let clock = left
                .settings_given
                .iter()
                .rfind(|(name, _)| name == "APP_CLOCK");
            let last = roka_values::made(Timestamp::UNIX_EPOCH).to_string();
            let said = json!({"last": last, "clock": clock.unwrap().1, "admin": left.has_admin, "did": did::so_far(), "came_to": came_to});
            (left.made, said.to_string())
        };
        let (copy, said) = on_heap(|| database_of::once(&database, &whose, makes)).await;
        let mut said: Value = serde_json::from_str(&said).unwrap();
        did::again(serde_json::from_value(said["did"].take()).unwrap());
        let last: Uuid = said["last"].as_str().unwrap().parse().unwrap();
        while roka_values::made(Timestamp::UNIX_EPOCH) <= last {}
        let made = Arc::new(database_of::Made(copy));
        std::fs::create_dir_all(made.files()).unwrap();
        let mut all = places(&made);
        all.extend(usual());
        all.extend(given(settings));
        all.extend(given(&[("APP_CLOCK", said["clock"].as_str().unwrap())]));
        let has_admin = said["admin"] == true;
        let begun = on_heap(|| Self::on(app(), made, all, has_admin, Vec::new())).await;
        (begun, said["came_to"].take())
    }
}
