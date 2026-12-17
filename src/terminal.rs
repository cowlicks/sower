//! What the user sees. It all goes to stderr, leaving stdout for programs.

use std::{
    collections::VecDeque,
    io::IsTerminal,
    time::{Duration, Instant},
};

/// Lines of text, below which one line shows the current state.
#[derive(Debug)]
pub(crate) struct Terminal {
    /// Otherwise the state is not shown, as it could not be replaced.
    is_terminal: bool,
}

impl Terminal {
    pub(crate) fn new() -> Self {
        Self {
            is_terminal: std::io::stderr().is_terminal(),
        }
    }

    /// Add a line.
    pub(crate) fn print(&self, line: &str) {
        self.clear_state();
        eprintln!("{line}");
    }

    /// Replace the state.
    pub(crate) fn show_state(&self, state: &str) {
        if self.is_terminal {
            self.clear_state();
            eprint!("{state}");
        }
    }

    fn clear_state(&self) {
        if self.is_terminal {
            eprint!("\r\x1b[K");
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.clear_state();
    }
}

/// How far something is, and how fast it is going.
#[derive(Debug)]
pub(crate) struct Progress {
    total_bytes: u64,
    /// Recent states, oldest first.
    samples: VecDeque<(Instant, u64)>,
}

impl Progress {
    /// What the speed is the average of.
    const SPEED_PERIOD: Duration = Duration::from_secs(3);

    pub(crate) fn new(total_bytes: u64) -> Self {
        Self {
            total_bytes,
            samples: VecDeque::new(),
        }
    }

    /// Such as `45% of 27.0 MB, 3.1 MB/s`.
    pub(crate) fn describe(&mut self, done_bytes: u64, now: Instant) -> String {
        self.samples.push_back((now, done_bytes));
        while let Some((second_oldest, _)) = self.samples.get(1)
            && now.duration_since(*second_oldest) >= Self::SPEED_PERIOD
        {
            self.samples.pop_front();
        }
        let (oldest, bytes_then) = self.samples[0];
        let seconds = now.duration_since(oldest).as_secs_f64();
        let bytes_per_second = if seconds > 0.0 {
            (done_bytes.saturating_sub(bytes_then) as f64 / seconds) as u64
        } else {
            0
        };
        format!(
            "{}% of {}, {}/s",
            percent(done_bytes, self.total_bytes),
            human_bytes(self.total_bytes),
            human_bytes(bytes_per_second)
        )
    }
}

/// Rounded down, so that 100 means all of it.
pub(crate) fn percent(part: u64, whole: u64) -> u64 {
    if whole == 0 {
        return 100;
    }
    (u128::from(part) * 100 / u128::from(whole)) as u64
}

pub(crate) fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut amount = bytes as f64 / 1000.0;
    let mut unit = 0;
    // 999.95 would be shown as 1000.0.
    while amount >= 999.95 && unit + 1 < UNITS.len() {
        amount /= 1000.0;
        unit += 1;
    }
    format!("{amount:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn bytes_are_readable() {
        for (bytes, expected) in [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1.0 kB"),
            (999_949, "999.9 kB"),
            (999_999, "1.0 MB"),
            (27_040_000, "27.0 MB"),
            (u64::MAX, "18446.7 PB"),
        ] {
            assert_eq!(human_bytes(bytes), expected);
        }
    }

    #[test]
    fn only_everything_is_100_percent() {
        assert_eq!(percent(999, 1000), 99);
        assert_eq!(percent(1000, 1000), 100);
        assert_eq!(percent(0, 0), 100);
    }

    #[test]
    fn speed_is_of_the_last_few_seconds() {
        let start = Instant::now();
        let mut progress = Progress::new(10_000);
        let mut describe =
            |second, done_bytes| progress.describe(done_bytes, start + Duration::from_secs(second));
        assert_eq!(describe(0, 0), "0% of 10.0 kB, 0 B/s");
        assert_eq!(describe(1, 100), "1% of 10.0 kB, 100 B/s");
        assert_eq!(describe(3, 3000), "30% of 10.0 kB, 1.0 kB/s");
        assert_eq!(describe(6, 3000), "30% of 10.0 kB, 0 B/s");
    }
}
