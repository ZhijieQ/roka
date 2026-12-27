//! Every test that goes through the public face of Roka, as one program: the crates, and the two examples as their users see
//! them. Tests that need what is private to a crate stay in it. One program links its dependencies once, where a program for each
//! file would link them again and again; nextest still runs each test by itself and picks them by name (`shop::`, `guard::`).

// What makes the features of the libraries the same for every build; nothing of it is called.
use roka_hack as _;

mod along;
mod apart;
mod batches;
mod beside;
mod brokers;
mod by_which;
mod changes;
mod clock;
mod clocks;
mod cold;
mod database;
mod deadlines;
mod defaults;
mod described;
mod develop;
mod doing;
mod doors;
mod each;
mod elsewhere;
mod exported;
mod feeds;
mod forms;
mod given_up;
mod glances;
mod gone;
mod guard;
mod guests;
mod handed;
mod heard;
mod kept;
mod keys;
mod labels;
mod left;
mod load;
mod looks;
mod made;
mod meant;
mod meets;
mod moved;
mod named;
mod nobody;
mod numbered;
mod opened;
mod ordered;
mod own;
mod partners;
mod passkeys;
mod paused;
mod people;
mod pictured;
mod programs;
mod queue;
mod readings;
mod reminded;
mod sealed;
mod seeds;
mod sent;
mod shop;
mod sights;
mod stand_in;
mod steps;
mod tables;
mod telling;
mod texts;
mod through;
mod tokens;
mod told;
mod tried;
mod views;
mod viruses;
mod vouched;
mod waiting;
mod warm;
mod ways_in;
mod weighed;
mod whenever;
mod which;
mod work_days;
mod wrong;

/// What is said where a system would begin that does not fit together; nothing where it does begin.
async fn said_of(begins: impl Future<Output = anyhow::Result<()>> + Send + 'static) -> String {
    match tokio::spawn(begins).await {
        Ok(began) => began.map_or_else(|no| format!("{no:#}"), |()| String::new()),
        Err(broke) => {
            let said = broke.into_panic();
            let whole = said.downcast_ref::<String>().cloned();
            whole.unwrap_or_else(|| {
                said.downcast_ref::<&str>()
                    .copied()
                    .unwrap_or("")
                    .to_owned()
            })
        }
    }
}

/// None of these systems begins, each for what is said of it. No database is asked for that.
async fn none_begins<const N: usize>(all: [(roka::prelude::App, &str); N]) {
    for (app, why) in all {
        let said = said_of(async { roka::Program::described(app).await.map(drop) }).await;
        assert!(said.contains(why), "not {why:?}, but {said:?}");
    }
}

/// The same of what is looked at once there is a database: the records beside their tables, and what their rules ask.
async fn none_begins_with_a_database<const N: usize>(all: [(roka::prelude::App, &str); N]) {
    for (app, why) in all {
        let begins = async {
            drop(roka_testing::TestApp::start(app, &[]).await);
            Ok(())
        };
        let said = said_of(begins).await;
        assert!(said.contains(why), "not {why:?}, but {said:?}");
    }
}
