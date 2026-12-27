//! Where the bytes are: a folder, or a bucket of a store that speaks as S3 does.

use std::{os::unix::fs::MetadataExt, path::PathBuf, time::Duration};

use anyhow::{Context, anyhow, bail};
use bytes::{Bytes, BytesMut};
use roka_calls::{No, Side};
type Result<T> = anyhow::Result<T>;
use futures_util::{Stream, StreamExt, TryStreamExt, stream::BoxStream};
use reqwest::{Method, Response, StatusCode};
use rusty_s3::{
    S3Action,
    actions::{
        AbortMultipartUpload, CompleteMultipartUpload, CreateMultipartUpload, DeleteObject,
        GetObject, ListObjectsV2, PutObject, UploadPart, list_objects_v2::ListObjectsV2Response,
    },
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};
use tokio_util::io::ReaderStream;
use url::Url;

use crate::{
    address::{self, Address},
    answers,
};

/// The bytes of a file as they come.
pub type Coming = BoxStream<'static, std::io::Result<Bytes>>;

pub enum Place {
    Folder(PathBuf),
    Store(Box<Store>),
}

/// What lies in a place under a name; `as_is` is another once something else was written there.
#[derive(Clone, Debug)]
pub(crate) struct Lies {
    pub name: String,
    pub size: u64,
    pub as_is: String,
}

/// One bucket. Only what every store of this kind does is asked of it: put, in parts too, get, delete, list.
pub struct Store {
    pub(crate) of: Address,
    pub(crate) http: reqwest::Client,
    side: Side,
    by_itself: Side,
}

/// A file is sent on in parts of this size (the least a store takes is 5 MiB): no more of it is in memory at once.
pub(crate) const PART: usize = 8 << 20;
/// After so many parts the next are twice as large, where the store does not want them alike: it takes ten thousand, and what does not
/// fit in those of one size (80 GB) is a copy of a large database.
const LARGER_AFTER: usize = 2000;
/// What is not whole yet is in a folder of its own beside the others.
const COMING: &str = ".coming";
/// Says what a store is to copy, instead of being sent it.
const COPY_SOURCE: &str = "x-amz-copy-source";
/// How long an address made for one call is good.
pub(crate) const GOOD: Duration = Duration::from_mins(5);
/// How long a part may take to get there.
const WITHIN: Duration = Duration::from_mins(1);
/// How long a store may take to copy, or to put parts together: it does so by itself, some gigabytes at that.
const BY_ITSELF: Duration = Duration::from_mins(10);
/// The most a store takes in one go, by a sender or as a copy.
pub(crate) const MOST_IN_ONE: usize = 5 << 30;

impl Place {
    /// A folder, such as `/var/lib/app/files`, which has to be there; or a bucket, which has to be there too, by the address its store
    /// gives it: `https://KEY:SECRET@s3.example.com/files`, or `https://KEY:SECRET@files.s3.eu-central-1.amazonaws.com` where the bucket
    /// is in the host. Of the stores many use, the region and what they do not take are known; of others `?region=` says it, and
    /// `?bucket=` which bucket it is where the host is the bucket's own.
    pub fn open(said: &str) -> anyhow::Result<Self> {
        // What is no folder may be an address written wrongly, with a password in it: the error must not show it.
        if !said.contains("://") {
            let folder = PathBuf::from(said);
            if !folder.is_dir() {
                bail!(
                    "files: neither a folder that is there nor an address such as https://KEY:SECRET@host/bucket"
                );
            }
            return Ok(Self::Folder(folder));
        }
        Self::open_later(said)
    }

    /// The same of a folder that may not be there yet, or not just now.
    pub fn open_later(said: &str) -> anyhow::Result<Self> {
        if !said.contains("://") {
            return Ok(Self::Folder(PathBuf::from(said)));
        }
        let of = address::read(said)?;
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("files")?;
        Ok(Self::Store(Box::new(Store {
            of,
            http,
            side: Side::new("files", WITHIN),
            by_itself: Side::new("files", BY_ITSELF),
        })))
    }

    /// Keeps what comes, whole or not at all.
    pub async fn put(
        &self,
        name: &str,
        mut sent: impl Stream<Item = Result<Bytes>> + Unpin,
    ) -> Result<()> {
        match self {
            Self::Folder(folder) => {
                // Under a name of its own until it is whole; it goes if it never is.
                let coming = folder.join(COMING);
                fs::create_dir_all(&coming).await.context("files: write")?;
                let part = tempfile::NamedTempFile::new_in(coming).context("files: write")?;
                let mut to = fs::File::from_std(part.reopen().context("files: write")?);
                while let Some(some) = sent.next().await {
                    to.write_all(&some?).await.context("files: write")?;
                }
                to.sync_all().await.context("files: write")?;
                part.persist(folder.join(name)).context("files: write")?;
                let folder = fs::File::open(folder).await.context("files: write")?;
                folder.sync_all().await.context("files: write")?;
                Ok(())
            }
            Self::Store(store) => store.put(name, sent).await,
        }
    }

    pub async fn get(&self, name: &str) -> anyhow::Result<Coming> {
        match self {
            Self::Folder(folder) => {
                let file = fs::File::open(folder.join(name)).await;
                let file = file.context("files: open")?;
                Ok(ReaderStream::with_capacity(file, 64 << 10).boxed())
            }
            Self::Store(store) => {
                let at = GetObject::new(&store.of.at, Some(&store.of.keys), name).sign(GOOD);
                let got = store.ask(Method::GET, &at, None, 3).await?;
                Ok(coming(got))
            }
        }
    }

    /// The bytes from `from` to `to`, both of them in it.
    pub async fn get_part(&self, name: &str, from: u64, to: u64) -> anyhow::Result<Coming> {
        match self {
            Self::Folder(folder) => {
                let mut file = fs::File::open(folder.join(name))
                    .await
                    .context("files: open")?;
                file.seek(std::io::SeekFrom::Start(from))
                    .await
                    .context("files: open")?;
                let part = file.take(to.saturating_sub(from) + 1);
                Ok(ReaderStream::with_capacity(part, 64 << 10).boxed())
            }
            Self::Store(store) => {
                let at = GetObject::new(&store.of.at, Some(&store.of.keys), name).sign(GOOD);
                let range = format!("bytes={from}-{to}");
                let got = store
                    .ask_with(Method::GET, &at, None, 3, &[("range", &range)])
                    .await?;
                Ok(coming(got))
            }
        }
    }

    /// Keeps under another name what is there, whole or not at all: a store does it by itself.
    pub async fn copy(&self, from: &str, to: &str) -> Result<()> {
        match self {
            Self::Folder(_) => {
                let there = self.get(from).await?;
                self.put(to, there.map_err(|e| anyhow!(e).context("files: read")))
                    .await
            }
            Self::Store(store) => store.copy(from, to).await,
        }
    }

    /// An address the sender puts the bytes to himself, good for so long: of a bucket only.
    pub fn put_by_sender(&self, name: &str, good: Duration) -> Option<Url> {
        match self {
            Self::Folder(_) => None,
            Self::Store(store) => {
                Some(PutObject::new(&store.of.at, Some(&store.of.keys), name).sign(good))
            }
        }
    }

    /// Whether senders put to it themselves ([`Self::put_by_sender`]).
    pub fn is_put_to(&self) -> bool {
        matches!(self, Self::Store(_))
    }

    /// Whether the folder is there; of a bucket it shows only when something is asked of it.
    pub fn is_there(&self) -> bool {
        match self {
            Self::Folder(folder) => folder.is_dir(),
            Self::Store(_) => true,
        }
    }

    /// How large it is, if it is there.
    pub async fn size(&self, name: &str) -> anyhow::Result<Option<u64>> {
        if let Self::Folder(folder) = self {
            return match fs::metadata(folder.join(name)).await {
                Ok(about) => Ok(Some(about.len())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e).context("files: look"),
            };
        }
        let all = self.list(name).await?;
        Ok(all
            .into_iter()
            .find(|(n, _)| n == name)
            .map(|(_, size)| size))
    }

    /// Removes it; one that is not there is removed.
    pub async fn remove(&self, name: &str) -> anyhow::Result<()> {
        match self {
            Self::Folder(folder) => match fs::remove_file(folder.join(name)).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(e).context("files: remove")
                }
                Err(_) | Ok(()) => Ok(()),
            },
            Self::Store(store) => {
                let at = DeleteObject::new(&store.of.at, Some(&store.of.keys), name).sign(GOOD);
                store.ask(Method::DELETE, &at, None, 3).await.map(drop)
            }
        }
    }

    /// The names that begin so, each with its size, in no order.
    pub async fn list(&self, begins: &str) -> anyhow::Result<Vec<(String, u64)>> {
        self.listed(begins, None).await
    }

    pub(crate) async fn listed(
        &self,
        begins: &str,
        at_once: Option<usize>,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        let all = self.lying(begins, at_once).await?;
        Ok(all.into_iter().map(|one| (one.name, one.size)).collect())
    }

    pub(crate) async fn lying(
        &self,
        begins: &str,
        at_once: Option<usize>,
    ) -> anyhow::Result<Vec<Lies>> {
        let mut all = Vec::new();
        match self {
            Self::Folder(folder) => {
                let mut there = fs::read_dir(folder).await.context("files: list")?;
                while let Some(one) = there.next_entry().await.context("files: list")? {
                    let name = one.file_name().to_string_lossy().into_owned();
                    if name.starts_with(begins) {
                        let about = one.metadata().await.context("files: list")?;
                        if about.is_file() {
                            all.push(Lies {
                                name,
                                size: about.len(),
                                as_is: format!("{}.{:09}", about.mtime(), about.mtime_nsec()),
                            });
                        }
                    }
                }
            }
            Self::Store(store) => {
                let mut after = None;
                loop {
                    let got = store.page(begins, at_once, after.take()).await?;
                    let each = got.contents.into_iter();
                    all.extend(each.map(|one| Lies {
                        name: one.key,
                        size: one.size.unwrap_or_default(),
                        as_is: format!(
                            "{} {}",
                            one.etag.unwrap_or_default(),
                            one.last_modified.unwrap_or_default()
                        ),
                    }));
                    after = got.next_continuation_token;
                    if after.is_none() {
                        break;
                    }
                }
            }
        }
        Ok(all)
    }

    /// Whether what is in one is in the other too: the same folder or one in the other, the same bucket.
    pub fn meets(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Folder(a), Self::Folder(b)) => {
                let whole = |p: &PathBuf| p.canonicalize().unwrap_or_else(|_| p.clone());
                let (a, b) = (whole(a), whole(b));
                a.starts_with(&b) || b.starts_with(&a) || is_one(&a, &b)
            }
            (Self::Store(a), Self::Store(b)) => {
                (&a.of.store, &a.of.name) == (&b.of.store, &b.of.name)
            }
            (Self::Folder(_), Self::Store(_)) | (Self::Store(_), Self::Folder(_)) => false,
        }
    }

    /// Whether both are folders on one disk.
    pub fn beside(&self, other: &Self) -> bool {
        let disk = |place: &Self| match place {
            Self::Folder(at) => std::fs::metadata(at).ok().map(|m| m.dev()),
            Self::Store(_) => None,
        };
        disk(self).is_some_and(|here| disk(other) == Some(here))
    }

    /// Throws away what was coming more than a day ago and never came whole, as the program was ended in the middle. A store
    /// does that by itself.
    pub async fn sweep(&self) -> anyhow::Result<()> {
        let Self::Folder(folder) = self else {
            return Ok(());
        };
        let mut there = match fs::read_dir(folder.join(COMING)).await {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            there => there.context("files: sweep")?,
        };
        while let Some(one) = there.next_entry().await.context("files: sweep")? {
            let old = async {
                let at = one.metadata().await?.modified()?;
                std::io::Result::Ok(at.elapsed().is_ok_and(|age| age > Duration::from_hours(24)))
            };
            if old.await.unwrap_or(false) {
                fs::remove_file(one.path()).await.context("files: sweep")?;
            }
        }
        Ok(())
    }

    /// Whether nothing was ever put there.
    pub(crate) async fn is_empty(&self) -> anyhow::Result<bool> {
        match self {
            Self::Folder(_) => Ok(self.lying("", None).await?.is_empty()),
            Self::Store(store) => Ok(store.page("", Some(1), None).await?.contents.is_empty()),
        }
    }

    /// So many bytes fit in; none of a bucket, which does not say.
    pub(crate) fn has_room(&self) -> anyhow::Result<Option<u64>> {
        let Self::Folder(folder) = self else {
            return Ok(None);
        };
        let disk = rustix::fs::statvfs(folder).context("files: how much room there is")?;
        Ok(Some(disk.f_bavail * disk.f_frsize))
    }

    /// Whether it answers, asking for one name in it: an error says what to change.
    pub async fn look(&self) -> anyhow::Result<()> {
        match self {
            Self::Folder(folder) if folder.is_dir() => Ok(()),
            Self::Folder(_) => Err(anyhow!("files: the folder is not there")),
            Self::Store(store) => store.page("", Some(1), None).await.map(drop),
        }
    }

    /// What it is, with nothing in it that is secret.
    pub fn called(&self) -> String {
        match self {
            Self::Folder(folder) => format!("the folder {}", folder.display()),
            Self::Store(store) if store.of.in_host => {
                format!(
                    "the bucket {}, in the host of {}",
                    store.of.name, store.of.host
                )
            }
            Self::Store(store) => {
                format!(
                    "the bucket {}, in the path at {}",
                    store.of.name, store.of.host
                )
            }
        }
    }
}

/// One folder that is mounted under two names.
fn is_one(a: &std::path::Path, b: &std::path::Path) -> bool {
    let which = |p: &std::path::Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    which(a).is_some_and(|a| which(b) == Some(a))
}

impl Store {
    async fn page(
        &self,
        begins: &str,
        at_once: Option<usize>,
        after: Option<String>,
    ) -> Result<ListObjectsV2Response> {
        let mut ask = ListObjectsV2::new(&self.of.at, Some(&self.of.keys));
        ask.with_prefix(begins);
        if let Some(most) = at_once {
            ask.with_max_keys(most);
        }
        if let Some(after) = after {
            ask.with_continuation_token(after);
        }
        let got = self.ask(Method::GET, &ask.sign(GOOD), None, 3).await?;
        let got = got.text().await.context("files: list")?;
        ListObjectsV2::parse_response(&answers::as_amazon(&got))
            .map_err(|_| anyhow!("files: {}", answers::no_listing(&self.of, &got)))
    }

    async fn put(
        &self,
        name: &str,
        mut sent: impl Stream<Item = Result<Bytes>> + Unpin,
    ) -> Result<()> {
        let first = part(&mut sent, PART).await?;
        if first.len() < PART {
            let at = PutObject::new(&self.of.at, Some(&self.of.keys), name).sign(GOOD);
            self.ask(Method::PUT, &at, Some(first), 3).await?;
            return Ok(());
        }
        let at = CreateMultipartUpload::new(&self.of.at, Some(&self.of.keys), name).sign(GOOD);
        let begun = self.ask(Method::POST, &at, None, 3).await?;
        let begun = begun.text().await.context("files: begin")?;
        let begun = CreateMultipartUpload::parse_response(&answers::as_amazon(&begun))
            .context("files: begin")?;
        let upload = begun.upload_id();
        let done = self.parts(name, upload, first, sent).await;
        if done.is_err() {
            let at = AbortMultipartUpload::new(&self.of.at, Some(&self.of.keys), name, upload);
            // Where this fails too, the store lets go of it some time: it is set up so.
            if let Err(error) = self.ask(Method::DELETE, &at.sign(GOOD), None, 3).await {
                tracing::warn!(%error, "what came in parts and not whole is still in the store");
            }
        }
        done
    }

    async fn copy(&self, from: &str, to: &str) -> Result<()> {
        let source = format!("/{}/{from}", self.of.name);
        let mut put = PutObject::new(&self.of.at, Some(&self.of.keys), to);
        put.headers_mut().insert(COPY_SOURCE, source.clone());
        let headers = [(COPY_SOURCE, source.as_str())];
        let done = self
            .asked(
                &self.by_itself,
                Method::PUT,
                &put.sign(GOOD),
                None,
                3,
                &headers,
            )
            .await?;
        // It begins to answer before it is done, as where parts are put together.
        let said = done.text().await.context("files: copy")?;
        if !said.contains("<CopyObjectResult") {
            return Err(anyhow!("files: the store did not copy"));
        }
        Ok(())
    }

    async fn parts(
        &self,
        name: &str,
        upload: &str,
        mut next: Bytes,
        mut sent: impl Stream<Item = Result<Bytes>> + Unpin,
    ) -> Result<()> {
        let mut tags = Vec::new();
        while !next.is_empty() {
            let n = u16::try_from(tags.len() + 1).context("files: too many parts")?;
            let at = UploadPart::new(&self.of.at, Some(&self.of.keys), name, n, upload).sign(GOOD);
            let put = self.ask(Method::PUT, &at, Some(next), 3).await?;
            let tag = put.headers().get(reqwest::header::ETAG);
            let tag = tag
                .and_then(|t| t.to_str().ok())
                .context("files: a part without a mark")?;
            tags.push(tag.to_owned());
            next = part(&mut sent, self.part_after(tags.len())).await?;
        }
        let tags = tags.iter().map(String::as_str);
        let whole =
            CompleteMultipartUpload::new(&self.of.at, Some(&self.of.keys), name, upload, tags);
        let (at, body) = (whole.sign(GOOD), whole.body());
        let done = self
            .asked(
                &self.by_itself,
                Method::POST,
                &at,
                Some(body.into()),
                1,
                &[],
            )
            .await?;
        // It begins to answer before it is done, and may say only then that it came to nothing.
        let said = done.text().await.context("files: end")?;
        if said.contains("<Error>") {
            return Err(anyhow!("files: the store did not put the parts together"));
        }
        Ok(())
    }

    fn part_after(&self, so_many: usize) -> usize {
        if self.of.parts_alike {
            PART
        } else {
            PART << (so_many / LARGER_AFTER)
        }
    }

    pub(crate) async fn ask(
        &self,
        how: Method,
        at: &Url,
        body: Option<Bytes>,
        tries: u32,
    ) -> anyhow::Result<Response> {
        self.ask_with(how, at, body, tries, &[]).await
    }

    async fn ask_with(
        &self,
        how: Method,
        at: &Url,
        body: Option<Bytes>,
        tries: u32,
        headers: &[(&str, &str)],
    ) -> anyhow::Result<Response> {
        self.asked(&self.side, how, at, body, tries, headers).await
    }

    async fn asked(
        &self,
        side: &Side,
        how: Method,
        at: &Url,
        body: Option<Bytes>,
        tries: u32,
        headers: &[(&str, &str)],
    ) -> anyhow::Result<Response> {
        let made = || {
            let body = body.clone().unwrap_or_default();
            let mut asked = self.http.request(how.clone(), at.clone()).body(body);
            for (name, value) in headers {
                asked = asked.header(*name, *value);
            }
            async {
                // The address has what gives the right to it: not for a log.
                let got = asked.send().await.map_err(|error| {
                    roka_calls::on_the_way(error).map(|said| answers::not_reached(&self.of, said))
                })?;
                let status = got.status();
                if status.is_success() {
                    return Ok(got);
                }
                let headers = got.headers().clone();
                let said = got.text().await.unwrap_or_default();
                let said = answers::refused(&self.of, &how, status, &headers, &said);
                let busy = status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS;
                Err(if busy {
                    No::Unknown(said)
                } else {
                    No::Refused(said)
                })
            }
        };
        let again =
            |failed: &roka_calls::Failed<String>| !matches!(failed, roka_calls::Failed::Refused(_));
        let got = side.retry(None, tries, again, made).await;
        got.map_err(|failed| anyhow!("files: {how} in the store: {failed}"))
    }
}

/// What a store sends. Its address was signed for this one call: no error shows it.
fn coming(got: Response) -> Coming {
    let sent = got.bytes_stream();
    sent.map_err(|e| std::io::Error::other(e.without_url()))
        .boxed()
}

/// As much as makes a part, less only at the end.
async fn part(
    sent: &mut (impl Stream<Item = Result<Bytes>> + Unpin),
    size: usize,
) -> Result<Bytes> {
    let mut all = BytesMut::new();
    while all.len() < size
        && let Some(some) = sent.next().await
    {
        all.extend_from_slice(&some?);
    }
    Ok(all.freeze())
}
