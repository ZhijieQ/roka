use std::{
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Context as _, anyhow};
use http::{Request, Response};
use roka_calls::{Body, Http, No, send, usual};
use rustix::process::Signal;
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::{Notify, watch},
};
use url::Url;

use super::Beside;
use crate::{
    Settings,
    groups::{Group, bound},
};

pub(super) const BEGUN_BY: &str = "ROKA_BESIDE";
const HOST: &str = "http://beside";
const LONGEST_LINE: usize = 8 << 10;
const ASKED: Duration = Duration::from_millis(100);
const HEALTH: Duration = Duration::from_secs(10);
const ANSWERS: Duration = Duration::from_secs(5);
const MISSED: u32 = 3;
const LAST: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Beginning,
    Ready,
    Closing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum End {
    Wrong(String),
    HandedBack,
}

struct Now {
    state: State,
    in_hand: usize,
    idle_since: Instant,
}

pub(super) struct One {
    http: Http,
    at_once: usize,
    now: Mutex<Now>,
    given_back: Notify,
    altered: Arc<Notify>,
    ends: watch::Sender<Option<End>>,
    pub group: rustix::process::Pid,
}

pub(super) struct Lease(Arc<One>);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut now = self.0.now();
        now.in_hand -= 1;
        now.idle_since = Instant::now();
        drop(now);
        self.0.given_back.notify_one();
        self.0.altered.notify_waiters();
    }
}

impl Lease {
    pub async fn send(
        &self,
        request: Request<Body>,
        most: usize,
    ) -> Option<Result<Response<bytes::Bytes>, No<String>>> {
        let answered = async {
            let asked = request.uri().path_and_query();
            let asked = asked.map_or("/", http::uri::PathAndQuery::as_str);
            let to = Url::parse(&format!("{HOST}{asked}"));
            let to = to.map_err(|error| No::Refused(error.to_string()))?;
            usual(send(&self.0.http, to, request, most).await?)
        };
        let mut ends = self.0.ends.subscribe();
        tokio::select! {
            biased;
            Ok(_) = ends.wait_for(|end| *end == Some(End::HandedBack)) => None,
            answered = answered => Some(answered),
        }
    }
}

impl One {
    fn now(&self) -> std::sync::MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn state(&self) -> State {
        self.now().state
    }
    pub fn in_hand(&self) -> usize {
        self.now().in_hand
    }
    pub fn idle(&self) -> Option<Duration> {
        let now = self.now();
        (now.state == State::Ready && now.in_hand == 0).then(|| now.idle_since.elapsed())
    }
    pub fn lease(self: &Arc<Self>) -> Option<Lease> {
        let mut now = self.now();
        if now.state != State::Ready || now.in_hand >= self.at_once {
            return None;
        }
        now.in_hand += 1;
        Some(Lease(self.clone()))
    }
    pub fn close(&self) {
        self.now().state = State::Closing;
        self.given_back.notify_one();
        self.altered.notify_waiters();
    }
    pub fn end(&self, why: String) {
        self.ends.send_replace(Some(End::Wrong(why)));
    }
    pub fn hand_back(&self) {
        self.close();
        self.ends.send_if_modified(|end| {
            let first = end.is_none();
            if first {
                *end = Some(End::HandedBack);
            }
            first
        });
    }
    fn ready(&self) -> bool {
        let mut now = self.now();
        let begins = now.state == State::Beginning;
        if begins {
            now.state = State::Ready;
            now.idle_since = Instant::now();
        }
        begins
    }

    async fn is_well(&self, at: &'static str) -> Result<(), String> {
        let asked = async {
            let to = Url::parse(&format!("{HOST}{at}")).map_err(|error| error.to_string())?;
            let answer = send(&self.http, to, Request::new(().into()), 1 << 16).await;
            let said = |no: No<String>| match no {
                No::Refused(said) | No::NotDone(said) | No::Unknown(said) => said,
            };
            answer.and_then(usual).map(drop).map_err(said)
        };
        let asked = tokio::time::timeout(ANSWERS, asked).await;
        asked.unwrap_or_else(|_| Err(format!("no answer within {ANSWERS:?}")))
    }

    async fn closed(&self) {
        loop {
            {
                let now = self.now();
                if now.state == State::Closing && now.in_hand == 0 {
                    return;
                }
            }
            self.given_back.notified().await;
        }
    }
}

pub(super) enum Ended {
    Closed,
    Failed(String, Duration),
}

pub(super) struct Living {
    one: Arc<One>,
    child: Child,
    group: Group,
    _folder: tempfile::TempDir,
    ready_at: &'static str,
    begins_within: Duration,
}

fn listens(name: &'static str, from: impl AsyncBufRead + Unpin + Send + 'static) {
    tokio::spawn(async move {
        let mut from = from;
        let mut line = Vec::new();
        loop {
            let (whole, taken) = match from.fill_buf().await {
                Ok([]) | Err(_) => break,
                Ok(some) => {
                    let end = some.iter().position(|b| *b == b'\n');
                    let room = LONGEST_LINE - line.len();
                    let upto = end.unwrap_or(some.len()).min(room);
                    line.extend_from_slice(&some[..upto]);
                    let whole = end == Some(upto) || line.len() == LONGEST_LINE;
                    (whole, upto + usize::from(end == Some(upto)))
                }
            };
            from.consume(taken);
            if whole {
                says(name, &line);
                line.clear();
            }
        }
        if !line.is_empty() {
            says(name, &line);
        }
    });
}

fn says(program: &'static str, line: &[u8]) {
    let line = String::from_utf8_lossy(line);
    tracing::info!(program, said = line.trim_end(), "a program beside this one");
}

pub(super) fn begin(
    beside: &Beside,
    settings: &Settings,
    begun_by: &str,
    altered: Arc<Notify>,
) -> anyhow::Result<Living> {
    let at = settings.get(&beside.at);
    let at = at.with_context(|| format!("{} is not set", beside.at.name))?;
    let folder = tempfile::Builder::new().prefix("beside-").tempdir()?;
    let socket: PathBuf = folder.path().join("s");
    let said = socket.to_string_lossy().into_owned();
    let mut command = Command::new(at);
    command
        .args(beside.args.iter().map(|arg| arg.replace("{socket}", &said)))
        .current_dir(folder.path())
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .envs(
            beside
                .env
                .iter()
                .filter_map(|one| Some((one.name, settings.get(one)?))),
        )
        .env("HOME", folder.path())
        .env("TMPDIR", folder.path())
        .env("LANG", "C.UTF-8")
        .env("SOCKET", &socket)
        .env(BEGUN_BY, begun_by)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = command.spawn().with_context(|| format!("begin {at}"))?;
    let group = Group::of(&child).ok_or_else(|| anyhow!("it was gone at once"))?;
    bound(group.0, beside.memory, None);
    if let (Some(out), Some(aside)) = (child.stdout.take(), child.stderr.take()) {
        listens(beside.name, BufReader::new(out));
        listens(beside.name, BufReader::new(aside));
    }
    let one = One {
        http: Http::at_socket(&socket)?,
        at_once: beside.at_once,
        now: Mutex::new(Now {
            state: State::Beginning,
            in_hand: 0,
            idle_since: Instant::now(),
        }),
        given_back: Notify::new(),
        altered,
        ends: watch::Sender::new(None),
        group: group.0,
    };
    Ok(Living {
        one: Arc::new(one),
        child,
        group,
        _folder: folder,
        ready_at: beside.ready_at,
        begins_within: beside.begins_within,
    })
}

impl Living {
    pub fn one(&self) -> Arc<One> {
        self.one.clone()
    }

    pub async fn lives(mut self, ready: impl Fn()) -> Ended {
        let one = self.one.clone();
        let mut ends = one.ends.subscribe();
        let begun = Instant::now();
        let mut ready_since = None;
        let why = {
            let goes = async {
                loop {
                    match one.is_well(self.ready_at).await {
                        Ok(()) => break,
                        Err(said) if begun.elapsed() >= self.begins_within => {
                            return format!(
                                "it was not ready within {:?}: {said}",
                                self.begins_within
                            );
                        }
                        Err(_) => tokio::time::sleep(ASKED).await,
                    }
                }
                if one.ready() {
                    ready_since = Some(Instant::now());
                    ready();
                }
                let mut missed = 0;
                loop {
                    tokio::time::sleep(HEALTH).await;
                    if one.idle().is_none() {
                        missed = 0;
                        continue;
                    }
                    match one.is_well(self.ready_at).await {
                        Ok(()) => missed = 0,
                        Err(_) if missed + 1 < MISSED => missed += 1,
                        Err(said) => return format!("it says no more that it is well: {said}"),
                    }
                }
            };
            tokio::select! {
                () = one.closed() => None,
                why = goes => Some(why),
                ended = self.child.wait() => Some(match ended {
                    Ok(status) => format!("it ended by itself: {status}"),
                    Err(error) => format!("it is gone: {error}"),
                }),
                why = async {
                    let end = ends.wait_for(Option::is_some).await;
                    match end.ok().as_deref() {
                        Some(Some(End::Wrong(why))) => Some(why.clone()),
                        _ => None,
                    }
                } => why,
            }
        };
        one.now().state = State::Closing;
        one.altered.notify_waiters();
        if why.is_none() {
            self.group.tell(Signal::TERM);
            if tokio::time::timeout(LAST, self.child.wait()).await.is_err() {
                tracing::warn!("a program beside this one did not end when it was told to");
            }
        }
        self.group.tell(Signal::KILL);
        let _ = self.child.wait().await;
        match why {
            None => Ended::Closed,
            Some(why) => Ended::Failed(
                why,
                ready_since.map_or(Duration::ZERO, |at: Instant| at.elapsed()),
            ),
        }
    }
}
