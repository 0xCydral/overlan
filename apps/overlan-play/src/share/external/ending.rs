//! Ending the shared program together with the sharing.
//!
//! The app's "Close game" reaches this process only: sharing opens no window
//! that could be closed, so the app writes [`CLOSE_LINE`] to its input. The
//! program is then asked to close its own window, as its user would do, so
//! that it finishes what it is saving. Whatever ends the sharing (an error
//! too) ends the program the same way; on Windows a job object takes it along
//! even when this process is ended from outside.

// Used by the Windows host only; tested everywhere.
#![cfg_attr(not(windows), allow(dead_code))]

use std::io::{BufRead, BufReader, Read};
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The line that asks for the end: `play/close.rs` in the app writes it.
const CLOSE_LINE: &str = "close";
/// How long the program may take to close. The app ends this process 5 s
/// after it asked, so this has to be over before.
const PATIENCE: Duration = Duration::from_secs(4);
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// Whether the app asked for the end.
#[derive(Debug, Clone, Default)]
pub(super) struct CloseRequest(Arc<AtomicBool>);

impl CloseRequest {
    /// Listens to `input` on a thread of its own. Its end means nothing: the
    /// game goes on when the app is closed.
    pub(super) fn listen(input: impl Read + Send + 'static) -> Self {
        let request = Self::default();
        let asked = request.clone();
        std::thread::spawn(move || {
            let lines = BufReader::new(input).lines().map_while(Result::ok);
            for line in lines {
                if line.trim() == CLOSE_LINE {
                    asked.0.store(true, Ordering::Relaxed);
                }
            }
        });
        request
    }

    pub(super) fn asked(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Closes `child`: `ask` asks it (false: nothing heard it yet, so it is
/// asked again), and it is ended when it is still there after `patience`.
fn end(child: &mut Child, patience: Duration, mut ask: impl FnMut() -> bool) {
    let start = Instant::now();
    let mut heard = false;
    while matches!(child.try_wait(), Ok(None)) {
        if start.elapsed() >= patience {
            tracing::warn!("the shared program did not close: ending it");
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        heard = heard || ask();
        std::thread::sleep(LOOK_EVERY);
    }
}

/// The shared program, which ends with this value.
#[cfg(windows)]
#[derive(Debug)]
pub(super) struct Program {
    child: Child,
    /// Ends the program when this process does not get to do it.
    _job: Option<crate::session::Job>,
}

#[cfg(windows)]
impl Program {
    pub(super) fn new(child: Child) -> Self {
        let job = crate::session::Job::new();
        if let Some(job) = &job {
            job.adopt(&child);
        }
        Self { child, _job: job }
    }
}

#[cfg(windows)]
impl std::ops::Deref for Program {
    type Target = Child;

    fn deref(&self) -> &Child {
        &self.child
    }
}

#[cfg(windows)]
impl std::ops::DerefMut for Program {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

#[cfg(windows)]
impl Drop for Program {
    fn drop(&mut self) {
        let process = self.child.id();
        end(&mut self.child, PATIENCE, || super::window::close(process));
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn wait_until(mut done: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while !done() {
            if start.elapsed() > Duration::from_secs(10) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    #[test]
    fn only_the_apps_word_asks_for_the_end() -> std::io::Result<()> {
        let (reader, mut writer) = std::io::pipe()?;
        let request = CloseRequest::listen(reader);
        writeln!(writer, "something else")?;
        std::thread::sleep(Duration::from_millis(50));
        assert!(!request.asked());
        writeln!(writer, "{CLOSE_LINE}")?;
        assert!(wait_until(|| request.asked()));
        Ok(())
    }

    #[test]
    fn the_app_closing_does_not_end_the_game() {
        let request = CloseRequest::listen(std::io::empty());
        // The listening thread lets go of its half once the input ended.
        assert!(wait_until(|| Arc::strong_count(&request.0) == 1));
        assert!(!request.asked());
    }

    #[cfg(unix)]
    fn sleeper() -> std::io::Result<Child> {
        std::process::Command::new("sleep").arg("60").spawn()
    }

    #[cfg(unix)]
    #[test]
    fn a_program_is_asked_until_it_hears_and_then_given_time() -> std::io::Result<()> {
        use std::os::unix::process::ExitStatusExt as _;
        let mut child = sleeper()?;
        let process = child.id().to_string();
        let mut asked = 0;
        end(&mut child, Duration::from_secs(20), || {
            asked += 1;
            // No window yet the first two times.
            asked == 3
                && std::process::Command::new("kill")
                    .args(["-TERM", &process])
                    .status()
                    .is_ok_and(|s| s.success())
        });
        assert_eq!(asked, 3, "not asked again once it heard");
        assert_eq!(child.wait()?.signal(), Some(15), "it closed by itself");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_does_not_close_is_ended() -> std::io::Result<()> {
        use std::os::unix::process::ExitStatusExt as _;
        let mut child = sleeper()?;
        end(&mut child, Duration::from_millis(200), || true);
        assert_eq!(child.wait()?.signal(), Some(9));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn the_job_ends_a_program_nobody_could_ask() -> std::io::Result<()> {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()?;
        let job = crate::session::Job::new();
        if let Some(job) = &job {
            job.adopt(&child);
        }
        drop(job);
        assert!(wait_until(|| !matches!(child.try_wait(), Ok(None))));
        Ok(())
    }
}
