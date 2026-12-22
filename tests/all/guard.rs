//! On a clock the tests move: nothing waits for real.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{sync::Arc, time::Duration};

use roka_guard::{Breaker, Busy, Gate, What};
use tokio::{
    sync::mpsc,
    task::yield_now,
    time::{Instant, advance, sleep},
};

const MS: Duration = Duration::from_millis(1);

/// Enters and tells its name when it is in, keeping the place for `work`.
fn come(
    gate: &Arc<Gate>,
    what: What,
    name: u32,
    work: Duration,
    told: &mpsc::UnboundedSender<(u32, bool)>,
) {
    let (gate, told) = (gate.clone(), told.clone());
    tokio::spawn(async move {
        let pass = gate.enter(what).await;
        told.send((name, pass.is_ok())).unwrap();
        sleep(work).await;
        drop(pass);
    });
}

#[tokio::test(start_paused = true)]
async fn a_burst_waits_in_turn_and_all_of_it_gets_in() {
    let gate = Gate::new(1, 100 * MS);
    let (told, mut heard) = mpsc::unbounded_channel();
    for name in 0..5 {
        come(&gate, What::Look, name, 10 * MS, &told);
        yield_now().await;
    }
    for name in 0..5 {
        assert_eq!(heard.recv().await, Some((name, true)));
    }
}

#[tokio::test(start_paused = true)]
async fn who_acts_goes_before_who_looks() {
    let gate = Gate::new(1, 100 * MS);
    let (told, mut heard) = mpsc::unbounded_channel();
    for (name, what) in [(0, What::Look), (1, What::Look), (2, What::Act)] {
        come(&gate, what, name, 10 * MS, &told);
        yield_now().await;
    }
    let order: Vec<u32> = [heard.recv().await, heard.recv().await, heard.recv().await]
        .into_iter()
        .map(|x| x.unwrap().0)
        .collect();
    assert_eq!(order, [0, 2, 1]);
}

/// Twice as much as can be done, for ten seconds: those let in have hardly waited, the others hear so at once, and no
/// place stands idle.
#[tokio::test(start_paused = true)]
async fn with_too_much_nobody_waits_long_for_a_yes_or_a_no() {
    let gate = Gate::new(10, 100 * MS);
    let (told, mut heard) = mpsc::unbounded_channel();
    let begun = Instant::now();
    // Two come every millisecond, one can be done.
    for n in 0..20_000 {
        let (gate, told) = (gate.clone(), told.clone());
        tokio::spawn(async move {
            let came = Instant::now();
            let pass = gate.enter(What::Look).await;
            told.send((came - begun, pass.is_ok(), came.elapsed()))
                .unwrap();
            if pass.is_ok() {
                sleep(10 * MS).await;
            }
        });
        if n % 2 == 1 {
            sleep(MS).await;
        }
    }
    drop(told);
    let (mut yes, mut no, mut all_yes) = (Vec::new(), Vec::new(), 0);
    while let Some((came, let_in, waited)) = heard.recv().await {
        all_yes += u32::from(let_in);
        if came > Duration::from_secs(1) {
            if let_in { &mut yes } else { &mut no }.push(waited);
        }
    }
    for (what, waits) in [("yes", &mut yes), ("no", &mut no)] {
        waits.sort();
        let half = waits[waits.len() / 2];
        assert!(
            half <= 6 * MS,
            "half of those told {what} waited {half:?} or more"
        );
    }
    assert!(
        all_yes > 8500,
        "{all_yes} let in of about 10000 that could be"
    );
}

#[tokio::test(start_paused = true)]
async fn who_goes_away_leaves_the_line_and_loses_no_place() {
    let gate = Gate::new(1, 100 * MS);
    let pass = gate.enter(What::Look).await.unwrap();
    let waits = tokio::spawn({
        let gate = gate.clone();
        async move { gate.enter(What::Look).await.map(drop) }
    });
    yield_now().await;
    assert_eq!(gate.waiting(), 1);
    waits.abort();
    let _ = waits.await;
    assert_eq!(gate.waiting(), 0);
    drop(pass);
    let pass = gate.enter(What::Look).await.unwrap();
    // Nobody leaves: he is told so when his patience is over.
    let begun = Instant::now();
    assert_eq!(gate.enter(What::Act).await.map(drop), Err(Busy));
    assert_eq!(begun.elapsed().as_millis() / 10, 10);
    drop(pass);
    drop(gate.enter(What::Look).await.unwrap());
}

/// However they come, go and give up, every place is there at the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_place_is_lost_among_many() {
    let gate = Gate::new(3, MS);
    let all: Vec<_> = (0..20_000_u32)
        .map(|i| {
            let gate = gate.clone();
            tokio::spawn(async move {
                let what = if i % 2 == 0 { What::Act } else { What::Look };
                if i % 3 == 0 {
                    let brief = Duration::from_micros(u64::from(i % 2000));
                    let _ = tokio::time::timeout(brief, gate.enter(what)).await;
                } else if let Ok(pass) = gate.enter(what).await {
                    yield_now().await;
                    drop(pass);
                }
            })
        })
        .collect();
    for one in all {
        one.await.unwrap();
    }
    assert_eq!(gate.waiting(), 0);
    let places = [
        gate.enter(What::Look).await,
        gate.enter(What::Look).await,
        gate.enter(What::Look).await,
    ];
    assert!(places.iter().all(Result::is_ok));
    assert_eq!(gate.enter(What::Look).await.map(drop), Err(Busy));
}

#[tokio::test(start_paused = true)]
async fn a_side_that_is_down_is_tried_less_and_less_and_is_back_soon() {
    let side = Breaker::default();
    let mut made = 0;
    for _ in 0..3000 {
        if side.allow() {
            made += 1;
            side.done(false);
        }
        advance(100 * MS).await;
    }
    assert!(
        (15..40).contains(&made),
        "{made} calls in five minutes of being down"
    );
    let back = Instant::now();
    let mut row = 0;
    while row < 10 {
        if side.allow() {
            side.done(true);
            row += 1;
        } else {
            row = 0;
        }
        advance(100 * MS).await;
    }
    assert!(
        back.elapsed() < Duration::from_secs(18),
        "back after {:?}",
        back.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_fault_now_and_then_shuts_nothing() {
    let side = Breaker::default();
    for i in 0..10_000 {
        assert!(side.allow(), "call {i}");
        side.done(i % 3 != 0);
        advance(10 * MS).await;
    }
    // Five that fail in one moment are one fault, not five.
    for _ in 0..5 {
        side.done(false);
    }
    assert!(side.allow());
}

#[tokio::test(start_paused = true)]
async fn while_shut_one_at_a_time_tries() {
    let side = Breaker::default();
    for _ in 0..6 {
        side.done(false);
        advance(Duration::from_secs(1)).await;
    }
    advance(Duration::from_secs(30)).await;
    assert!(side.allow());
    assert!(!side.allow());
}
