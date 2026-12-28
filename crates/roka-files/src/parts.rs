//! One file that comes in parts, each by itself and in any order, and is put together once all are there. A bucket keeps them as its
//! own upload in parts; in a folder each is a file of its own beside those that are whole.

use std::{
    fs as now,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, anyhow, bail};
use bytes::Bytes;
use futures_util::Stream;
use reqwest::Method;
use rusty_s3::{
    S3Action,
    actions::{AbortMultipartUpload, CreateMultipartUpload, ListParts, UploadPart},
};
use tokio::fs;
use url::Url;

use crate::{
    Place, answers,
    place::{COMING, GOOD, PART, Store, coming_in, part, written},
};

type Result<T> = anyhow::Result<T>;

/// More parts than this no store takes.
pub(crate) const MOST: u64 = 10_000;

/// A part that is kept.
#[derive(Clone, Debug)]
pub(crate) struct There {
    pub number: u16,
    pub size: u64,
    tag: String,
}

/// The bucket lets go of parts some day, and does not know those of another.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("files: the parts are not there any more")]
pub(crate) struct NoSuchUpload;

/// What comes now is too late: the parts are being put together.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("files: the parts are being put together")]
pub(crate) struct Joining;

fn parts_of(folder: &Path, name: &str) -> PathBuf {
    folder.join(COMING).join(name)
}
fn joining(folder: &Path, name: &str) -> PathBuf {
    folder.join(COMING).join(format!("{name}.joining"))
}

impl Place {
    /// What the bucket calls the parts that are to come; none of a folder.
    pub(crate) async fn begin(&self, name: &str) -> Result<Option<String>> {
        match self {
            Self::Folder(_) => Ok(None),
            Self::Store(store) => store.begin(name).await.map(Some),
        }
    }

    /// Makes room for parts in a folder; whether it is one.
    pub(crate) async fn ready(&self, name: &str) -> Result<bool> {
        let Self::Folder(folder) = self else {
            return Ok(false);
        };
        let here = parts_of(folder, name);
        if !fs::try_exists(&here).await.context("files: write")? {
            coming_in(folder).await?;
            fs::create_dir_all(&here).await.context("files: write")?;
            for above in [&folder.join(COMING), folder] {
                let above = fs::File::open(above).await.context("files: write")?;
                above.sync_all().await.context("files: write")?;
            }
        }
        Ok(true)
    }

    /// Takes the room away again, where nothing is in it.
    pub(crate) async fn not_ready(&self, name: &str) {
        if let Self::Folder(folder) = self {
            let _ = fs::remove_dir(parts_of(folder, name)).await;
        }
    }

    /// Keeps one part, in the place of the one there was; once it is said to be kept it is on the disk.
    pub(crate) async fn put_part(
        &self,
        name: &str,
        upload: Option<&str>,
        number: u16,
        mut sent: impl Stream<Item = Result<Bytes>> + Unpin,
    ) -> Result<()> {
        match self {
            Self::Folder(folder) => {
                let here = parts_of(folder, name);
                let part = written(&folder.join(COMING), sent).await?;
                match part.persist(here.join(number.to_string())) {
                    Err(no) if no.error.kind() == ErrorKind::NotFound => bail!(Joining),
                    done => done.context("files: write")?,
                };
                let here = match fs::File::open(here).await {
                    Err(no) if no.kind() == ErrorKind::NotFound => bail!(Joining),
                    here => here.context("files: write")?,
                };
                here.sync_all().await.context("files: write")
            }
            Self::Store(store) => {
                let all = part(&mut sent, PART).await?;
                let upload = upload.ok_or(NoSuchUpload)?;
                store.put_part(name, upload, number, all).await.map(drop)
            }
        }
    }

    /// The parts that are kept; none: nothing is known of any.
    pub(crate) async fn parts(
        &self,
        name: &str,
        upload: Option<&str>,
    ) -> Result<Option<Vec<There>>> {
        match self {
            Self::Folder(folder) => {
                let mut all = std::collections::BTreeMap::new();
                for from in [joining(folder, name), parts_of(folder, name)] {
                    let mut there = match fs::read_dir(from).await {
                        Err(no) if no.kind() == ErrorKind::NotFound => continue,
                        there => there.context("files: list")?,
                    };
                    while let Some(one) = there.next_entry().await.context("files: list")? {
                        let Some(number) = one.file_name().to_str().and_then(|n| n.parse().ok())
                        else {
                            continue;
                        };
                        let size = one.metadata().await.context("files: list")?.len();
                        let tag = String::new();
                        all.insert(number, There { number, size, tag });
                    }
                }
                Ok((!all.is_empty()).then(|| all.into_values().collect()))
            }
            Self::Store(store) => {
                let Some(upload) = upload else {
                    return Ok(None);
                };
                match store.parts_there(name, upload).await {
                    Err(no) if no.downcast_ref::<NoSuchUpload>().is_some() => Ok(None),
                    all => all.map(Some),
                }
            }
        }
    }

    /// Puts all of these together, which are its parts one after the other: whole under its name, or not at all. For one at a time.
    pub(crate) async fn join(
        &self,
        name: &str,
        upload: Option<&str>,
        parts: Vec<There>,
    ) -> Result<()> {
        match self {
            Self::Folder(folder) => {
                let (folder, name) = (folder.clone(), name.to_owned());
                let done = tokio::task::spawn_blocking(move || join(&folder, &name, &parts));
                done.await.context("files: join")?
            }
            Self::Store(store) => {
                let upload = upload.ok_or(NoSuchUpload)?;
                let tags = parts.iter().map(|one| one.tag.as_str());
                store.together(name, upload, tags).await
            }
        }
    }

    /// Takes away what came of it.
    pub(crate) async fn let_parts_go(&self, name: &str, upload: Option<&str>) -> Result<()> {
        match self {
            Self::Folder(folder) => {
                for there in [parts_of(folder, name), joining(folder, name)] {
                    match fs::remove_dir_all(there).await {
                        Err(no) if no.kind() == ErrorKind::NotFound => {}
                        done => done.context("files: remove")?,
                    }
                }
                Ok(())
            }
            Self::Store(store) => match upload {
                Some(upload) => store.give_up(name, upload).await,
                None => Ok(()),
            },
        }
    }

    /// The address a browser puts a part to itself, good for so long; none where all goes through the program.
    pub(crate) fn part_by_browser(
        &self,
        name: &str,
        upload: &str,
        number: u16,
        good: Duration,
    ) -> Option<Url> {
        let Self::Store(store) = self else {
            return None;
        };
        let at = &store.browsers.as_ref()?.at;
        Some(UploadPart::new(at, Some(&store.of.keys), name, number, upload).sign(good))
    }
}

/// What a join that broke off left is a part again, but for those that came anew since.
fn back(parts: &Path, joining: &Path) -> Result<()> {
    let there = match now::read_dir(joining) {
        Err(no) if no.kind() == ErrorKind::NotFound => return Ok(()),
        there => there.context("files: join")?,
    };
    now::create_dir_all(parts).context("files: join")?;
    for one in there {
        let one = one.context("files: join")?;
        let to = parts.join(one.file_name());
        if !to.exists() {
            now::rename(one.path(), to).context("files: join")?;
        }
    }
    now::remove_dir_all(joining).context("files: join")
}

fn join(folder: &Path, name: &str, parts: &[There]) -> Result<()> {
    let (here, aside) = (parts_of(folder, name), joining(folder, name));
    back(&here, &aside)?;
    // From here on no part comes in between: where it would go is not there.
    now::rename(&here, &aside).context("files: join")?;
    let done = together(folder, name, &aside, parts);
    let left = if done.is_ok() {
        now::remove_dir_all(&aside).context("files: join")
    } else {
        back(&here, &aside)
    };
    if let Err(error) = left {
        tracing::warn!(
            error = format!("{error:#}"),
            name,
            "parts are left beside the files"
        );
    }
    done
}

fn together(folder: &Path, name: &str, from: &Path, parts: &[There]) -> Result<()> {
    let whole = tempfile::NamedTempFile::new_in(folder.join(COMING)).context("files: join")?;
    let mut to = whole.as_file();
    for part in parts {
        let mut one = now::File::open(from.join(part.number.to_string())).context("files: join")?;
        let size = std::io::copy(&mut one, &mut to).context("files: join")?;
        if size != part.size {
            bail!("files: part {} is another now", part.number);
        }
    }
    to.sync_all().context("files: join")?;
    whole.persist(folder.join(name)).context("files: join")?;
    let folder = now::File::open(folder).context("files: join")?;
    folder.sync_all().context("files: join")
}

impl Store {
    pub(crate) async fn begin(&self, name: &str) -> Result<String> {
        let at = CreateMultipartUpload::new(&self.of.at, Some(&self.of.keys), name).sign(GOOD);
        let begun = self.ask(Method::POST, &at, None, 3).await?;
        let begun = begun.text().await.context("files: begin")?;
        let begun = CreateMultipartUpload::parse_response(&answers::as_amazon(&begun))
            .context("files: begin")?;
        Ok(begun.upload_id().to_owned())
    }

    /// The mark the store gives the part.
    pub(crate) async fn put_part(
        &self,
        name: &str,
        upload: &str,
        number: u16,
        all: Bytes,
    ) -> Result<String> {
        let at = UploadPart::new(&self.of.at, Some(&self.of.keys), name, number, upload);
        let put = self.ask(Method::PUT, &at.sign(GOOD), Some(all), 3).await?;
        let tag = put.headers().get(reqwest::header::ETAG);
        let tag = tag.and_then(|tag| tag.to_str().ok());
        Ok(tag.context("files: a part without a mark")?.to_owned())
    }

    async fn parts_there(&self, name: &str, upload: &str) -> Result<Vec<There>> {
        let mut all = Vec::new();
        let mut after = None;
        loop {
            let mut ask = ListParts::new(&self.of.at, Some(&self.of.keys), name, upload);
            if let Some(after) = after {
                ask.set_part_number_marker(after);
            }
            let got = self.ask(Method::GET, &ask.sign(GOOD), None, 3).await?;
            let got = got.text().await.context("files: list")?;
            let got = ListParts::parse_response(&answers::as_amazon(&got))
                .map_err(|_| anyhow!("files: the store does not say which parts it has"))?;
            all.extend(got.parts.into_iter().map(|one| There {
                number: one.number,
                size: one.size,
                tag: one.etag,
            }));
            match got.next_part_number_marker {
                Some(next) if after.is_none_or(|before| next > before) => after = Some(next),
                _ => return Ok(all),
            }
        }
    }

    pub(crate) async fn give_up(&self, name: &str, upload: &str) -> Result<()> {
        let at = AbortMultipartUpload::new(&self.of.at, Some(&self.of.keys), name, upload);
        match self.ask(Method::DELETE, &at.sign(GOOD), None, 3).await {
            Err(no) if no.downcast_ref::<NoSuchUpload>().is_none() => Err(no),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use futures_util::stream;

    use super::*;

    async fn put(place: &Place, number: u16, what: &'static [u8]) -> Result<()> {
        let sent = stream::iter([Ok(Bytes::from_static(what))]);
        place.put_part("one", None, number, sent).await
    }
    async fn read(at: PathBuf) -> Vec<u8> {
        fs::read(at).await.unwrap()
    }

    #[tokio::test]
    async fn what_a_join_that_broke_off_left_is_gone_on_with() {
        let folder = tempfile::tempdir().unwrap();
        let place = Place::open(folder.path().to_str().unwrap()).unwrap();
        assert!(place.parts("one", None).await.unwrap().is_none());
        place.ready("one").await.unwrap();
        assert!(place.parts("one", None).await.unwrap().is_none());
        put(&place, 1, b"first ").await.unwrap();
        put(&place, 2, b"old").await.unwrap();
        // As where the program ended in the middle: a part that comes meanwhile is too late, until there is room for it again.
        let (here, aside) = (
            parts_of(folder.path(), "one"),
            joining(folder.path(), "one"),
        );
        now::rename(&here, &aside).unwrap();
        let late = put(&place, 2, b"new").await.unwrap_err();
        assert!(late.downcast_ref::<Joining>().is_some(), "{late:#}");
        place.ready("one").await.unwrap();
        put(&place, 2, b"newer").await.unwrap();
        let there = place.parts("one", None).await.unwrap().unwrap();
        let sizes: Vec<_> = there.iter().map(|one| (one.number, one.size)).collect();
        assert_eq!(sizes, [(1, 6), (2, 5)]);
        place.join("one", None, there).await.unwrap();
        assert_eq!(read(folder.path().join("one")).await, b"first newer");
        assert!(!here.exists() && !aside.exists());
        assert!(place.parts("one", None).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn parts_that_cannot_be_put_together_stay() {
        let folder = tempfile::tempdir().unwrap();
        let place = Place::open(folder.path().to_str().unwrap()).unwrap();
        place.ready("one").await.unwrap();
        put(&place, 1, b"first").await.unwrap();
        let mut there = place.parts("one", None).await.unwrap().unwrap();
        there[0].size = 9;
        assert!(place.join("one", None, there).await.is_err());
        assert!(!folder.path().join("one").exists());
        assert_eq!(place.parts("one", None).await.unwrap().unwrap().len(), 1);
        place.let_parts_go("one", None).await.unwrap();
        assert!(place.parts("one", None).await.unwrap().is_none());
    }
}
