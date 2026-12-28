use std::collections::BTreeMap;

use rustix::process::{Pid, Resource, Rlimit, Signal, kill_process_group, prlimit};

use crate::machines::{pages, stat};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Used {
    pub memory: u64,
    pub ticks: u64,
}

pub(crate) fn used(groups: &[Pid]) -> BTreeMap<i32, Used> {
    let mut all: BTreeMap<i32, Used> = groups
        .iter()
        .map(|group| (group.as_raw_nonzero().get(), Used::default()))
        .collect();
    if all.is_empty() {
        return all;
    }
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return all;
    };
    for one in processes.flatten() {
        let Ok(said) = std::fs::read_to_string(one.path().join("stat")) else {
            continue;
        };
        let Some((group, ticks)) = stat(&said) else {
            continue;
        };
        let Some(used) = all.get_mut(&group) else {
            continue;
        };
        used.ticks += ticks;
        let held = std::fs::read_to_string(one.path().join("statm")).unwrap_or_default();
        used.memory += pages(&held).unwrap_or_default();
    }
    all
}

pub(crate) fn bound(group: Pid, memory: u64, file: Option<u64>) {
    let to = |most| Rlimit {
        current: Some(most),
        maximum: Some(most),
    };
    let _ = prlimit(Some(group), Resource::Data, to(memory.saturating_mul(4)));
    let _ = prlimit(Some(group), Resource::Core, to(0));
    if let Some(most) = file {
        let _ = prlimit(Some(group), Resource::Fsize, to(most));
    }
}

#[derive(Debug)]
pub(crate) struct Group(pub Pid);

impl Group {
    pub fn of(child: &tokio::process::Child) -> Option<Self> {
        let id = child.id().and_then(|id| i32::try_from(id).ok());
        id.and_then(Pid::from_raw).map(Self)
    }
    pub fn tell(&self, signal: Signal) {
        let _ = kill_process_group(self.0, signal);
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.tell(Signal::KILL);
    }
}
