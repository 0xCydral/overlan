//! Established transport sessions.
//!
//! A [`Session`] is shared between the send and receive paths (`&self`
//! methods, interior mutability only for the counter and the replay window),
//! so the engine can encrypt and decrypt concurrently without a global lock.

use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use overlan_proto::SessionIndex;
use overlan_proto::datagram::{TAG_LEN, TRANSPORT_HEADER_LEN, write_transport_header};
use rand::RngCore;
use rand::rngs::OsRng;

use crate::error::CryptoError;
use crate::handshake::TransportKeys;
use crate::replay::ReplayWindow;

/// The initiator starts a new handshake once a session is this old.
pub const REKEY_AFTER_TIME: Duration = Duration::from_secs(120);
/// A session is unusable after this age.
pub const REJECT_AFTER_TIME: Duration = Duration::from_secs(180);
/// The initiator rekeys after sending this many messages.
pub const REKEY_AFTER_MESSAGES: u64 = 1 << 60;
/// Sending stops at this counter, far below nonce exhaustion.
pub const REJECT_AFTER_MESSAGES: u64 = u64::MAX - (1 << 13);

/// Generates a random, non-zero session index.
pub fn random_index() -> SessionIndex {
    loop {
        if let Some(index) = SessionIndex::new(OsRng.next_u32()) {
            return index;
        }
    }
}

/// What a session's owner should do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionTimers {
    /// Start a new handshake (only ever set for the initiator).
    pub needs_rekey: bool,
    /// Stop using the session.
    pub expired: bool,
}

/// An established, authenticated transport session.
pub struct Session {
    keys: TransportKeys,
    local_index: SessionIndex,
    remote_index: SessionIndex,
    send_counter: AtomicU64,
    replay: Mutex<ReplayWindow>,
    created: Instant,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("local_index", &self.local_index)
            .field("remote_index", &self.remote_index)
            .field("initiator", &self.keys.initiator)
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Builds a session from completed handshake keys.
    pub fn new(
        keys: TransportKeys,
        local_index: SessionIndex,
        remote_index: SessionIndex,
        now: Instant,
    ) -> Self {
        Self {
            keys,
            local_index,
            remote_index,
            send_counter: AtomicU64::new(0),
            replay: Mutex::new(ReplayWindow::new()),
            created: now,
        }
    }

    /// Our index: incoming transport datagrams are addressed to it.
    pub fn local_index(&self) -> SessionIndex {
        self.local_index
    }

    /// The remote index: outgoing transport datagrams are addressed to it.
    pub fn remote_index(&self) -> SessionIndex {
        self.remote_index
    }

    /// Whether we initiated the handshake (only initiators rekey).
    pub fn is_initiator(&self) -> bool {
        self.keys.initiator
    }

    /// Encrypts `plaintext` and appends a complete transport datagram to `out`.
    pub fn encrypt(&self, plaintext: &[u8], now: Instant, out: &mut Vec<u8>) -> Result<(), CryptoError> {
        if now.saturating_duration_since(self.created) >= REJECT_AFTER_TIME {
            return Err(CryptoError::Expired);
        }
        let counter = self.send_counter.fetch_add(1, Ordering::Relaxed);
        if counter >= REJECT_AFTER_MESSAGES {
            return Err(CryptoError::Expired);
        }
        let start = out.len();
        out.resize(start + TRANSPORT_HEADER_LEN + plaintext.len() + TAG_LEN, 0);
        write_transport_header(&mut out[start..], self.remote_index, counter);
        let body = &mut out[start + TRANSPORT_HEADER_LEN..];
        match self.keys.state.write_message(counter, plaintext, body) {
            Ok(_) => Ok(()),
            Err(err) => {
                out.truncate(start);
                Err(err.into())
            }
        }
    }

    /// Authenticates and decrypts a transport datagram body into `out`.
    ///
    /// Returns the plaintext length. The replay window is only updated after
    /// successful authentication.
    pub fn decrypt(
        &self,
        counter: u64,
        ciphertext: &[u8],
        now: Instant,
        out: &mut [u8],
    ) -> Result<usize, CryptoError> {
        if now.saturating_duration_since(self.created) >= REJECT_AFTER_TIME {
            return Err(CryptoError::Expired);
        }
        if ciphertext.len() < TAG_LEN || out.len() < ciphertext.len() - TAG_LEN {
            return Err(CryptoError::Length);
        }
        if !self.lock_replay().check(counter) {
            return Err(CryptoError::Replay);
        }
        let len = self
            .keys
            .state
            .read_message(counter, ciphertext, out)
            .map_err(|_| CryptoError::Decrypt)?;
        if !self.lock_replay().update(counter) {
            // Lost a race with a concurrent duplicate; reject this copy.
            return Err(CryptoError::Replay);
        }
        Ok(len)
    }

    /// How long ago the session was established.
    pub fn age(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.created)
    }

    /// Timer state at `now`.
    pub fn timers(&self, now: Instant) -> SessionTimers {
        let age = now.saturating_duration_since(self.created);
        let sent = self.send_counter.load(Ordering::Relaxed);
        SessionTimers {
            needs_rekey: self.keys.initiator && (age >= REKEY_AFTER_TIME || sent >= REKEY_AFTER_MESSAGES),
            expired: age >= REJECT_AFTER_TIME || sent >= REJECT_AFTER_MESSAGES,
        }
    }

    fn lock_replay(&self) -> std::sync::MutexGuard<'_, ReplayWindow> {
        // A poisoned lock only means another thread panicked mid-update; the
        // window is still a valid bitmap, so keep using it.
        self.replay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use overlan_proto::Datagram;

    use super::*;
    use crate::handshake::{Initiator, Responder};
    use crate::keys::StaticKey;

    fn pair(now: Instant) -> (Session, Session) {
        let a = StaticKey::generate();
        let b = StaticKey::generate();
        let mut m1 = Vec::new();
        let initiator = Initiator::start(&a, &b.public(), &[], &mut m1).unwrap_or_else(|e| panic!("{e}"));
        let pending = Responder::read_init(&b, &m1).unwrap_or_else(|e| panic!("{e}"));
        let mut m2 = Vec::new();
        let b_keys = pending.accept(&[], &mut m2).unwrap_or_else(|e| panic!("{e}"));
        let (_, a_keys) = initiator.finish(&m2).unwrap_or_else(|e| panic!("{e}"));
        let (ia, ib) = (random_index(), random_index());
        (
            Session::new(a_keys, ia, ib, now),
            Session::new(b_keys, ib, ia, now),
        )
    }

    fn open(session: &Session, datagram: &[u8], now: Instant) -> Result<Vec<u8>, CryptoError> {
        match Datagram::parse(datagram) {
            Ok(Datagram::Transport {
                receiver,
                counter,
                ciphertext,
            }) => {
                assert_eq!(receiver, session.local_index());
                let mut out = vec![0u8; ciphertext.len()];
                let len = session.decrypt(counter, ciphertext, now, &mut out)?;
                out.truncate(len);
                Ok(out)
            }
            other => panic!("not a transport datagram: {other:?}"),
        }
    }

    #[test]
    fn round_trip_both_directions() {
        let now = Instant::now();
        let (a, b) = pair(now);
        let mut d = Vec::new();
        a.encrypt(b"ping", now, &mut d).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(open(&b, &d, now), Ok(b"ping".to_vec()));
        let mut d = Vec::new();
        b.encrypt(b"pong", now, &mut d).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(open(&a, &d, now), Ok(b"pong".to_vec()));
    }

    #[test]
    fn rejects_replay_and_tampering() {
        let now = Instant::now();
        let (a, b) = pair(now);
        let mut d = Vec::new();
        a.encrypt(b"data", now, &mut d).unwrap_or_else(|e| panic!("{e}"));
        assert!(open(&b, &d, now).is_ok());
        assert_eq!(open(&b, &d, now), Err(CryptoError::Replay));

        let mut d2 = Vec::new();
        a.encrypt(b"data", now, &mut d2).unwrap_or_else(|e| panic!("{e}"));
        let last = d2.len() - 1;
        d2[last] ^= 0x80;
        assert_eq!(open(&b, &d2, now), Err(CryptoError::Decrypt));
        // the forged packet must not burn its counter
        d2[last] ^= 0x80;
        assert!(open(&b, &d2, now).is_ok());
    }

    #[test]
    fn keepalive_is_empty_payload() {
        let now = Instant::now();
        let (a, b) = pair(now);
        let mut d = Vec::new();
        a.encrypt(&[], now, &mut d).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(open(&b, &d, now), Ok(Vec::new()));
    }

    #[test]
    fn timers_and_expiry() {
        let now = Instant::now();
        let (a, b) = pair(now);
        assert_eq!(
            a.timers(now),
            SessionTimers {
                needs_rekey: false,
                expired: false
            }
        );
        let later = now + REKEY_AFTER_TIME;
        assert!(a.timers(later).needs_rekey, "initiator rekeys");
        assert!(!b.timers(later).needs_rekey, "responder never rekeys");
        let dead = now + REJECT_AFTER_TIME;
        assert!(a.timers(dead).expired);
        assert_eq!(a.encrypt(b"x", dead, &mut Vec::new()), Err(CryptoError::Expired));
    }

    #[test]
    fn indexes_are_never_zero() {
        for _ in 0..1000 {
            assert_ne!(random_index().get(), 0);
        }
    }
}
