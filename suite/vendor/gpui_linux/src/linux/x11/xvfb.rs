// Added for docxy (#2325): the X11 tests' private Xvfb, moved out of the clipboard's
// tests (#2282) to be shared.

//! A private X server per test: never the developer's `DISPLAY`, and never one
//! display for two tests, which run in parallel.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

/// A private X server, killed on drop.
pub(crate) struct Xvfb {
    child: Child,
    pub(crate) display: String,
}

impl Xvfb {
    /// A fresh Xvfb on a free display it picks (`-displayfd`). `None`, with
    /// a note, where there is no Xvfb, except under CI, which always has it:
    /// there, a missing one fails the test.
    pub(crate) fn start() -> Option<Self> {
        let spawned = Command::new("Xvfb")
            .args([
                "-displayfd",
                "1",
                "-nolisten",
                "tcp",
                "-screen",
                "0",
                "64x64x24",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(e) => {
                assert!(
                    std::env::var_os("CI").is_none(),
                    "Xvfb is needed under CI: {e}"
                );
                eprintln!("skipped: no Xvfb ({e})");
                return None;
            }
        };
        let mut line = String::new();
        BufReader::new(child.stdout.take()?)
            .read_line(&mut line)
            .ok()?;
        let n: u32 = line.trim().parse().expect("Xvfb printed its display");
        Some(Xvfb {
            child,
            display: format!(":{n}"),
        })
    }
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
