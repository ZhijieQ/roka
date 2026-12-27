//! A place proves itself: all that is ever asked of one is done once, a line for each, and what was put there goes again.

use std::time::Duration;

use anyhow::{Context, anyhow, ensure};
use bytes::Bytes;
use futures_util::{TryStreamExt, stream};
use reqwest::{Method, header};

use crate::{
    Coming, Place, answers,
    place::{PART, Store},
};

type Result<T> = anyhow::Result<T>;

const SMALL: usize = 5;
const IN_PARTS: usize = PART + 5;

fn made(size: usize) -> Vec<u8> {
    (0..size).map(|n| (n % 251) as u8).collect()
}

struct Walk<S> {
    say: S,
    failed: usize,
    all: usize,
}

impl<S: FnMut(&str)> Walk<S> {
    fn step(&mut self, what: &str, went: Result<()>) {
        self.all += 1;
        match went {
            Ok(()) => (self.say)(&format!("ok   {what}")),
            Err(error) => {
                self.failed += 1;
                (self.say)(&format!("--   {what}: {error:#}"));
            }
        }
    }
}

impl Place {
    /// Does all that is asked of a place, and says of each whether it went well: `ok`, or `--` and what to change. `site` is where the
    /// pages of the system are (`https://shop.example.com`): where browsers put parts into the bucket themselves
    /// ([`Self::reached_by_browsers_at`]), one there has to be let. An error: something did not go well.
    pub async fn prove(&self, site: Option<&str>, say: impl FnMut(&str)) -> Result<()> {
        let mut walk = Walk {
            say,
            failed: 0,
            all: 0,
        };
        let there = self.look().await;
        let answers = there.is_ok();
        walk.step(&format!("it answers: {}", self.called()), there);
        ensure!(answers, "nothing else was tried");
        let begins = format!("try-{}", uuid::Uuid::new_v4());
        self.walk(&begins, site, &mut walk).await;
        let left = self.cleared(&begins).await;
        walk.step("all that was put there is gone again", left);
        ensure!(
            walk.failed == 0,
            "{} of {} did not go well",
            walk.failed,
            walk.all
        );
        Ok(())
    }

    async fn walk(&self, begins: &str, site: Option<&str>, walk: &mut Walk<impl FnMut(&str)>) {
        let name = |what: &str| format!("{begins}-{what}");
        let (small, large, copy) = (name("small"), name("large"), name("copy"));
        let put = async |name: &str, size| {
            let coming = crate::whole(made(size));
            self.put(name, coming).await
        };
        walk.step("a small file is put", put(&small, SMALL).await);
        walk.step("a large one is put in parts", put(&large, IN_PARTS).await);
        walk.step(
            "it is copied, and the copy is whole",
            async {
                self.copy(&large, &copy).await?;
                same(self.get(&copy).await?, &made(IN_PARTS)).await
            }
            .await,
        );
        walk.step(
            "a part of one is read",
            async {
                let part = self.get_part(&large, 1000, 1999).await?;
                same(part, &made(IN_PARTS)[1000..2000]).await
            }
            .await,
        );
        walk.step(
            "the names are listed, one at a time",
            async {
                let mut there = self.listed(begins, Some(1)).await?;
                there.sort();
                let whole = IN_PARTS as u64;
                let expected = [
                    (copy.clone(), whole),
                    (large, whole),
                    (small.clone(), SMALL as u64),
                ];
                ensure!(
                    there == expected,
                    "not all that was put there is listed: {there:?}"
                );
                Ok(())
            }
            .await,
        );
        walk.step(
            "parts are put one by one, said to be there, and put together",
            self.in_parts(&name("parts")).await,
        );
        if let Self::Store(store) = self {
            let never = name("never");
            walk.step(
                "an upload in parts is given up",
                async {
                    let upload = store.begin(&never).await?;
                    store.give_up(&never, &upload).await
                }
                .await,
            );
            if let Some(browsers) = self.put_to_by_browsers() {
                walk.step(
                    &format!("a browser puts parts there itself, at {browsers}"),
                    self.by_browser(store, &name("sent"), site).await,
                );
            }
        }
        walk.step(
            "one is removed, and is not there any more",
            async {
                self.remove(&small).await?;
                self.remove(&small).await.context("a second time")?;
                ensure!(self.get(&small).await.is_err(), "it is still there");
                Ok(())
            }
            .await,
        );
    }

    async fn in_parts(&self, name: &str) -> Result<()> {
        let all = made(IN_PARTS);
        let upload = self.begin(name).await?;
        let upload = upload.as_deref();
        let done = async {
            self.ready(name).await?;
            for (number, part) in [(2, &all[PART..]), (1, &all[..PART])] {
                let part = stream::iter([Ok(Bytes::copy_from_slice(part))]);
                self.put_part(name, upload, number, part).await?;
            }
            let there = self.parts(name, upload).await?.unwrap_or_default();
            let are: Vec<_> = there.iter().map(|one| (one.number, one.size)).collect();
            ensure!(
                are == [(1, PART as u64), (2, SMALL as u64)],
                "it says that others are there: {are:?}"
            );
            self.join(name, upload, there).await?;
            same(self.get(name).await?, &all).await
        };
        let done = done.await;
        if done.is_err() {
            self.let_parts_go(name, upload).await?;
        }
        done
    }

    /// As a page does it: it asks whether it may, puts a part, and reads the answer.
    async fn by_browser(&self, store: &Store, name: &str, site: Option<&str>) -> Result<()> {
        let site = site.context("where the pages are is not said: set APP_PUBLIC_URL")?;
        let upload = store.begin(name).await?;
        let done = async {
            let to = self
                .part_by_browser(name, &upload, 1, Duration::from_mins(1))
                .context("it has no address of its own")?;
            for how in [Method::OPTIONS, Method::PUT] {
                let mut asks = store.http.request(how.clone(), to.clone());
                asks = asks.header(header::ORIGIN, site);
                asks = if how == Method::PUT {
                    asks.body(made(SMALL))
                } else {
                    asks.header(header::ACCESS_CONTROL_REQUEST_METHOD, "PUT")
                };
                let got = asks.send().await.map_err(|e| anyhow!(e.without_url()))?;
                let (status, headers) = (got.status(), got.headers().clone());
                let said = got.text().await.unwrap_or_default();
                let allowed = headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN);
                let allowed = allowed.and_then(|one| one.to_str().ok());
                if how == Method::PUT {
                    ensure!(
                        status.is_success(),
                        answers::refused(&store.of, &how, status, &headers, &said)
                    );
                }
                ensure!(
                    status.is_success() && allowed.is_some_and(|one| one == "*" || one == site),
                    "let the bucket's CORS rules allow PUT from {site}"
                );
            }
            let there = self.parts(name, Some(&upload)).await?.unwrap_or_default();
            ensure!(there.len() == 1, "what was put there is not in this bucket");
            Ok(())
        };
        let done = done.await;
        store.give_up(name, &upload).await?;
        done
    }

    async fn cleared(&self, begins: &str) -> Result<()> {
        let mut left = Vec::new();
        for (name, _) in self.list(begins).await.with_context(|| {
            format!("what is there cannot be listed; remove what begins with {begins}")
        })? {
            if let Err(error) = self.remove(&name).await {
                left.push(format!("{name} ({error:#})"));
            }
        }
        ensure!(
            left.is_empty(),
            "remove these yourself: {}",
            left.join(", ")
        );
        Ok(())
    }
}

async fn same(coming: Coming, expected: &[u8]) -> Result<()> {
    let got: Vec<Bytes> = coming.try_collect().await?;
    ensure!(
        got.concat() == expected,
        "what was read is not what was put"
    );
    Ok(())
}
