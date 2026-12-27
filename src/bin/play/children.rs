//! Proton helpers can start their own sessions. Adopt orphans so that we can
//! stop precisely our descendants, including processes outside the game group.
use anyhow::{Result, bail};
use rustix::process::{self, Pid, Signal, WaitOptions};
use std::time::{Duration, Instant};

pub(super) fn adopt() -> Result<()> {
    process::set_child_subreaper(Some(Pid::INIT))?;
    Ok(())
}

// Only the main thread spawns children. After the display and game handles
// are retired, no other thread waits, so a listed child PID cannot be reused.
pub(super) fn finish() -> Result<()> {
    let start = Instant::now();
    loop {
        loop {
            match process::wait(WaitOptions::NOHANG) {
                Ok(Some(_)) | Err(rustix::io::Errno::INTR) => continue,
                Ok(None) => break,
                Err(rustix::io::Errno::CHILD) => return Ok(()),
                Err(err) => return Err(err.into()),
            }
        }
        let signal = if start.elapsed() < Duration::from_millis(750) {
            Signal::TERM
        } else {
            Signal::KILL
        };
        let children = std::fs::read_to_string("/proc/thread-self/children")?;
        for child in children.split_whitespace() {
            if let Some(pid) = Pid::from_raw(child.parse()?) {
                match process::kill_process(pid, signal) {
                    Ok(()) | Err(rustix::io::Errno::SRCH) => (),
                    Err(err) => return Err(err.into()),
                }
            }
        }
        if start.elapsed() > Duration::from_secs(3) {
            bail!("Game processes did not stop");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
