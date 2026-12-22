//! A second copy of the game's core that plays the future for run-ahead.
//!
//! Run-ahead (see `crate::runahead`) shows the picture of a frame or two
//! ahead of the real game. Doing it in the real core, by saving its state,
//! running ahead and loading the state back, disturbs what a state does not
//! hold (many cores' sound filters, some cores' video caches): the sound
//! then crackles and the game itself drifts. So the real core is never
//! touched: after each real frame its state is copied into this second
//! core, which runs the extra frames and hands back only the picture. The
//! real game runs exactly as it would without run-ahead; the second core's
//! sound is thrown away.
//!
//! The second core is a private copy of the library file (a core keeps
//! global state, so two instances need two mappings) running on a thread of
//! its own, whose [`host`] state is its own (see [`super::pair`], which does
//! the same for the DS).

#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::ffi::c_uint;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};

use super::core::Libretro;
use super::host::{self, Frame};
use crate::pad::Pad;

/// How long the real thread waits for the other core before giving up
/// (a stuck core must not freeze the game).
const PATIENCE: Duration = Duration::from_secs(2);

/// What the second core needs to start.
#[derive(Debug, Clone)]
pub(crate) struct Config {
    pub(crate) core: PathBuf,
    pub(crate) game: PathBuf,
    pub(crate) system_dir: PathBuf,
    pub(crate) options: BTreeMap<String, String>,
    /// The devices plugged into the ports of the real core.
    pub(crate) plugs: Vec<(usize, c_uint)>,
}

enum Job {
    /// Run frames ahead of a state and show the last picture.
    Look {
        state: Vec<u8>,
        inputs: [Pad; host::MAX_PORTS],
        frames: u32,
        /// New devices on the ports, when they changed.
        plugs: Option<Vec<(usize, c_uint)>>,
        /// A buffer for the picture.
        pixels: Vec<u32>,
    },
    /// Measure how many frames the game takes to show a button: run from
    /// a state with `held` and with `pressed`; the first picture that
    /// differs says it.
    Probe {
        state: Vec<u8>,
        held: [Pad; host::MAX_PORTS],
        pressed: [Pad; host::MAX_PORTS],
        frames: u32,
    },
}

enum Done {
    Look {
        /// The state was loaded.
        ok: bool,
        state: Vec<u8>,
        /// The picture of the last frame, when the core drew one.
        frame: Option<Frame>,
        /// The picture buffer when there was no picture.
        pixels: Vec<u32>,
    },
    Probe {
        state: Vec<u8>,
        /// The first frame whose picture differs, if any did.
        lag: Option<u32>,
    },
}

/// The second core, running on its own thread.
#[derive(Debug)]
pub(crate) struct Shadow {
    jobs: Option<Sender<Job>>,
    done: Receiver<Done>,
    thread: Option<JoinHandle<()>>,
    /// The folder with this copy of the core.
    dir: PathBuf,
    /// Buffers coming back from the thread, reused.
    state: Vec<u8>,
    pixels: Vec<u32>,
    plugs: Vec<(usize, c_uint)>,
    /// A job is out and not yet answered (the thread is stuck).
    stuck: bool,
    /// Still loading.
    starting: Option<Receiver<Result<()>>>,
    /// A probe is under way.
    probing: bool,
    probes: Vec<Option<u32>>,
    spare: Vec<u8>,
}

impl Shadow {
    /// Starts loading the second core with the game (on its own thread, so
    /// the game does not stop meanwhile); it is in the same place as the real
    /// one once the first state is loaded into it. [`ready`](Self::ready) tells
    /// when it can be used.
    pub(crate) fn start(config: &Config) -> Result<Self> {
        sweep_leftovers();
        let dir = std::env::temp_dir().join(format!("overlan-play-{}-shadow", std::process::id()));
        let (jobs, job_rx) = mpsc::channel::<Job>();
        let (done_tx, done) = mpsc::channel::<Done>();
        let (ready_tx, ready) = mpsc::channel::<Result<()>>();
        let worker = Worker {
            dir: dir.clone(),
            core: config.core.clone(),
            game: config.game.clone(),
            system_dir: config.system_dir.clone(),
            options: config.options.clone(),
            plugs: config.plugs.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("run-ahead".into())
            // Some cores need more than a thread's default stack.
            .stack_size(8 << 20)
            .spawn(move || worker.run(&job_rx, &done_tx, &ready_tx))
            .context("cannot start the run-ahead thread")?;
        Ok(Self {
            jobs: Some(jobs),
            done,
            thread: Some(thread),
            dir,
            state: Vec::new(),
            pixels: Vec::new(),
            plugs: config.plugs.clone(),
            stuck: false,
            starting: Some(ready),
            probing: false,
            probes: Vec::new(),
            spare: Vec::new(),
        })
    }

    /// Whether the second core is loaded: `None` while it still loads.
    pub(crate) fn ready(&mut self) -> Option<Result<()>> {
        let starting = self.starting.as_ref()?;
        match starting.try_recv() {
            Ok(result) => {
                self.starting = None;
                Some(result)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.starting = None;
                Some(Err(anyhow!("the second core stopped while starting")))
            }
        }
    }

    /// Loads `state` (the real core's, after its frame) into the second
    /// core, runs `frames` frames with `inputs` and returns the last picture.
    /// `None` when it failed (the player then sees the real picture).
    /// `plugs` are the devices the real core has on its ports now.
    pub(crate) fn look_ahead(
        &mut self,
        state: &[u8],
        inputs: [Pad; host::MAX_PORTS],
        frames: u32,
        plugs: &[(usize, c_uint)],
    ) -> Option<Frame> {
        if self.stuck {
            return None;
        }
        let mut buffer = std::mem::take(&mut self.state);
        buffer.clear();
        buffer.extend_from_slice(state);
        let changed = (self.plugs != plugs).then(|| plugs.to_vec());
        if changed.is_some() {
            self.plugs = plugs.to_vec();
        }
        let job = Job::Look {
            state: buffer,
            inputs,
            frames,
            plugs: changed,
            pixels: std::mem::take(&mut self.pixels),
        };
        self.jobs.as_ref()?.send(job).ok()?;
        loop {
            match self.done.recv_timeout(PATIENCE) {
                Ok(Done::Look {
                    ok,
                    state,
                    frame,
                    pixels,
                }) => {
                    self.state = state;
                    if frame.is_none() {
                        self.pixels = pixels;
                    }
                    return if ok { frame } else { None };
                }
                // An earlier probe finished first.
                Ok(Done::Probe { state, lag }) => {
                    self.probing = false;
                    self.probes.push(lag);
                    self.spare = state;
                }
                Err(_) => {
                    self.stuck = true;
                    return None;
                }
            }
        }
    }

    /// Asks how many frames the game takes to show a button, without
    /// waiting: from `state`, with the buttons `held` and with `pressed`
    /// instead, the first of `frames` pictures that differs. The answer comes
    /// with a later call of [`take_probes`](Self::take_probes). One at a time.
    pub(crate) fn probe(
        &mut self,
        state: &[u8],
        held: [Pad; host::MAX_PORTS],
        pressed: [Pad; host::MAX_PORTS],
        frames: u32,
    ) {
        if self.stuck || self.probing {
            return;
        }
        let mut buffer = std::mem::take(&mut self.spare);
        buffer.clear();
        buffer.extend_from_slice(state);
        let job = Job::Probe {
            state: buffer,
            held,
            pressed,
            frames,
        };
        if self.jobs.as_ref().is_some_and(|jobs| jobs.send(job).is_ok()) {
            self.probing = true;
        }
    }

    /// The answers to probes that have come in (`None`: no picture differed).
    pub(crate) fn take_probes(&mut self) -> Vec<Option<u32>> {
        while let Ok(done) = self.done.try_recv() {
            match done {
                Done::Probe { state, lag } => {
                    self.probing = false;
                    self.probes.push(lag);
                    self.spare = state;
                }
                // Only a look-ahead call waits for these.
                Done::Look { .. } => {}
            }
        }
        std::mem::take(&mut self.probes)
    }

    /// Whether a probe is under way.
    pub(crate) fn is_probing(&self) -> bool {
        self.probing
    }

    /// Gives a picture buffer back to be reused for the next picture.
    pub(crate) fn recycle(&mut self, pixels: Vec<u32>) {
        if self.pixels.capacity() < pixels.capacity() {
            self.pixels = pixels;
        }
    }

    /// Whether the second core stopped answering.
    pub(crate) fn is_stuck(&self) -> bool {
        self.stuck
    }
}

impl Drop for Shadow {
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Some(thread) = self.thread.take()
            && !self.stuck
        {
            let _ = thread.join();
        }
        if !self.stuck {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Whether `name` in the temporary folder is a run's folder of core copies:
/// a second core's here, or the linked consoles' (see [`super::pair`]).
fn holds_cores(name: &str) -> bool {
    let run = name.strip_prefix("overlan-play-");
    run.map(|run| run.strip_suffix("-shadow").unwrap_or(run))
        .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
}

/// Removes the folders of core copies of earlier runs that did not end cleanly.
/// The folder of a run still going is kept: Windows refuses to delete a
/// loaded library, so its removal fails harmlessly.
pub(super) fn sweep_leftovers() {
    let own = format!("overlan-play-{}", std::process::id());
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        // Not one another run is creating right now.
        let settled = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > Duration::from_secs(60)));
        let ours = name.strip_suffix("-shadow").unwrap_or(name) == own;
        if settled && !ours && holds_cores(name) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

struct Worker {
    dir: PathBuf,
    core: PathBuf,
    game: PathBuf,
    system_dir: PathBuf,
    options: BTreeMap<String, String>,
    plugs: Vec<(usize, c_uint)>,
}

impl Worker {
    /// Copies the core library (so this is a second instance) and loads the
    /// game in it.
    fn open(&self) -> Result<Libretro> {
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("cannot create {}", self.dir.display()))?;
        let name = self
            .core
            .file_name()
            .map_or_else(|| "core.dll".into(), std::ffi::OsStr::to_os_string);
        let copy = self.dir.join(name);
        std::fs::copy(&self.core, &copy)
            .with_context(|| format!("cannot copy the core to {}", copy.display()))?;
        let (core, _info, _av) = Libretro::open(&copy, &self.game, |_| Ok(()))?;
        Ok(core)
    }

    fn run(self, jobs: &Receiver<Job>, done: &Sender<Done>, ready: &Sender<Result<()>>) {
        // Its own save folder: a speculative copy must never write the
        // player's saves (some cores write their own files there).
        host::reset(&self.system_dir, &self.dir, "Shadow", self.options.clone());
        let mut core = match self.open() {
            Ok(core) => {
                let _ = ready.send(Ok(()));
                core
            }
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        for &(port, device) in &self.plugs {
            core.plug(port, device);
        }
        while let Ok(job) = jobs.recv() {
            let reply = match job {
                Job::Look {
                    state,
                    inputs,
                    frames,
                    plugs,
                    pixels,
                } => {
                    if let Some(plugs) = &plugs {
                        for &(port, device) in plugs {
                            core.plug(port, device);
                        }
                    }
                    look(&mut core, state, inputs, frames, pixels)
                }
                Job::Probe {
                    state,
                    held,
                    pressed,
                    frames,
                } => {
                    let a = pictures(&mut core, &state, held, frames);
                    let b = pictures(&mut core, &state, pressed, frames);
                    let lag = a
                        .iter()
                        .zip(&b)
                        .position(|(x, y)| x != y)
                        .and_then(|i| u32::try_from(i).ok());
                    Done::Probe { state, lag }
                }
            };
            if done.send(reply).is_err() {
                break;
            }
        }
    }
}

/// Runs `frames` frames from `state` with `inputs`; the picture of each.
fn pictures(core: &mut Libretro, state: &[u8], inputs: [Pad; host::MAX_PORTS], frames: u32) -> Vec<u64> {
    let mut hashes = Vec::new();
    if !core.load_state(state) {
        return hashes;
    }
    host::with(|h| h.inputs = inputs);
    let mut last = 0;
    for _ in 0..frames {
        host::with(|h| h.frame_ready = false);
        core.run();
        last = host::with(|h| {
            h.audio.clear();
            if h.frame_ready {
                crate::runahead::picture_hash(&h.frame)
            } else {
                last
            }
        });
        hashes.push(last);
    }
    hashes
}

/// Loads `state`, runs `frames` frames with `inputs` and takes the picture.
fn look(
    core: &mut Libretro,
    state: Vec<u8>,
    inputs: [Pad; host::MAX_PORTS],
    frames: u32,
    pixels: Vec<u32>,
) -> Done {
    let ok = core.load_state(&state);
    let mut pixels = pixels;
    host::with(|h| {
        h.inputs = inputs;
        h.frame_ready = false;
        std::mem::swap(&mut h.frame.pixels, &mut pixels);
    });
    if ok {
        for _ in 0..frames {
            core.run();
        }
    }
    let (frame, pixels) = host::with(|h| {
        h.audio.clear();
        h.outbox.clear();
        h.av_info = None;
        h.geometry = None;
        if h.frame_ready {
            h.frame_ready = false;
            let frame = Frame {
                width: h.frame.width,
                height: h.frame.height,
                pixels: std::mem::take(&mut h.frame.pixels),
            };
            (Some(frame), Vec::new())
        } else {
            (None, std::mem::take(&mut h.frame.pixels))
        }
    });
    Done::Look {
        ok,
        state,
        frame,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_folders_of_core_copies_are_swept() {
        for name in ["overlan-play-123", "overlan-play-123-shadow"] {
            assert!(holds_cores(name), "{name}");
        }
        for name in [
            "overlan-play-",
            "overlan-play--shadow",
            "overlan-play-settings-123",
            "overlan-play-save-shadow",
            "overlan-123",
        ] {
            assert!(!holds_cores(name), "{name}");
        }
    }
}
