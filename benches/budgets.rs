//! Measures the start budget of `docs/brief.md` and fails when it is exceeded.
//!
//! The time from plug to line needs a device, and is measured by
//! `tests/live/measure.sh` on Linux.
#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

const BINARY: &str = env!("CARGO_BIN_EXE_tripplug");
const STARTS: usize = 200;
const MAX_START: Duration = Duration::from_millis(50);

fn main() -> ExitCode {
    let mut starts: Vec<Duration> = (0..STARTS)
        .map(|_| {
            let begin = Instant::now();
            let status = Command::new(BINARY)
                .arg("--version")
                .stdout(Stdio::null())
                .status();
            let took = begin.elapsed();
            if status.is_ok_and(|status| status.success()) {
                took
            } else {
                Duration::MAX
            }
        })
        .collect();
    starts.sort();
    let start = starts[STARTS * 99 / 100];
    let written = writeln!(
        io::stdout().lock(),
        "start, 99th percentile: {start:?}, maximum: {:?}",
        starts[STARTS - 1]
    );
    if written.is_ok() && start < MAX_START {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
