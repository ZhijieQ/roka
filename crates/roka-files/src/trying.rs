//! A place proves itself: all that is ever asked of one is done once, a line for each, and what was put there goes again.

use std::time::Duration;

use anyhow::{Context, anyhow, ensure};
use bytes::Bytes;
use futures_util::TryStreamExt;
use reqwest::{Method, header};
use rusty_s3::{
    S3Action,
    actions::{AbortMultipartUpload, CreateMultipartUpload},
};

use crate::{
    Coming, Place, answers,
    place::{GOOD, PART, Store},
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
    /// pages of the system are (`https://shop.example.com`): whether a browser there may put files into the bucket itself. An error:
    /// something did not go well.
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
        if let Self::Store(store) = self {
            walk.step(
                "an upload in parts is given up",
                store.given_up(&name("never")).await,
            );
            let sent = name("sent");
            walk.step(
                "a file is put by an address made for a browser",
                async {
                    self.sent_by_browser(store, &sent).await?;
                    same(self.get(&sent).await?, &made(SMALL)).await
                }
                .await,
            );
            if let Some(site) = site {
                match self.lets_browser(store, &sent, site).await {
                    Ok(()) => (walk.say)(&format!(
                        "ok   a browser at {site} may put files here itself"
                    )),
                    Err(why) => (walk.say)(&format!(
                        "--   a browser at {site} may not put files here itself, which only sending straight to the bucket needs: {why:#}"
                    )),
                }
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

    async fn sent_by_browser(&self, store: &Store, name: &str) -> Result<()> {
        let to = self
            .put_by_sender(name, Duration::from_mins(1))
            .context("it has no address of its own")?;
        let put = store.http.put(to).body(made(SMALL));
        let put = put.header(header::CONTENT_TYPE, "application/pdf");
        let got = put.send().await.map_err(|e| anyhow!(e.without_url()))?;
        let (status, headers) = (got.status(), got.headers().clone());
        let said = got.text().await.unwrap_or_default();
        ensure!(
            status.is_success(),
            answers::refused(&store.of, &Method::PUT, status, &headers, &said)
        );
        Ok(())
    }

    async fn lets_browser(&self, store: &Store, name: &str, site: &str) -> Result<()> {
        let to = self
            .put_by_sender(name, Duration::from_mins(1))
            .context("it has no address of its own")?;
        let asks = store.http.request(Method::OPTIONS, to);
        let asks = asks
            .header(header::ORIGIN, site)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "PUT")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type");
        let got = asks.send().await.map_err(|e| anyhow!(e.without_url()))?;
        let allowed = got.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN);
        let allowed = allowed.and_then(|one| one.to_str().ok());
        ensure!(
            got.status().is_success() && allowed.is_some_and(|one| one == "*" || one == site),
            "let the bucket's CORS rules allow PUT from {site}, with every header"
        );
        Ok(())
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

impl Store {
    async fn given_up(&self, name: &str) -> Result<()> {
        let (at, keys) = (&self.of.at, Some(&self.of.keys));
        let begin = CreateMultipartUpload::new(at, keys, name).sign(GOOD);
        let begun = self.ask(Method::POST, &begin, None, 1).await?;
        let begun = begun.text().await.context("files: begin")?;
        let begun = CreateMultipartUpload::parse_response(&answers::as_amazon(&begun))
            .context("files: begin")?;
        let end = AbortMultipartUpload::new(at, keys, name, begun.upload_id()).sign(GOOD);
        self.ask(Method::DELETE, &end, None, 1).await.map(drop)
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
