//! Another program run to its end by a task: ffmpeg, a converter, a command somebody else wrote. The deployment says where it is, it
//! works in a folder of the task's own ([`roka_tasks::Scratch`]), hears nothing of this program's secrets, and is ended with all it
//! has begun where it takes too long or too much, and when the task is over. It goes by no shell: what is given to it is a list, and
//! nothing in it is read as a command. For one that stays and answers again and again, there is a partner ([`crate::partners`]).

use std::{ffi::OsString, process::Stdio, time::Duration};

use roka_core::{Refusal, Result, refuse};
use roka_tasks::{Job, Scratch};
use rustix::process::{Pid, Resource, Rlimit, Signal, kill_process_group, prlimit};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
    task::JoinHandle,
    time::Instant,
};

use crate::{EnvSetting, Settings};

/// A program the system runs: `Program::new("ffmpeg", FFMPEG_AT)`, put in with `App::program`.
#[derive(Clone, Copy, Debug)]
pub struct Program {
    /// What it is called in the log and in what is refused.
    pub name: &'static str,
    /// The setting of the deployment that says where it is (optional: unset, what needs it waits for a person).
    pub at: EnvSetting,
}

impl Program {
    pub const fn new(name: &'static str, at: EnvSetting) -> Self {
        Self { name, at }
    }
}

/// What a program may take. Beyond any of it, it is ended.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How long.
    pub within: Duration,
    /// How much memory, in bytes, with all the programs it begins.
    pub memory: u64,
}

impl Limits {
    pub const fn new(within: Duration, memory: u64) -> Self {
        Self { within, memory }
    }
}

/// How often it is looked how much a program takes.
const LOOKED: Duration = Duration::from_millis(200);
/// How much of what it says beside its answer is kept, the end of it.
const SAID: usize = 4 << 10;

/// One that runs. Where this goes, the program goes, with all it has begun.
pub struct Running<'a> {
    name: &'static str,
    child: Child,
    group: Option<Pid>,
    lines: Lines<BufReader<ChildStdout>>,
    said: Option<JoinHandle<Vec<u8>>>,
    folder: &'a Scratch,
    limits: Limits,
    ends: Instant,
}

impl std::fmt::Debug for Running<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Running")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// How one ended.
#[derive(Clone, Debug)]
pub struct Ended {
    name: &'static str,
    /// What it ended with: 0 where all went well; none where something ended it.
    pub code: Option<i32>,
    /// The end of what it said beside its answer (standard error).
    pub said: String,
}

impl Ended {
    /// An error where it did not go well. Where that means that what it was given is no good, which another try does not mend, look
    /// at [`Ended::code`] and refuse.
    pub fn ok(&self) -> Result<()> {
        if self.code == Some(0) {
            return Ok(());
        }
        let code = self
            .code
            .map_or("a signal".to_owned(), |code| code.to_string());
        Err(anyhow::anyhow!("{} ended with {code}: {}", self.name, self.said.trim()).into())
    }
}

/// Begins a program with these arguments, in this folder: what it reads was put there, what it makes is found there. Read its lines
/// ([`Running::line`]) for how far it is, or have it end at once ([`Running::ended`]).
pub fn run<'a>(
    job: &Job,
    program: &Program,
    folder: &'a Scratch,
    args: impl IntoIterator<Item = impl Into<OsString>>,
    limits: Limits,
) -> Result<Running<'a>> {
    let settings = job.shared::<Settings>()?;
    let at = settings
        .get(&program.at)
        .ok_or_else(|| refuse(format!("{}_not_set", program.at.name.to_lowercase())))?;
    let mut command = Command::new(at);
    command
        .args(args.into_iter().map(Into::into))
        .current_dir(folder.path())
        // The secrets of this program are in its environment: of that it gets nothing but where programs are.
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .env("HOME", folder.path())
        .env("TMPDIR", folder.path())
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|error| anyhow::anyhow!("begin {} at {at}: {error}", program.name))?;
    let group = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(Pid::from_raw);
    if let Some(it) = group {
        // Looked at now and then is too late for one that takes all at once: what a single one may ever have is bounded by the system.
        // More than it may take in all, for not all it has it uses.
        let most = limits.memory.saturating_mul(4);
        let bound = |most| Rlimit {
            current: Some(most),
            maximum: Some(most),
        };
        let _ = prlimit(Some(it), Resource::Data, bound(most));
        let _ = prlimit(Some(it), Resource::Fsize, bound(folder.most()));
        let _ = prlimit(Some(it), Resource::Core, bound(0));
    }
    let (Some(out), Some(mut aside)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(anyhow::anyhow!("{} cannot be heard", program.name).into());
    };
    let said = tokio::spawn(async move {
        let (mut kept, mut some) = (Vec::new(), [0; 4096]);
        while let Ok(n @ 1..) = aside.read(&mut some).await {
            kept.extend_from_slice(&some[..n]);
            let more = kept.len().saturating_sub(SAID);
            kept.drain(..more);
        }
        kept
    });
    Ok(Running {
        name: program.name,
        child,
        group,
        lines: BufReader::new(out).lines(),
        said: Some(said),
        folder,
        limits,
        ends: Instant::now() + limits.within,
    })
}

impl Running<'_> {
    /// The next line it says (standard output); none once it says no more. Between two of them the task may write down how far it
    /// is ([`Job::step`]).
    pub async fn line(&mut self) -> Result<Option<String>> {
        loop {
            // A line half read is kept where the wait is given up.
            if let Ok(line) = tokio::time::timeout(LOOKED, self.lines.next_line()).await {
                return Ok(line?);
            }
            self.within_limits().await?;
        }
    }

    /// Waits for its end, whatever it still says.
    pub async fn ended(mut self) -> Result<Ended> {
        while self.line().await?.is_some() {}
        let status = loop {
            if let Ok(status) = tokio::time::timeout(LOOKED, self.child.wait()).await {
                break status?;
            }
            self.within_limits().await?;
        };
        // What it began and left behind ends too: it would hold what it says beside open.
        self.end();
        let said = match self.said.take() {
            Some(said) => said.await.unwrap_or_default(),
            None => Vec::new(),
        };
        // Beyond what a file may have it is ended by the system, and beyond what it may hold it says so itself.
        self.fits(self.folder.size()?, self.folder.most(), "on the disk")?;
        Ok(Ended {
            name: self.name,
            code: status.code(),
            said: String::from_utf8_lossy(&said).into_owned(),
        })
    }

    async fn within_limits(&self) -> Result<()> {
        let over = Instant::now().saturating_duration_since(self.ends);
        if !over.is_zero() {
            return Err(self.over(format!("it takes longer than {:?}", self.limits.within)));
        }
        self.fits(self.folder.size()?, self.folder.most(), "on the disk")?;
        self.fits(self.memory(), self.limits.memory, "of memory")
    }

    fn fits(&self, takes: u64, most: u64, of: &str) -> Result<()> {
        if takes <= most {
            return Ok(());
        }
        Err(self.over(format!("it takes {takes} bytes {of}, and may take {most}")))
    }

    /// The same work would take as much the next time: it waits for a person.
    fn over(&self, said: String) -> roka_core::Error {
        tracing::error!(program = self.name, said, "ended");
        Refusal::new(422, format!("{}_over_limits", self.name))
            .as_said(said)
            .into()
    }

    /// The memory all of its group use, in bytes. What cannot be read (another system than Linux) counts as nothing.
    fn memory(&self) -> u64 {
        let Some(group) = self.group.map(|group| group.as_raw_nonzero().to_string()) else {
            return 0;
        };
        let Ok(all) = std::fs::read_dir("/proc") else {
            return 0;
        };
        let page = rustix::param::page_size() as u64;
        let pages: u64 = all
            .filter_map(|one| {
                let one = one.ok()?.path();
                let stat = std::fs::read_to_string(one.join("stat")).ok()?;
                // Behind its name, which may have anything in it: state, parent, group.
                let (_, rest) = stat.rsplit_once(')')?;
                if rest.split_whitespace().nth(2)? != group {
                    return None;
                }
                let sizes = std::fs::read_to_string(one.join("statm")).ok()?;
                sizes.split_whitespace().nth(1)?.parse::<u64>().ok()
            })
            .sum();
        pages.saturating_mul(page)
    }

    fn end(&self) {
        if let Some(group) = self.group {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.end();
    }
}
