//! One video stream per host. The only replaceable item is an unencoded
//! picture: once encoded, later H.264 deltas can depend on it.

use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use anyhow::Result;

use super::encoder::VideoEncoder;
use super::stats::Timing;
use super::wire::{self, Picture};
use super::{exact, video};
use crate::libretro::host::Frame;

/// About two seconds of video for NACKs.
const KEEP_FRAMES: usize = 120;
type Datagrams = Arc<Vec<Vec<u8>>>;

#[derive(Debug)]
pub(super) struct Raw {
    pub frame: Arc<Frame>,
    pub exact: bool,
    pub aspect: f32,
    pub scale: f64,
    pub group: usize,
    pub submitted: Instant,
    /// Only the seated viewer holds a strong reference. Even a replacement
    /// at the same address must wait for its own first key picture.
    pub viewers: Vec<Weak<SocketAddr>>,
}

#[derive(Debug, Default)]
pub(super) struct VideoFigures {
    pub pictures: u32,
    pub replaced: u32,
    pub keys: u32,
    pub exact: u32,
    pub fallbacks: u32,
    pub bytes: u64,
    pub encode: Timing,
    pub submit_to_sent: Timing,
    pub encoder: String,
    pub parity_group: usize,
}

#[derive(Debug, Default)]
struct State {
    pending: Option<Raw>,
    request: bool,
    stopped: bool,
    sent: VecDeque<(u32, bool, Datagrams)>,
    pictures: u32,
    last_key: Option<(Instant, Instant)>,
    figures: VideoFigures,
}

#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    ready: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn next(&self) -> Option<(Raw, bool)> {
        let mut state = self
            .ready
            .wait_while(self.lock(), |s| !s.stopped && s.pending.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        if state.stopped {
            return None;
        }
        Some((state.pending.take()?, std::mem::take(&mut state.request)))
    }
}

#[derive(Debug, Default)]
pub(super) struct VideoSender {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<Result<()>>>,
}

impl VideoSender {
    pub(super) fn submit(&mut self, socket: &UdpSocket, raw: Raw, key: bool) -> Result<()> {
        if self.worker.is_none() {
            let socket = socket.try_clone()?;
            let shared = Arc::clone(&self.shared);
            self.worker = Some(
                thread::Builder::new()
                    .name("share-video".into())
                    .spawn(move || run(&shared, &socket))?,
            );
        }
        let mut state = self.shared.lock();
        state.request |= key;
        let replaced = state.pending.replace(raw);
        state.figures.replaced += u32::from(replaced.is_some());
        drop(state);
        self.shared.ready.notify_one();
        Ok(())
    }

    /// Check even on audio-only ticks. Never join a running encoder here.
    pub(super) fn check(&mut self) -> Result<()> {
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(worker) = self.worker.take()
        {
            // The integrated host continues after an error. Don't replay
            // stale pending work when it restarts with a fresh encoder.
            let pending = self.shared.lock().pending.take();
            drop(pending);
            worker
                .join()
                .map_err(|_| std::io::Error::other("video worker panicked"))??;
        }
        Ok(())
    }

    pub(super) fn retry_key(&self) -> bool {
        let state = self.shared.lock();
        state.request && state.pending.is_none()
    }

    /// Pictures sent since the last poll and the most recent key's
    /// submission and send times. No media waits for this readback.
    pub(super) fn progress(&self) -> (u32, Option<(Instant, Instant)>) {
        let mut state = self.shared.lock();
        (std::mem::take(&mut state.pictures), state.last_key.take())
    }

    pub(super) fn figures(&self) -> VideoFigures {
        std::mem::take(&mut self.shared.lock().figures)
    }

    pub(super) fn cached(&self, frame: u32, bound: bool) -> Option<Datagrams> {
        self.shared
            .lock()
            .sent
            .iter()
            .find(|(id, exact, _)| *id == frame && (!exact || bound))
            .map(|(_, _, packets)| Arc::clone(packets))
    }
}

impl Drop for VideoSender {
    fn drop(&mut self) {
        self.shared.lock().stopped = true;
        self.shared.ready.notify_one();
        if let Some(worker) = self.worker.take() {
            match worker.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "video worker stopped"),
                Err(_) => tracing::warn!("video worker panicked"),
            }
        }
    }
}

fn run(shared: &Shared, socket: &UdpSocket) -> Result<()> {
    // Media Foundation initializes COM on this thread. Neither encoder
    // creation, fallback nor destruction crosses a thread boundary.
    let mut encoder = None;
    let mut id = shared.lock().sent.back().map_or(0, |(id, _, _)| *id);
    let mut need_idr = false;
    let mut cooldown = 0;
    while let Some((raw, request)) = shared.next() {
        if raw.viewers.iter().all(|addr| addr.strong_count() == 0) {
            continue;
        }
        let frame = &raw.frame;
        let begun = Instant::now();
        let probe = raw.exact && cooldown == 0;
        let rgb = if probe {
            let size = (frame.width, frame.height);
            let bps = video::bits_per_second(size, raw.scale);
            exact::encode(frame, exact::budget(bps))
        } else {
            None
        };
        let exact = rgb.is_some();
        let (stream, key, label) = if let Some(bytes) = rgb {
            need_idr = true;
            (bytes, true, "Exact RGB")
        } else {
            if probe || need_idr {
                // Stay on H.264 for at least half a second at 60 Hz.
                // A noisy scene must not cause repeated keyframe bursts.
                cooldown = 30;
            } else if cooldown > 0 {
                cooldown -= 1;
            }
            encoder = VideoEncoder::for_frame(encoder, frame, raw.scale)?;
            let Some(codec) = &mut encoder else {
                shared.lock().request |= request || need_idr;
                continue;
            };
            let (stream, key) = codec.encode(frame, request || need_idr)?;
            if need_idr && (!key || stream.is_empty()) {
                shared.lock().request = true;
                continue;
            }
            need_idr = false;
            (stream, key, codec.label())
        };
        let took = begun.elapsed();
        {
            let mut state = shared.lock();
            state.figures.encode.add(took);
            state.figures.fallbacks += u32::from(probe && !exact);
            if state.figures.encoder != label {
                label.clone_into(&mut state.figures.encoder);
            }
            // A new request during this encode belongs to the next raw
            // picture. Never clear it on completion of the previous key.
            state.request |= request && (!key || stream.is_empty());
        }
        if stream.is_empty() {
            continue;
        }
        id = id.wrapping_add(1);
        let coding = if exact {
            wire::Coding::Exact
        } else {
            wire::Coding::H264 { key }
        };
        publish(shared, socket, &raw, id, coding, &stream);
    }
    Ok(())
}

fn publish(shared: &Shared, socket: &UdpSocket, raw: &Raw, id: u32, coding: wire::Coding, stream: &[u8]) {
    let exact = matches!(coding, wire::Coding::Exact);
    let key = !matches!(coding, wire::Coding::H264 { key: false });
    let group = if key { raw.group.div_ceil(2) } else { raw.group };
    let parity = wire::parity_for(stream.len().div_ceil(wire::CHUNK), group);
    let picture = picture(&raw.frame, raw.aspect, coding);
    let packets = Arc::new(wire::fragments(
        id,
        coding,
        picture,
        wire::wall_ms(),
        stream,
        parity,
    ));
    // A NACK can arrive before the last datagram goes out.
    let evicted = {
        let mut state = shared.lock();
        state.sent.push_back((id, exact, Arc::clone(&packets)));
        if state.sent.len() > KEEP_FRAMES {
            state.sent.pop_front()
        } else {
            None
        }
    };
    drop(evicted);
    let mut bytes = 0;
    for packet in packets.iter() {
        for viewer in &raw.viewers {
            if let Some(addr) = viewer.upgrade()
                && let Ok(n) = socket.send_to(packet, *addr)
            {
                bytes += n as u64;
            }
        }
    }
    let sent = Instant::now();
    let mut state = shared.lock();
    if bytes == 0 {
        // All recipients left or every send failed. No viewer has
        // this reference picture; resume with a key rather than a delta.
        state.request = true;
        return;
    }
    state
        .figures
        .submit_to_sent
        .add(sent.duration_since(raw.submitted));
    if key {
        state.last_key = Some((raw.submitted, sent));
        state.figures.keys += 1;
    }
    state.pictures += 1;
    state.figures.pictures += 1;
    state.figures.exact += u32::from(exact);
    state.figures.bytes += bytes;
    state.figures.parity_group = group;
}

fn picture(frame: &Frame, aspect: f32, coding: wire::Coding) -> Picture {
    let aspect = if aspect > 0.0 {
        aspect
    } else {
        #[allow(clippy::cast_precision_loss)] // picture sizes are small
        let ratio = frame.width as f32 / frame.height.max(1) as f32;
        ratio
    };
    // Only H.264 crops to even dimensions for its chroma planes.
    let mask = if matches!(coding, wire::Coding::Exact) {
        u32::MAX
    } else {
        !1
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a small positive ratio
    let picture = Picture {
        width: u16::try_from(frame.width & mask).unwrap_or(u16::MAX),
        height: u16::try_from(frame.height & mask).unwrap_or(u16::MAX),
        aspect_milli: (aspect * 1000.0).round() as u16,
    };
    picture
}
