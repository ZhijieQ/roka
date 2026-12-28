//! Sends mail (SMTP), as a task: what a transaction writes goes out once it is committed, is tried again while the other side is
//! away, and waits for a person where it says no.

extern crate roka_core as roka;

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::{Context as _, anyhow, ensure};
use base64::{Engine as _, prelude::BASE64_STANDARD};
#[cfg(feature = "files")]
use futures_util::TryStreamExt as _;
use futures_util::future::BoxFuture;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{
        Attachment, Body, Mailbox, MultiPart, SinglePart,
        header::{ContentTransferEncoding, ContentType, Header, HeaderName, HeaderValue},
    },
};
use roka_core::{
    Account, Action, Caller, Context, Id, Reader, Result, Tx,
    outside::{self, Answers},
    refuse,
};
use roka_tasks::{Enqueue, Job, Task};
use roka_words::{Text, Words};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Semaphore;
use uuid::Uuid;

/// What goes to one person: words that are put in his language when it goes out, as plain text and, where it is given, as HTML
/// beside it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mail {
    to: To,
    subject: Text,
    /// Where there is more to see there is a link to it, for whoever may see it.
    text: Text,
    html: Html,
    /// The languages of whoever asked for it to go out, for an address that is nobody's account yet.
    asked: Vec<String>,
    /// What goes with it.
    with: Vec<With>,
    /// The same however often it is sent: one that went out twice is there once, for a mailbox that looks.
    key: Uuid,
}

/// The HTML beside the text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Html {
    None,
    /// Made of the text: its paragraphs, and its links to click.
    OfText,
    Own(Text),
}

/// Something that goes with a letter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum With {
    /// Read when the letter goes out.
    #[cfg(feature = "files")]
    File {
        id: Id<roka_files::File>,
        size: usize,
    },
    /// In base64.
    Bytes {
        name: String,
        r#type: String,
        bytes: String,
    },
}

/// The most that goes with one letter: it is a third more on its way, and many mail servers take no more than 20 MB.
const MOST: usize = 10 << 20;
/// The most of it that is no file: it is kept with the task.
const MOST_BYTES: usize = 256 << 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum To {
    /// Where he gets his mail, and his language, are looked up when it goes out. Who has no address, or is gone by then, gets
    /// nothing.
    Account(Id<Account>),
    Address(String),
}

impl Mail {
    pub fn to_account(
        account: Id<Account>,
        subject: impl Into<Text>,
        text: impl Into<Text>,
    ) -> Self {
        Self::new(To::Account(account), subject, text)
    }
    /// `ann@example.com`, or `Ann <ann@example.com>`. Where it is an account's address it is in that account's language.
    pub fn to_address(
        address: impl Into<String>,
        subject: impl Into<Text>,
        text: impl Into<Text>,
    ) -> Self {
        Self::new(To::Address(address.into()), subject, text)
    }
    fn new(to: To, subject: impl Into<Text>, text: impl Into<Text>) -> Self {
        Self {
            to,
            subject: subject.into(),
            text: text.into(),
            html: Html::None,
            asked: Vec::new(),
            with: Vec::new(),
            key: Uuid::new_v4(),
        }
    }
    /// With HTML beside the text, for a mail program that shows it.
    #[must_use]
    pub fn html(self, html: impl Into<Text>) -> Self {
        Self {
            html: Html::Own(html.into()),
            ..self
        }
    }
    /// With HTML made of the text: paragraphs, and links to click.
    #[must_use]
    pub fn html_of_text(self) -> Self {
        Self {
            html: Html::OfText,
            ..self
        }
    }
    /// With a file that is kept (`tx.file(id)`, `tx.attached(…)`): whoever writes the letter saw it by the rule of its record. Ten
    /// megabytes go with one letter at most.
    #[cfg(feature = "files")]
    #[must_use]
    pub fn with(mut self, file: &roka_files::File) -> Self {
        // One that is not whole yet has no size, and nobody is given one.
        let size = file.size.and_then(|s| usize::try_from(s).ok());
        self.with.push(With::File {
            id: file.id,
            size: size.unwrap_or(usize::MAX),
        });
        self
    }
    /// With something small made just now (an invitation for a calendar, `text/calendar`): 256 KB at most, for it is kept with the
    /// task. What is larger is kept as a file first.
    #[must_use]
    pub fn with_bytes(
        mut self,
        name: impl Into<String>,
        r#type: impl Into<String>,
        bytes: &[u8],
    ) -> Self {
        self.with.push(With::Bytes {
            name: name.into(),
            r#type: r#type.into(),
            bytes: BASE64_STANDARD.encode(bytes),
        });
        self
    }
    /// Whether what goes with it is more than may.
    fn too_large(&self) -> bool {
        let (mut files, mut own) = (0_usize, 0_usize);
        for with in &self.with {
            match with {
                #[cfg(feature = "files")]
                With::File { size, .. } => files = files.saturating_add(*size),
                With::Bytes { bytes, .. } => own = own.saturating_add(bytes.len() / 4 * 3),
            }
        }
        own > MOST_BYTES || files.saturating_add(own) > MOST
    }
    /// The languages of whoever asks for it, best first: for an address that is no account's.
    #[must_use]
    pub fn asked(self, languages: Vec<String>) -> Self {
        Self {
            asked: languages,
            ..self
        }
    }
}

/// What [`SendMail::mail`] refuses with, for a route that calls it.
pub const SENDING: &[&str] = &["mail_too_large"];

pub trait SendMail {
    /// Has it sent once this is committed. `mail_too_large`: more goes with it than may.
    fn mail(&self, mail: Mail) -> Result<()>;
}
impl SendMail for Tx {
    fn mail(&self, mail: Mail) -> Result<()> {
        if mail.too_large() {
            return Err(refuse("mail_too_large"));
        }
        if self.context().strict {
            let words = self.shared::<Words>()?;
            mail.subject.is_whole(&words)?;
            mail.text.is_whole(&words)?;
            if let Html::Own(html) = &mail.html {
                html.is_whole(&words)?;
            }
        }
        self.enqueue(mail)
    }
}

/// Who knows where an account gets its mail. The system has one of these, as `Arc<dyn Addresses>` in its shared parts.
pub trait Addresses: Send + Sync {
    /// Where it gets its mail, and the language it chose; none where it has no address that takes mail.
    fn mail_of<'a>(
        &'a self,
        db: &'a Reader,
        account: Id<Account>,
    ) -> BoxFuture<'a, Result<Option<(String, Option<String>)>>>;
    /// Whose an address is, and the language he chose; none where it is no account's.
    fn whose<'a>(
        &'a self,
        db: &'a Reader,
        address: &'a str,
    ) -> BoxFuture<'a, Result<Option<(Id<Account>, Option<String>)>>>;
    /// Mail to an account comes back for good: no more goes to that address, and he is told.
    fn bounced<'a>(
        &'a self,
        cx: &'a Context,
        account: Id<Account>,
        address: &'a str,
    ) -> BoxFuture<'a, Result<()>>;
}
/// That one, as it is shared.
pub struct AddressBook(pub Box<dyn Addresses>);

/// Plain text as HTML for the body of a page: its paragraphs, and what is an address of the web as a link.
pub fn html_of(text: &str) -> String {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let link = |word: &str| {
        if !word.starts_with("https://") && !word.starts_with("http://") {
            return escape(word);
        }
        // What ends the sentence is not of the address, nor a bracket that was opened before it.
        let ends = |c: char| ".,;:!?'\"”’»。，；：！？、）】》".contains(c);
        let mut address = word;
        while let Some(last) = address.chars().next_back()
            && (ends(last)
                || (last == ')' && address.matches(')').count() > address.matches('(').count()))
        {
            address = &address[..address.len() - last.len_utf8()];
        }
        let (plain, rest) = (escape(address), escape(&word[address.len()..]));
        format!("<a href=\"{plain}\">{plain}</a>{rest}")
    };
    let paragraphs: Vec<String> = text
        .split("\n\n")
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let lines: Vec<String> = p
                .lines()
                .map(|line| line.split(' ').map(link).collect::<Vec<_>>().join(" "))
                .collect();
            format!("<p>{}</p>", lines.join("<br>"))
        })
        .collect();
    paragraphs.concat()
}

pub const SERVICE: &str = "mail";
const WITHIN: Duration = Duration::from_secs(30);
const SIMULATED_FROM: &str = "simulated@mail.invalid";

/// The way out.
pub struct Mailer {
    out: Out,
    side: roka_tasks::Side,
    simulated: roka_tasks::Side,
}

enum Out {
    Smtp {
        post: Box<AsyncSmtpTransport<Tokio1Executor>>,
        from: Mailbox,
    },
    Log,
    Kept(Mutex<Vec<Sent>>),
    None,
}

/// What would have gone out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    /// The language it was put in.
    pub language: String,
    /// What went with it.
    pub with: Vec<Part>,
    pub simulated: bool,
}

/// Something that went with a letter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub r#type: String,
    pub bytes: Vec<u8>,
}

/// A letter, put in words.
#[derive(Clone)]
struct Letter {
    subject: String,
    text: String,
    html: Option<String>,
    language: String,
    with: Vec<Part>,
}

/// Letters that something goes with are held whole, that and what is made of it: two at once.
static LARGE: Semaphore = Semaphore::const_new(2);

/// What goes with a letter, read.
async fn read(cx: &Context, with: &[With]) -> Result<Vec<Part>> {
    let mut parts = Vec::with_capacity(with.len());
    for one in with {
        parts.push(match one {
            #[cfg(feature = "files")]
            With::File { id, .. } => {
                let (file, mut coming) =
                    roka_files::read(cx, *id)
                        .await
                        .map_err(|error| match error.refusal() {
                            Some(no) if no.status == 404 => refuse("mail_file_gone"),
                            Some(no) if no.code == "file_held" => refuse("mail_file_held"),
                            _ => error,
                        })?;
                let mut bytes = Vec::new();
                while let Some(some) = coming.try_next().await? {
                    bytes.extend_from_slice(&some);
                }
                Part {
                    name: file.name,
                    r#type: file.r#type,
                    bytes,
                }
            }
            With::Bytes {
                name,
                r#type,
                bytes,
            } => Part {
                name: name.clone(),
                r#type: r#type.clone(),
                bytes: BASE64_STANDARD.decode(bytes)?,
            },
        });
    }
    // Without files there is nothing to look for.
    let _ = cx;
    Ok(parts)
}

impl Mailer {
    fn by(out: Out) -> Self {
        let side = || roka_tasks::Side::new(SERVICE, WITHIN);
        Self {
            out,
            side: side(),
            simulated: side(),
        }
    }

    pub fn log() -> Self {
        Self::by(Out::Log)
    }

    pub fn none() -> Self {
        Self::by(Out::None)
    }

    pub fn kept(before: Vec<Sent>) -> Self {
        Self::by(Out::Kept(before.into()))
    }

    /// `url` is such as `smtps://name:password@mail.example.com`, `from` is whom the mail is from.
    pub fn smtp(url: &str, from: &str) -> anyhow::Result<Self> {
        let from = from
            .parse()
            .context("mail: from whom it is, is no address")?;
        // It holds a password: no error shows it.
        let read = url::Url::parse(url).ok();
        let required = |u: &url::Url| u.query_pairs().any(|(k, v)| k == "tls" && v == "required");
        let plain = read
            .as_ref()
            .is_none_or(|u| u.scheme() == "smtp" && !required(u));
        // The machine itself, by its name or its address: not one that is only called alike.
        let near = read
            .as_ref()
            .and_then(url::Url::host_str)
            .is_some_and(|host| {
                let bare = host.trim_start_matches('[').trim_end_matches(']');
                let ip = bare.parse::<std::net::IpAddr>();
                host == "localhost" || ip.is_ok_and(|ip| ip.is_loopback())
            });
        ensure!(
            near || !plain,
            "mail: in the open: smtps://… or smtp://…?tls=required"
        );
        let post = AsyncSmtpTransport::<Tokio1Executor>::from_url(url).ok();
        let post =
            post.context("mail: not an address such as smtps://name:password@mail.example.com")?;
        let post = post.timeout(Some(Duration::from_secs(20))).build();
        Ok(Self::by(Out::Smtp {
            post: Box::new(post),
            from,
        }))
    }

    pub fn is_there(&self) -> bool {
        matches!(self.out, Out::Smtp { .. } | Out::Kept(_))
    }

    /// What was kept so far, and keeps nothing of it.
    pub fn take(&self) -> Vec<Sent> {
        match &self.out {
            Out::Kept(all) => {
                std::mem::take(&mut *all.lock().unwrap_or_else(PoisonError::into_inner))
            }
            Out::Smtp { .. } | Out::Log | Out::None => Vec::new(),
        }
    }

    async fn send(&self, to: String, mail: Letter, key: Uuid) -> Result<()> {
        let (post, from) = match &self.out {
            Out::Smtp { post, from } => (post, from),
            Out::Log => {
                said(&to, &mail, "mail not sent: APP_SMTP_URL is not set");
                return Ok(());
            }
            Out::Kept(all) => {
                keep(all, to, mail, false);
                return Ok(());
            }
            Out::None => return Err(anyhow!("mail: APP_SMTP_URL is not set").into()),
        };
        let letter = built(from, &to, mail, key)?;
        let sent = self.side.call(None, || async move {
            match post.send(letter).await {
                Ok(_) => Ok(()),
                Err(e) if nobody_there(&e) => Err(roka_tasks::No::Refused(
                    anyhow::Error::new(e).context(Bounced),
                )),
                Err(e) if e.is_permanent() => Err(roka_tasks::No::Refused(e.into())),
                Err(e) => Err(roka_tasks::No::Unknown(e.into())),
            }
        });
        went(sent.await)
    }

    async fn simulate(
        &self,
        cx: &Context,
        to: String,
        mail: Letter,
        veiled: &Veiled,
        key: Uuid,
        answers: Answers,
    ) -> Result<()> {
        let from = match &self.out {
            Out::Smtp { from, .. } => from.clone(),
            Out::Log | Out::Kept(_) | Out::None => {
                SIMULATED_FROM.parse().map_err(anyhow::Error::from)?
            }
        };
        built(&from, &to, mail.clone(), key)?;
        let with: Vec<_> = mail.with.iter().map(|part| &part.name).collect();
        let kept = json!({"subject": veiled.subject, "text": veiled.text, "with": with, "id": key});
        outside::sent(cx, SERVICE, &to, &kept, answers).await?;
        let sent = self.simulated.call(None, || async move {
            answers.delays(WITHIN).await;
            if answers == Answers::Refuses {
                let no = anyhow!("the simulated side takes no mail for it").context(Bounced);
                return Err(roka_tasks::No::Refused(no));
            }
            let times = if answers == Answers::Twice { 2 } else { 1 };
            for _ in 0..times {
                match &self.out {
                    Out::Kept(all) => keep(all, to.clone(), mail.clone(), true),
                    Out::Smtp { .. } | Out::Log | Out::None => {
                        if cx.strict {
                            said(&to, &mail, "mail not sent: it is simulated");
                        }
                    }
                }
            }
            Ok(())
        });
        went(sent.await)
    }
}

struct Veiled {
    subject: String,
    text: String,
}

fn said(to: &str, mail: &Letter, why: &str) {
    tracing::info!(
        to,
        subject = mail.subject,
        text = mail.text,
        with = ?mail.with.iter().map(|part| &part.name).collect::<Vec<_>>(),
        "{why}"
    );
}

fn keep(all: &Mutex<Vec<Sent>>, to: String, mail: Letter, simulated: bool) {
    let sent = Sent {
        to,
        subject: mail.subject,
        text: mail.text,
        html: mail.html,
        language: mail.language,
        with: mail.with,
        simulated,
    };
    all.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(sent);
}

fn went(sent: std::result::Result<(), roka_tasks::Failed<anyhow::Error>>) -> Result<()> {
    if let Err(roka_tasks::Failed::Refused(why)) = &sent
        && why.is::<Bounced>()
    {
        tracing::warn!(error = %why, "mail comes back for good");
        return Err(refuse(BOUNCED));
    }
    roka_tasks::outcome(SERVICE, roka_tasks::Twice::Harmless, sent)
}

fn built(from: &Mailbox, to: &str, mail: Letter, key: Uuid) -> Result<Message> {
    let wrong = |why: String| {
        tracing::error!(why, "mail that cannot go out");
        refuse("mail_invalid")
    };
    let to: Mailbox = to
        .parse()
        .map_err(|_| wrong("to whom it goes is no address".to_owned()))?;
    let letter = Message::builder()
        .message_id(Some(format!("<{key}@{}>", from.email.domain())))
        .from(from.clone())
        .to(to)
        .subject(mail.subject)
        .header(Automatic);
    let both = |html| MultiPart::alternative_plain_html(mail.text.clone(), html);
    let letter = if mail.with.is_empty() {
        match mail.html {
            None => letter.header(ContentType::TEXT_PLAIN).body(mail.text),
            Some(html) => letter.multipart(both(html)),
        }
    } else {
        let mut all = match mail.html {
            None => MultiPart::mixed().singlepart(SinglePart::plain(mail.text)),
            Some(html) => MultiPart::mixed().multipart(both(html)),
        };
        for part in mail.with {
            let kind = ContentType::parse(&part.r#type).map_err(|e| wrong(e.to_string()))?;
            let bytes = Body::new_with_encoding(part.bytes, ContentTransferEncoding::Base64)
                .map_err(|_| wrong("an attachment cannot be packed".into()))?;
            all = all.singlepart(Attachment::new(part.name).body(bytes, kind));
        }
        letter.multipart(all)
    };
    letter.map_err(|e| wrong(e.to_string()))
}

/// Whether the server says for good that the mailbox is not there: 550, 551 or 553 with an enhanced code of the address (5.1.x).
/// 550 5.7.1 is a policy that refuses this letter, not the address.
fn nobody_there(error: &lettre::transport::smtp::Error) -> bool {
    let said = error.to_string();
    let enhanced = said
        .split(|c: char| c.is_whitespace() || c == ':')
        .any(|word| {
            word.starts_with("5.1.")
                && word[4..].chars().all(|c| c.is_ascii_digit())
                && word.len() > 4
        });
    error
        .status()
        .is_some_and(|c| [550, 551, 553].contains(&u16::from(c)))
        && enhanced
}

/// The code of a letter the mail server refused for good, for nobody takes mail at that address.
pub const BOUNCED: &str = "mail_bounced";

/// `Auto-Submitted: auto-generated`: a program wrote it.
#[derive(Clone)]
struct Automatic;
impl Header for Automatic {
    fn name() -> HeaderName {
        HeaderName::new_from_ascii_str("Auto-Submitted")
    }
    fn parse(_: &str) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Self)
    }
    fn display(&self) -> HeaderValue {
        HeaderValue::new(Self::name(), "auto-generated".to_owned())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("nobody takes mail there")]
struct Bounced;

/// `ann@example.com` of `Ann <ann@example.com>`.
fn bare(address: &str) -> String {
    let inner = address
        .rsplit_once('<')
        .and_then(|(_, rest)| rest.strip_suffix('>'))
        .unwrap_or(address);
    inner.trim().to_lowercase()
}

impl Task for Mail {
    const NAME: &'static str = "mail";

    async fn run(self, job: Job) -> Result<()> {
        let cx = job.context();
        let book: Arc<AddressBook> = job.shared()?;
        let words: Arc<Words> = job.shared()?;
        let db = Reader::begin(cx, Caller::system("mail"), Action::new("mail")).await?;
        // Where it goes, whose that is, and in which language: the account's; of an address that is nobody's, whoever asked for it.
        let (to, whose, chosen) = match &self.to {
            To::Account(account) => match book.0.mail_of(&db, *account).await? {
                Some((address, language)) => (address, Some(*account), language),
                None => return Ok(()),
            },
            To::Address(address) => {
                let bare = bare(address);
                match book.0.whose(&db, &bare).await? {
                    Some((account, language)) => (address.clone(), Some(account), language),
                    None => {
                        let asked = words.pick(self.asked.iter().map(String::as_str)).to_owned();
                        (address.clone(), None, Some(asked))
                    }
                }
            }
        };
        let zone = db.zone_of(whose).await?;
        drop(db); // the mail server may take its time
        let language = words.pick(chosen.iter().map(String::as_str)).to_owned();
        let reader = roka_words::To {
            language: &language,
            zone,
        };
        // What is nobody else's to read is opened only now.
        let text = self.text.revealed(cx)?.say(&words, reader.clone());
        let subject = self.subject.revealed(cx)?.say(&words, reader.clone());
        let body = match &self.html {
            Html::None => None,
            Html::OfText => Some(html_of(&text)),
            Html::Own(html) => Some(html.revealed(cx)?.say_html(&words, reader.clone())),
        };
        // Each looks as the system has them look, whatever it says.
        let html = body.map(|body| {
            let system = roka_words::escape(&words.system(&language));
            let with = [
                ("body", body),
                ("subject", roka_words::escape(&subject)),
                ("system", system),
            ];
            let with = with.map(|(name, said)| (name.to_owned(), said.into()));
            words.say(&language, roka_words::LETTER, &with.into_iter().collect())
        });
        let veiled = Veiled {
            subject: self.subject.veiled().say(&words, reader.clone()),
            text: self.text.veiled().say(&words, reader),
        };
        let _large = match self.with.is_empty() {
            true => None,
            false => LARGE.acquire().await.ok(),
        };
        let letter = Letter {
            with: read(cx, &self.with).await?,
            subject,
            text,
            html,
            language,
        };
        let mailer = job.shared::<Mailer>()?;
        let sent = match outside::way(cx, SERVICE).await?.answers() {
            None => mailer.send(to.clone(), letter, self.key).await,
            Some(answers) => {
                let simulate = mailer.simulate(cx, to.clone(), letter, &veiled, self.key, answers);
                simulate.await
            }
        };
        if let (Err(error), To::Account(account)) = (&sent, &self.to)
            && error.refusal().is_some_and(|no| no.code == BOUNCED)
        {
            book.0.bounced(cx, *account, &bare(&to)).await?;
        }
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roka_core::Error;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    /// A mail server that takes one letter, and answers for the one who is to have it as it is told.
    async fn server(says: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("smtp://{}", listener.local_addr().unwrap());
        let heard = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read).lines();
            write.write_all(b"220 here\r\n").await.unwrap();
            let (mut all, mut letter) = (String::new(), false);
            while let Ok(Some(line)) = lines.next_line().await {
                let answer = match line.as_str() {
                    "." => "250 taken",
                    _ if letter => {
                        all += &(line + "\n");
                        continue;
                    }
                    "DATA" => "354 go on",
                    "QUIT" => break,
                    l if l.starts_with("RCPT") => says,
                    _ => "250 fine",
                };
                let whole = letter;
                letter = line == "DATA";
                write
                    .write_all(format!("{answer}\r\n").as_bytes())
                    .await
                    .unwrap();
                if whole {
                    break;
                }
            }
            all
        });
        (at, heard)
    }

    async fn send(url: &str, to: &str) -> Result<()> {
        let letter = Letter {
            subject: "Your order".to_owned(),
            text: "See https://shop.example/orders/1".to_owned(),
            html: Some(html_of("See https://shop.example/orders/1")),
            language: "en".to_owned(),
            with: vec![Part {
                name: "Invoice für Ann.pdf".to_owned(),
                r#type: "application/pdf".to_owned(),
                bytes: b"%PDF-1.7".to_vec(),
            }],
        };
        Mailer::smtp(url, "The Shop <mail@shop.example>")
            .unwrap()
            .send(to.to_owned(), letter, Uuid::new_v4())
            .await
    }

    #[test]
    fn html_made_of_text_is_escaped_and_its_links_are_links() {
        let html = html_of("Hi <Ann> & co,\n\nsee https://x.example/a?b=1&c=2\nbye");
        assert!(html.contains("<p>Hi &lt;Ann&gt; &amp; co,</p>"), "{html}");
        assert!(
            html.contains(r#"<a href="https://x.example/a?b=1&amp;c=2">"#),
            "{html}"
        );
        assert!(html.contains("<br>bye</p>"), "{html}");
        // What ends the sentence is not of the address.
        let html = html_of("See https://x.example/orders/1. (Or https://x.example/a_(b).)");
        assert!(
            html.contains(r#"orders/1">https://x.example/orders/1</a>. "#),
            "{html}"
        );
        assert!(
            html.contains(r#"a_(b)">https://x.example/a_(b)</a>.)"#),
            "{html}"
        );
        assert_eq!(bare("Ann <Ann@Example.com>"), "ann@example.com");
    }

    #[tokio::test]
    async fn it_goes_out() {
        let (url, heard) = server("250 fine").await;
        assert!(send(&url, "Ann <ann@example.com>").await.is_ok());
        let letter = heard.await.unwrap();
        for has in [
            "From: \"The Shop\" <mail@shop.example>",
            "To: Ann <ann@example.com>",
            "@shop.example>",
            "orders/1",
            "multipart/alternative",
            "text/html",
            "multipart/mixed",
            "Content-Disposition: attachment",
            "Content-Type: application/pdf",
            "JVBERi0xLjc=",
            "Auto-Submitted: auto-generated",
        ] {
            assert!(letter.contains(has), "{has}: {letter}");
        }
    }

    #[tokio::test]
    async fn a_no_is_told_from_not_now() {
        let (url, _heard) = server("451 not now").await;
        assert!(matches!(
            send(&url, "ann@example.com").await,
            Err(Error::Failed(_))
        ));
        let (url, _heard) = server("550 5.1.1 nobody here").await;
        let bounced = send(&url, "ann@example.com").await;
        assert!(
            matches!(&bounced, Err(Error::Refused(no)) if no.code == BOUNCED),
            "{bounced:?}"
        );
        // A policy that refuses this letter is no address that bounces; nor is a 550 that says nothing more.
        for policy in ["550 5.7.1 refused as spam", "550 nobody here"] {
            let (url, _heard) = server(policy).await;
            let refused = send(&url, "ann@example.com").await;
            assert!(
                matches!(&refused, Err(Error::Refused(no)) if no.code != BOUNCED),
                "{policy}: {refused:?}"
            );
        }
        assert!(matches!(send(&url, "nobody").await, Err(Error::Refused(_))));
        assert!(matches!(
            send("smtp://127.0.0.1:1", "ann@example.com").await,
            Err(Error::Failed(_))
        ));
        for wrong in [
            "smtp://ann:secret@mail.example.com",
            "smtp://ann:secret@mail.localhost.example.com",
            "smtp://127.0.0.1:secret@mail.example.com",
            "mail.example.com:secret",
        ] {
            let said = Mailer::smtp(wrong, "a@b.example")
                .err()
                .unwrap()
                .to_string();
            assert!(!said.contains("secret"), "{said}");
        }
    }
}
