//! Two-lane queues: latency-critical events (small datagrams, small packets)
//! are taken before bulk ones, so a game input never waits behind a burst
//! of video.

use tokio::sync::mpsc;

/// After this many fast events in a row, one bulk event is taken (when one
/// waits), so bulk traffic is slowed, never starved.
const FAST_STREAK: u32 = 32;

/// The receiving end of a two-lane queue.
#[derive(Debug)]
pub(crate) struct Lanes<T> {
    fast: mpsc::Receiver<T>,
    bulk: mpsc::Receiver<T>,
    streak: u32,
    fast_open: bool,
    bulk_open: bool,
}

/// Creates a two-lane queue: the fast sender, the bulk sender and the
/// receiver.
pub(crate) fn channel<T>(fast: usize, bulk: usize) -> (mpsc::Sender<T>, mpsc::Sender<T>, Lanes<T>) {
    let (fast_tx, fast_rx) = mpsc::channel(fast);
    let (bulk_tx, bulk_rx) = mpsc::channel(bulk);
    (
        fast_tx,
        bulk_tx,
        Lanes {
            fast: fast_rx,
            bulk: bulk_rx,
            streak: 0,
            fast_open: true,
            bulk_open: true,
        },
    )
}

impl<T> Lanes<T> {
    /// The next event: fast first, bulk when no fast one waits (or after a
    /// long run of fast ones). `None` once both lanes are closed and empty.
    pub(crate) async fn recv(&mut self) -> Option<T> {
        loop {
            if self.streak >= FAST_STREAK {
                self.streak = 0;
                if let Ok(event) = self.bulk.try_recv() {
                    return Some(event);
                }
            }
            if !self.fast_open && !self.bulk_open {
                return None;
            }
            tokio::select! {
                biased;
                event = self.fast.recv(), if self.fast_open => match event {
                    Some(event) => {
                        self.streak += 1;
                        return Some(event);
                    }
                    None => self.fast_open = false,
                },
                event = self.bulk.recv(), if self.bulk_open => match event {
                    Some(event) => {
                        self.streak = 0;
                        return Some(event);
                    }
                    None => self.bulk_open = false,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_fast_event_jumps_the_bulk_queue() {
        let (fast, bulk, mut lanes) = channel(16, 1024);
        for i in 0..1000 {
            bulk.send(("bulk", i)).await.unwrap_or_else(|_| panic!("send"));
        }
        fast.send(("fast", 0)).await.unwrap_or_else(|_| panic!("send"));
        assert_eq!(lanes.recv().await, Some(("fast", 0)));
        assert_eq!(lanes.recv().await, Some(("bulk", 0)));
    }

    #[tokio::test]
    async fn bulk_is_never_starved() {
        let (fast, bulk, mut lanes) = channel(1024, 16);
        bulk.send(("bulk", 0)).await.unwrap_or_else(|_| panic!("send"));
        for i in 0..200 {
            fast.send(("fast", i)).await.unwrap_or_else(|_| panic!("send"));
        }
        let mut position = None;
        for n in 0..201 {
            if lanes.recv().await == Some(("bulk", 0)) {
                position = Some(n);
                break;
            }
        }
        assert!(position.is_some_and(|n| n <= usize::try_from(FAST_STREAK).unwrap_or(0)));
    }

    #[tokio::test]
    async fn closed_lanes_drain_then_end() {
        let (fast, bulk, mut lanes) = channel(4, 4);
        fast.send(1).await.unwrap_or_else(|_| panic!("send"));
        bulk.send(2).await.unwrap_or_else(|_| panic!("send"));
        drop(fast);
        drop(bulk);
        assert_eq!(lanes.recv().await, Some(1));
        assert_eq!(lanes.recv().await, Some(2));
        assert_eq!(lanes.recv().await, None);
    }
}

#[cfg(test)]
mod bench {
    use std::time::{Duration, Instant};

    use super::*;

    /// How long a small packet waits behind a backlog of bulk packets when the
    /// consumer does one UDP send per event (what the actor does for every
    /// packet): one FIFO against two lanes.
    ///
    /// ```text
    /// cargo test --release -p overlan-service --lib lanes::bench -- --ignored --nocapture
    /// ```
    #[tokio::test]
    #[ignore = "benchmark: run with --release --ignored --nocapture"]
    async fn small_packet_wait_behind_a_bulk_backlog() {
        let sink = std::net::UdpSocket::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("sink: {e}"));
        let target = sink.local_addr().unwrap_or_else(|e| panic!("addr: {e}"));
        let out = std::net::UdpSocket::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("out: {e}"));
        let payload = [0u8; 1200];
        let work = |_: &()| {
            // One datagram out, as the actor's `pump` does per packet.
            let _ = out.send_to(&payload, target);
        };
        for backlog in [64usize, 256, 1000] {
            let mut waits = [Duration::ZERO; 2];
            for (i, two_lanes) in [false, true].into_iter().enumerate() {
                let (fast_tx, bulk_tx, mut lanes) = channel::<((), Instant)>(16, 1024);
                for _ in 0..backlog {
                    bulk_tx
                        .send(((), Instant::now()))
                        .await
                        .unwrap_or_else(|_| panic!("send"));
                }
                // The small packet arrives last.
                let lane = if two_lanes { &fast_tx } else { &bulk_tx };
                lane.send(((), Instant::now()))
                    .await
                    .unwrap_or_else(|_| panic!("send"));
                let mut handled = 0;
                while handled <= backlog {
                    let Some((event, queued)) = lanes.recv().await else {
                        break;
                    };
                    handled += 1;
                    work(&event);
                    // The small one is the last bulk event, or the first fast one.
                    if (!two_lanes && handled == backlog + 1) || (two_lanes && handled == 1) {
                        waits[i] = queued.elapsed();
                    }
                }
            }
            eprintln!(
                "backlog {backlog:>4}: one FIFO {:>9.1?}, two lanes {:>9.1?}",
                waits[0], waits[1]
            );
        }
    }
}
