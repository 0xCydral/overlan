//! A network test hook: delays (and optionally jitters or drops) the
//! game's outgoing UDP packets, so two copies of the player on one PC see
//! an internet-like connection. Off unless `OVERLAN_PLAY_TEST_NET` is set,
//! as `delay_ms[,jitter_ms[,loss_percent]]` (one way, this PC's sends).
//!
//! Held packets leave from a thread of their own at the time they are
//! due, like a real link would deliver them, not at the game's next poll.

use std::net::SocketAddr;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ggrs::{Message, NonBlockingSocket, UdpNonBlockingSocket};

/// The game's socket, with the test conditions applied when asked for.
pub(crate) struct Socket {
    inner: Arc<Mutex<UdpNonBlockingSocket>>,
    /// The test conditions and the way to the sending thread, when on.
    test: Option<(Conditions, Sender<Held>)>,
    seed: u64,
}

/// A packet held back: when it leaves, what, where to.
type Held = (Instant, (Message, SocketAddr));

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Conditions {
    delay: Duration,
    jitter: Duration,
    loss: f64,
}

impl Conditions {
    /// The conditions `OVERLAN_PLAY_TEST_NET` asks for, if it is set.
    pub(crate) fn from_env() -> Option<Self> {
        std::env::var("OVERLAN_PLAY_TEST_NET")
            .ok()
            .and_then(|text| parse(&text))
    }

    /// How long a packet is held, or `None` when it is lost.
    pub(crate) fn plan(&self, seed: &mut u64) -> Option<Duration> {
        if random(seed) < self.loss {
            return None;
        }
        Some(self.delay + self.jitter.mul_f64(random(seed)))
    }
}

/// A fraction from 0 to 1 (xorshift: no two packets need unrelated luck).
pub(crate) fn random(seed: &mut u64) -> f64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    #[allow(clippy::cast_precision_loss)] // a fraction is enough
    let fraction = (*seed >> 11) as f64 / (1u64 << 53) as f64;
    fraction
}

/// The seed of the first packet of a socket.
pub(crate) const SEED: u64 = 0x9E37_79B9_7F4A_7C15;

impl Socket {
    pub(crate) fn new(inner: UdpNonBlockingSocket) -> Self {
        Self::with(inner, Conditions::from_env())
    }

    /// The socket with these test conditions (none: a plain socket).
    fn with(inner: UdpNonBlockingSocket, conditions: Option<Conditions>) -> Self {
        let inner = Arc::new(Mutex::new(inner));
        let test = conditions.and_then(|conditions| {
            tracing::warn!(?conditions, "test network conditions on");
            let (sender, held) = mpsc::channel();
            let socket = Arc::clone(&inner);
            std::thread::Builder::new()
                .name("test-net".into())
                .spawn(move || {
                    deliver(&held, |(message, address)| {
                        socket
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .send_to(&message, &address);
                    });
                })
                .map_err(|error| tracing::warn!(%error, "no test network thread"))
                .ok()
                .map(|_| (conditions, sender))
        });
        Self {
            inner,
            test,
            seed: SEED,
        }
    }
}

/// The sending thread: hands each held packet to `send` when it is due, until
/// the sender is gone.
pub(crate) fn deliver<T>(held: &mpsc::Receiver<(Instant, T)>, mut send: impl FnMut(T)) {
    let mut waiting: Vec<(Instant, T)> = Vec::new();
    loop {
        let now = Instant::now();
        // Jitter can put a packet behind a later one: send all that are due.
        let mut index = 0;
        while index < waiting.len() {
            if waiting[index].0 <= now {
                send(waiting.swap_remove(index).1);
            } else {
                index += 1;
            }
        }
        let next = waiting.iter().map(|(due, _)| *due).min();
        let packet = match next {
            Some(due) => held.recv_timeout(due.saturating_duration_since(now)),
            None => held.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match packet {
            Ok(packet) => waiting.push(packet),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn parse(text: &str) -> Option<Conditions> {
    let mut numbers = text.split(',').map(|n| n.trim().parse::<f64>().ok());
    let delay = numbers.next()??;
    let jitter = numbers.next().flatten().unwrap_or(0.0);
    let loss = numbers.next().flatten().unwrap_or(0.0);
    let ms = |v: f64| Duration::from_secs_f64(v.max(0.0) / 1000.0);
    Some(Conditions {
        delay: ms(delay),
        jitter: ms(jitter),
        loss: (loss / 100.0).clamp(0.0, 1.0),
    })
}

impl NonBlockingSocket<SocketAddr> for Socket {
    fn send_to(&mut self, msg: &Message, addr: &SocketAddr) {
        let Some((conditions, sender)) = &self.test else {
            self.inner
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .send_to(msg, addr);
            return;
        };
        if let Some(hold) = conditions.plan(&mut self.seed) {
            // The thread only stops when this socket is dropped.
            let _ = sender.send((Instant::now() + hold, (msg.clone(), *addr)));
        }
    }

    fn receive_all_messages(&mut self) -> Vec<(SocketAddr, Message)> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .receive_all_messages()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_are_read() {
        assert_eq!(
            parse("40"),
            Some(Conditions {
                delay: Duration::from_millis(40),
                jitter: Duration::ZERO,
                loss: 0.0
            })
        );
        assert_eq!(
            parse("25, 10, 5"),
            Some(Conditions {
                delay: Duration::from_millis(25),
                jitter: Duration::from_millis(10),
                loss: 0.05
            })
        );
        assert_eq!(parse("fast"), None);
    }

    struct Bare;
    impl ggrs::Config for Bare {
        type Input = u32;
        type InputPredictor = ggrs::PredictRepeatLast;
        type State = ();
        type Address = SocketAddr;
    }

    fn number<T: std::str::FromStr>(name: &str, default: T) -> T {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }

    /// Two lockstep sessions over a slow link, ticking at 60 Hz with no
    /// game, the way `Rollback` runs lockstep: how many frames a second they
    /// reach. A measurement, not a check; run by hand (`PACE_RTT`,
    /// `PACE_DELAY`).
    #[test]
    #[ignore = "takes seconds; prints figures"]
    #[allow(clippy::unwrap_used, clippy::print_stdout)] // a measurement run by hand
    fn lockstep_pace_over_a_slow_link() {
        let rtt: u64 = number("PACE_RTT", 150);
        let delay: usize = number("PACE_DELAY", 7);
        let ports = [7890u16, 7891];
        let epoch = Instant::now();
        let run = move |me: usize| {
            let mut ages = (0u64, 0u64);
            let other: SocketAddr = format!("127.0.0.1:{}", ports[1 - me]).parse().unwrap();
            let socket = UdpNonBlockingSocket::bind_to_port(ports[me]).unwrap();
            let conditions = Conditions {
                delay: Duration::from_millis(rtt / 2),
                jitter: Duration::ZERO,
                loss: 0.0,
            };
            let mut builder = ggrs::SessionBuilder::<Bare>::new()
                .with_num_players(2)
                .unwrap()
                .with_input_delay(delay);
            for handle in 0..2 {
                let kind = if handle == me {
                    ggrs::PlayerType::Local
                } else {
                    ggrs::PlayerType::Remote(other)
                };
                builder = builder.add_player(kind, handle).unwrap();
            }
            let mut session = builder
                .start_p2p_session(Socket::with(socket, Some(conditions)))
                .unwrap();
            let tick = Duration::from_micros(16_667);
            let mut next = Instant::now();
            let (mut ticks, mut frames, mut stalls, mut owed, mut skipped, mut wait) =
                (0u32, 0u32, 0u32, 0u32, 0u32, 0u32);
            let mut started = None;
            while ticks < 900 {
                next += tick;
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
                session.poll_remote_clients();
                for event in session.events() {
                    if let ggrs::GgrsEvent::WaitRecommendation { skip_frames } = event {
                        wait = skip_frames;
                    }
                }
                if session.current_state() != ggrs::SessionState::Running {
                    continue;
                }
                started.get_or_insert_with(Instant::now);
                ticks += 1;
                if wait > 0 {
                    wait -= 1;
                    skipped += 1;
                    continue;
                }
                let mut advance = |session: &mut ggrs::P2PSession<Bare>| {
                    let now = u32::try_from(epoch.elapsed().as_millis()).unwrap();
                    if session.current_frame() > 0 && session.confirmed_frame() < session.current_frame() {
                        return false;
                    }
                    session.add_local_input(me, now).unwrap();
                    let requests = session.advance_frame().unwrap();
                    let mut advanced = false;
                    for request in requests {
                        assert!(!matches!(request, ggrs::GgrsRequest::LoadGameState { .. }));
                        if let ggrs::GgrsRequest::SaveGameState { cell, frame } = &request {
                            cell.save(*frame, None, None);
                        }
                        if let ggrs::GgrsRequest::AdvanceFrame { inputs } = &request {
                            ages.0 += u64::from(now - inputs[1 - me].0);
                            ages.1 += 1;
                            advanced = true;
                        }
                    }
                    advanced
                };
                if advance(&mut session) {
                    frames += 1;
                    if owed > 0 && advance(&mut session) {
                        owed -= 1;
                        frames += 1;
                    }
                } else {
                    stalls += 1;
                    owed = (owed + 1).min(8);
                }
            }
            let seconds = started.unwrap().elapsed().as_secs_f64();
            println!(
                "side {me}: rtt={rtt} delay={delay} fps={:.1} stalls={stalls} skipped={skipped} ping={:?} remote input age={}ms",
                f64::from(frames) / seconds,
                session.network_stats(1 - me).map(|s| s.ping).ok(),
                ages.0 / ages.1.max(1)
            );
        };
        let other = std::thread::spawn(move || run(1));
        run(0);
        other.join().unwrap();
    }
}
