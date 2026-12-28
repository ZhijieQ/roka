use std::time::Instant;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Busy {
    pub cores: usize,
    pub processors: f64,
    pub memory: u64,
    pub memory_of_programs: u64,
    pub memory_most: u64,
    pub asked: u64,
    pub answering: u32,
}

pub(crate) fn stat(said: &str) -> Option<(i32, u64)> {
    let (_, rest) = said.rsplit_once(')')?;
    let mut words = rest.split_whitespace().skip(2);
    let group = words.next()?.parse().ok()?;
    let ticks = words.skip(8).take(2);
    let ticks = ticks.map(|n| n.parse::<u64>().ok()).sum::<Option<u64>>()?;
    Some((group, ticks))
}

pub(crate) fn pages(statm: &str) -> Option<u64> {
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages.saturating_mul(rustix::param::page_size() as u64))
}

pub(crate) fn own_memory() -> u64 {
    let said = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    pages(&said).unwrap_or_default()
}

fn own_ticks() -> u64 {
    let said = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    stat(&said).map_or(0, |(_, ticks)| ticks)
}

pub(crate) fn has_memory() -> u64 {
    let said = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let all = said
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |kb| kb.saturating_mul(1024));
    let bound = std::fs::read_to_string("/sys/fs/cgroup/memory.max").unwrap_or_default();
    match bound.trim().parse::<u64>() {
        Ok(bound) if all == 0 || bound < all => bound,
        _ => all,
    }
}

pub(crate) struct Meter {
    at: Instant,
    ticks: u64,
    asked: u64,
}

impl Meter {
    pub fn new() -> Self {
        Self {
            at: Instant::now(),
            ticks: own_ticks(),
            asked: 0,
        }
    }

    pub fn since(&mut self, of_programs: u64, asked: u64) -> (f64, u64) {
        let passed = self.at.elapsed().as_secs_f64();
        let ticks = own_ticks().saturating_add(of_programs);
        let used = ticks.saturating_sub(self.ticks) as f64;
        let used = used / rustix::param::clock_ticks_per_second() as f64;
        let came = asked.saturating_sub(self.asked) as f64;
        *self = Self {
            at: Instant::now(),
            ticks,
            asked,
        };
        if passed <= 0.0 {
            return (0.0, 0);
        }
        (used / passed, (came * 60.0 / passed).round() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_anything_in_it_is_read_past() {
        let said = "42 (a) b (c) S 1 77 42 0 -1 4194560 1 2 3 4 150 25 0 0 20 0 1 0 100";
        assert_eq!(stat(said), Some((77, 175)));
        assert_eq!(
            pages("10 3 1 0 0 0 0"),
            Some(3 * rustix::param::page_size() as u64)
        );
    }
}
