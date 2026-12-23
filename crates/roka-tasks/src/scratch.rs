use std::path::{Path, PathBuf};

use futures_util::{Stream, StreamExt};
use roka_core::{Refusal, Result};
use tokio::io::AsyncWriteExt;

use crate::Job;

/// A folder of a task's own for what it needs on a disk while it runs: a large file fetched, what another program makes of it. It
/// holds so many bytes at most, and is gone with all in it when this goes, however the task ends. It is where the machine keeps
/// what is temporary (`TMPDIR`), which has to be a disk and not memory where large things come.
#[derive(Debug)]
pub struct Scratch {
    folder: tempfile::TempDir,
    most: u64,
}

impl Job {
    /// A folder for this task that holds `most` bytes at most ([`Scratch`]).
    pub fn scratch(&self, most: u64) -> Result<Scratch> {
        let folder = tempfile::Builder::new().prefix(self.name()).tempdir()?;
        Ok(Scratch { folder, most })
    }
}

fn full() -> roka_core::Error {
    Refusal::new(422, "scratch_full").into()
}

impl Scratch {
    pub fn path(&self) -> &Path {
        self.folder.path()
    }

    /// How many bytes it may hold.
    pub fn most(&self) -> u64 {
        self.most
    }

    /// How many bytes are in it.
    pub fn size(&self) -> std::io::Result<u64> {
        let (mut size, mut folders) = (0, vec![self.path().to_owned()]);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder)? {
                let entry = entry?;
                // One that was there a moment ago may be gone: a program renames what it has finished.
                let Ok(said) = entry.metadata() else { continue };
                if said.is_dir() {
                    folders.push(entry.path());
                } else {
                    size += said.len();
                }
            }
        }
        Ok(size)
    }

    /// Keeps what comes under this name in it: `scratch.put("in.mp4", coming)`, with what `roka::files::read` gives. More than it may
    /// hold is refused (`scratch_full`).
    pub async fn put<B: AsRef<[u8]>>(
        &self,
        name: &str,
        mut coming: impl Stream<Item = std::io::Result<B>> + Unpin,
    ) -> Result<PathBuf> {
        let at = self.path().join(name);
        let mut left = self.most.saturating_sub(self.size()?);
        let mut file = tokio::fs::File::create(&at).await?;
        while let Some(some) = coming.next().await {
            let some = some?;
            left = left
                .checked_sub(some.as_ref().len() as u64)
                .ok_or_else(full)?;
            file.write_all(some.as_ref()).await?;
        }
        file.flush().await?;
        Ok(at)
    }
}
