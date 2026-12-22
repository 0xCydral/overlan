//! A rollback game that goes on from a saved state: when a player drops and
//! comes back, or a friend joins late, the host sends every PC the same
//! state of its game and a fresh GGRS session starts from it, with the
//! players now in the game. The host can also move players between
//! controller ports while the game runs.
//!
//! Waiting for a player who stopped answering lives here too: GGRS holds
//! the game by itself (nobody's frame can get more than a few frames ahead
//! of their buttons), so what is needed is to say so on the screen and let
//! the host decide when to go on without them.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ggrs::UdpNonBlockingSocket;
use overlan_lobby::{Guest, Member, NO_PORT, Notice, Peer, Resume};

use super::{Player, Ports, Reach, Rollback, WAIT_LIMIT};
use crate::i18n::{Key, tn};
use crate::libretro::{Core, button};
use crate::pad::Pad;
use crate::session::rejoin::{Incoming, RECONNECT_EVERY, RECONNECT_FOR, Reconnect, Rejoiner, send_state};
use crate::session::{News, SeatRow, Status};

/// A returning PC that has its seat again waits this long for the state
/// before it asks again.
const STATE_PATIENCE: Duration = Duration::from_secs(20);

/// A player let in this often without their game ever answering is turned
/// away: every try stops the others for as long as the host waits.
const MAX_MISSES: u8 = 2;

/// Somebody the host let into the running game who has not played yet.
#[derive(Debug)]
struct Visitor {
    /// The seat they were given last.
    seat: u8,
    /// Which running Overlan Play they are.
    token: u64,
    /// Times their game was never reached.
    misses: u8,
}

/// What a game that can go on from a saved state keeps besides its session.
#[derive(Debug)]
pub(super) struct Rejoin {
    /// Controller ports the console has (a late player may sit at any).
    capacity: usize,
    /// How many players the consoles were set up for at the start.
    setup: u8,
    /// The last resume sent (host) or applied (guest).
    epoch: u32,
    /// A guest: where the host's game listens.
    host: Option<SocketAddr>,
    /// The host: the port each player who left had, by room seat.
    memory: Vec<(u8, Option<u8>)>,
    /// The host: newcomers whose game may turn out to be out of reach.
    visitors: Vec<Visitor>,
    /// Since when somebody is away (see [`Rollback::away`]).
    away_since: Option<Instant>,
    /// Start was held on the previous frame (a press decides once).
    start_held: bool,
    /// A state on its way.
    incoming: Option<Incoming>,
    /// How to come back to the host's room after losing the game.
    who: Option<Rejoiner>,
    /// Trying to take a seat again.
    again: Option<Reconnect>,
    /// Back in a seat, waiting for the state.
    reconnected: Option<Instant>,
    /// A new session started and has not met the other players yet.
    resuming: bool,
}

impl Rejoin {
    pub(super) fn new(
        capacity: usize,
        setup: usize,
        host: Option<SocketAddr>,
        who: Option<Rejoiner>,
    ) -> Self {
        Self {
            capacity,
            setup: u8::try_from(setup).unwrap_or(u8::MAX),
            epoch: 0,
            host,
            memory: Vec::new(),
            visitors: Vec::new(),
            away_since: None,
            start_held: true,
            incoming: None,
            who,
            again: None,
            reconnected: None,
            resuming: false,
        }
    }

    #[cfg(test)]
    pub(super) fn epoch(&self) -> u32 {
        self.epoch
    }
}

/// A player in the game a host takes newcomers into.
struct Admitted {
    seat: u8,
    address: Option<SocketAddr>,
    /// The controller port they play on (`None`: they only watch).
    port: Option<u8>,
    name: String,
    screen: bool,
}

/// A controller port of the room's seat order: `None` for a player who
/// only watches.
fn wire_port(port: Option<u8>) -> u8 {
    port.unwrap_or(NO_PORT)
}

fn port_of_wire(port: u8) -> Option<u8> {
    (port != NO_PORT).then_some(port)
}

impl Rollback {
    /// Makes this a game that can go on from a saved state: `capacity`
    /// controller ports, `setup` players at the start. A guest says where
    /// the host's game listens and how to come back to its room.
    pub(crate) fn with_rejoin(
        mut self,
        capacity: usize,
        setup: usize,
        host: Option<SocketAddr>,
        who: Option<Rejoiner>,
    ) -> Self {
        if let Some(room) = &self.room {
            room.allow_rejoin(u8::try_from(capacity).unwrap_or(u8::MAX));
        }
        self.rejoin = Some(Box::new(Rejoin::new(capacity, setup, host, who)));
        self
    }

    /// Starts the session with the controller ports a resume gave.
    pub(crate) fn with_ports(mut self, ports: &[u8], epoch: u32) -> Self {
        self.ports = Ports::new(ports.iter().copied().map(port_of_wire).collect());
        if let Some(rejoin) = &mut self.rejoin {
            rejoin.epoch = epoch;
        }
        self
    }

    /// Whether this game goes on from a saved state when someone comes
    /// back.
    pub(crate) fn can_rejoin(&self) -> bool {
        self.rejoin.is_some()
    }

    /// This PC holds the game's room (it is the host).
    pub(crate) fn hosts(&self) -> bool {
        self.hosting
    }

    /// The game stands still: a state is on its way, or this PC is out of
    /// the game and trying to get back in.
    pub(super) fn holding(&self) -> bool {
        self.rejoin
            .as_ref()
            .is_some_and(|r| r.incoming.is_some() || r.again.is_some() || r.reconnected.is_some())
    }

    /// Who the game waits for: players who stopped answering.
    fn away(&self) -> Vec<usize> {
        (0..self.players.len())
            .filter(|&h| h != self.local && matches!(self.reach[h], Reach::Unstable | Reach::Away))
            .collect()
    }

    /// What the screen says while the game waits or changes players.
    pub(super) fn rejoin_status(&self) -> Option<Status> {
        let rejoin = self.rejoin.as_ref()?;
        if let Some(again) = &rejoin.again {
            return Some(Status::Reconnecting {
                secs: u32::try_from(again.waited().as_secs()).unwrap_or(u32::MAX),
            });
        }
        if rejoin.reconnected.is_some() || rejoin.incoming.is_some() || rejoin.resuming {
            return Some(Status::Resuming);
        }
        let away = self.away();
        if away.is_empty() || self.session.current_state() != ggrs::SessionState::Running {
            return None;
        }
        let waited = rejoin.away_since.map_or(Duration::ZERO, |since| since.elapsed());
        Some(Status::Paused {
            waiting: away.into_iter().map(|h| self.players[h].name.clone()).collect(),
            secs: u32::try_from(WAIT_LIMIT.saturating_sub(waited).as_secs()).unwrap_or(0),
            decides: self.hosting,
        })
    }

    /// The things a game that can go on from a saved state does every tick:
    /// take in a state that arrived, find the way back to the room, let the
    /// host admit newcomers and decide about those who stopped answering.
    pub(super) fn follow_rejoin(&mut self, core: &mut Core, local: Pad) -> Result<()> {
        if self.rejoin.is_none() {
            return Ok(());
        }
        if let Err(error) = self.finish_incoming(core) {
            tracing::error!("cannot go on from the state: {error:#}");
            self.desynced = true;
        }
        self.follow_reconnect();
        if self.hosting {
            self.follow_helpers();
            self.admit(core)?;
            self.decide(core, local)?;
        }
        let running = self.session.current_state() == ggrs::SessionState::Running;
        let away = !self.away().is_empty();
        if let Some(rejoin) = &mut self.rejoin {
            if running {
                rejoin.resuming = false;
                // Everyone in the game was reached.
                rejoin
                    .visitors
                    .retain(|v| !self.players.iter().any(|p| p.seat == v.seat));
            }
            rejoin.away_since = match (away, rejoin.away_since) {
                (true, None) => Some(Instant::now()),
                (true, since) => since,
                (false, _) => None,
            };
        }
        Ok(())
    }

    /// The host decides about players who stopped answering: Start goes on
    /// without them, and so does waiting for [`WAIT_LIMIT`]. Nobody comes
    /// back behind a helper that ended: the game does not wait for it.
    fn decide(&mut self, core: &mut Core, local: Pad) -> Result<()> {
        let pressed = local.buttons & (1 << button::START) != 0;
        let mut gone = self.away();
        let Some(rejoin) = &mut self.rejoin else {
            return Ok(());
        };
        let start = pressed && !rejoin.start_held;
        rejoin.start_held = pressed;
        let waited = rejoin.away_since.map(|since| since.elapsed());
        if !waited.is_some_and(|waited| start || waited >= WAIT_LIMIT) {
            gone.retain(|&h| self.players[h].screen && self.reach[h] == Reach::Away);
        }
        self.go_on_without(core, &gone)
    }

    /// Goes on without the players in `gone`; they can still come back to a
    /// free seat later. Each PC may have got a different last frame of their
    /// buttons, further back than another one can rewind, so when several
    /// players are left the host sends its state and everyone goes on from
    /// it. Alone (or without a state to send) their characters stand still.
    pub(super) fn go_on_without(&mut self, core: &mut Core, gone: &[usize]) -> Result<()> {
        if gone.is_empty() {
            return Ok(());
        }
        tracing::info!(?gone, "going on without players");
        let left = (0..self.players.len())
            .filter(|h| !gone.contains(h) && !matches!(self.reach[*h], Reach::Left | Reach::Away))
            .count();
        let mut state = Vec::new();
        let resumes = self.hosting
            && self.rejoin.is_some()
            && left > 1
            && !self.desynced
            && core.save_state_into(&mut state);
        if !resumes {
            for &handle in gone {
                self.finish_drop(handle);
            }
            return Ok(());
        }
        for &handle in gone {
            // The others are not told `Left`: they would end this player at
            // a frame of their own.
            self.mark_left(handle);
        }
        let members = self.members_but(&[]);
        self.go_on_with(core, &state, &members)
    }

    /// The host never reached player `handle` (see [`MAX_MISSES`]).
    pub(super) fn note_unreached(&mut self, handle: usize) {
        let seat = self.players[handle].seat;
        if let Some(rejoin) = &mut self.rejoin
            && let Some(visitor) = rejoin.visitors.iter_mut().find(|v| v.seat == seat)
        {
            visitor.misses += 1;
        }
    }

    /// Keeps the seat of a player who dropped for them, and the controller
    /// they had, in case they come back.
    pub(super) fn keep_seat_for(&mut self, handle: usize) {
        if !self.hosting {
            return;
        }
        let player = &self.players[handle];
        let port = self.ports.latest().get(handle).copied().flatten();
        let seat = player.seat;
        if let Some(room) = &self.room {
            room.release_held(seat);
        }
        if let Some(rejoin) = &mut self.rejoin {
            rejoin.memory.retain(|(s, _)| *s != seat);
            rejoin.memory.push((seat, port));
        }
    }

    /// A player's seat closed and the game waits for them (host).
    pub(super) fn player_away(&mut self, handle: usize) {
        let seat = self.players[handle].seat;
        self.seats.retain(|(s, _)| *s != seat);
        if matches!(self.reach[handle], Reach::Away | Reach::Left) {
            return;
        }
        tracing::info!(player = handle + 1, "a player's seat closed: waiting for them");
        self.reach[handle] = Reach::Away;
        self.keep_seat_for(handle);
        self.news.push(News::Left(self.players[handle].name.clone()));
    }

    /// This PC is out of the game (the host's seat closed, or the host went
    /// on without it): it tries to take a seat again, from a thread of its
    /// own.
    pub(super) fn lost_the_game(&mut self) {
        let Some(rejoin) = &mut self.rejoin else { return };
        if rejoin.again.is_some() || self.over.is_some() {
            return;
        }
        let Some(who) = rejoin.who.clone() else {
            // Nothing to come back with: the way it always was.
            let host = self.host_handle();
            self.rejoin = None;
            self.finish_drop(host);
            return;
        };
        tracing::warn!("the game is lost: trying to come back");
        rejoin.again = Some(Reconnect::start(who, RECONNECT_EVERY));
        rejoin.reconnected = None;
        rejoin.incoming = None;
        self.seats.clear();
    }

    /// Takes the seat the host gave back and waits for its state, or gives
    /// up when the host is not there any more.
    fn follow_reconnect(&mut self) {
        let Some(rejoin) = &mut self.rejoin else { return };
        if let Some(since) = rejoin.reconnected
            && since.elapsed() > STATE_PATIENCE
            && rejoin.incoming.is_none()
        {
            // The host never sent the state: start over.
            rejoin.reconnected = None;
            self.lost_the_game();
            return;
        }
        let Some(again) = &rejoin.again else { return };
        let found = again.seat();
        let gone = again.room_closed() || again.waited() > RECONNECT_FOR;
        // A room that has not started is the next game's, not this one.
        if found.as_ref().map_or(gone, |(seat, _)| !seat.late) {
            rejoin.again = None;
            self.host_gone();
            return;
        }
        let Some((seat, stream)) = found else { return };
        match overlan_lobby::Listener::new(stream) {
            Ok(listener) => {
                tracing::info!(seat = seat.player, "back in the room: waiting for the state");
                self.players[self.local].seat = seat.player;
                self.seats = vec![(1, listener)];
                rejoin.again = None;
                rejoin.reconnected = Some(Instant::now());
            }
            Err(error) => tracing::warn!(%error, "cannot keep the new seat"),
        }
    }

    /// What a seat said that belongs to going on from a state.
    pub(super) fn hear_rejoin(&mut self, notice: Notice) {
        let hosting = self.hosting;
        let Some(rejoin) = &mut self.rejoin else { return };
        match notice {
            // Two can be on their way at once, in any order: the newest counts.
            Notice::Resume(resume)
                if !hosting
                    && resume.epoch
                        > rejoin
                            .incoming
                            .as_ref()
                            .map_or(rejoin.epoch, |i| i.epoch().max(rejoin.epoch)) =>
            {
                tracing::info!(
                    epoch = resume.epoch,
                    players = resume.players.len(),
                    raw = resume.raw,
                    pieces = resume.pieces,
                    "a state is coming"
                );
                rejoin.incoming = Some(Incoming::new(*resume));
            }
            Notice::State { epoch, index, data } => {
                if let Some(incoming) = &mut rejoin.incoming {
                    incoming.add(epoch, index, &data);
                }
            }
            Notice::Seats { frame, ports } if !hosting => self.apply_seats(frame, &ports),
            _ => {}
        }
    }

    /// Goes on from the state, once it all arrived.
    fn finish_incoming(&mut self, core: &mut Core) -> Result<()> {
        let Some(rejoin) = &mut self.rejoin else {
            return Ok(());
        };
        if !rejoin.incoming.as_ref().is_some_and(Incoming::complete) {
            return Ok(());
        }
        let Some(incoming) = rejoin.incoming.take() else {
            return Ok(());
        };
        let epoch = incoming.epoch();
        let (resume, state, took) = incoming
            .finish()
            .with_context(|| format!("resume {epoch} did not unpack"))?;
        tracing::info!(
            epoch,
            raw = state.len(),
            took_ms = took.as_millis(),
            "the state arrived"
        );
        self.restart(core, &state, &resume)
    }

    /// Everyone still in the game but the `newcomers` (who take their seats
    /// anew), with the controller they play on.
    fn members_but(&self, newcomers: &[Guest]) -> Vec<Admitted> {
        (0..self.players.len())
            .filter(|&h| !matches!(self.reach[h], Reach::Left | Reach::Away))
            .filter(|&h| !newcomers.iter().any(|g| g.player == self.players[h].seat))
            .map(|h| {
                let player = &self.players[h];
                Admitted {
                    seat: player.seat,
                    address: player.address,
                    port: self.ports.latest().get(h).copied().flatten(),
                    name: player.name.clone(),
                    screen: player.screen,
                }
            })
            .collect()
    }

    /// Starts helpers for friends who joined by watching the host's screen,
    /// and takes back the seats of those that ended on the way.
    fn follow_helpers(&mut self) {
        if let (Some(room), Some(helpers)) = (&self.room, &mut self.helpers) {
            helpers.follow(room);
            helpers.arriving(room);
        }
    }

    /// The host takes in players who came to the room after the game
    /// started (they dropped and are back, or are new), and goes on from
    /// its state with them and everyone still here.
    fn admit(&mut self, core: &mut Core) -> Result<()> {
        let Some(room) = &self.room else {
            return Ok(());
        };
        let mut newcomers = Vec::new();
        while let Some(guest) = room.guest() {
            let misses = self
                .rejoin
                .iter()
                .flat_map(|r| &r.visitors)
                .find(|v| v.token == guest.token && v.token != 0)
                .map_or(0, |v| v.misses);
            if misses >= MAX_MISSES {
                tracing::warn!(player = guest.player, "their game is out of reach: turned away");
                room.release(guest.player);
                continue;
            }
            newcomers.push(guest);
        }
        if newcomers.is_empty() {
            return Ok(());
        }
        let mut state = Vec::new();
        if self.desynced || !core.save_state_into(&mut state) {
            tracing::warn!("cannot take a state: the newcomers are turned away");
            for guest in &newcomers {
                room.release(guest.player);
            }
            return Ok(());
        }
        let mut members = self.members_but(&newcomers);
        let Some(rejoin) = &mut self.rejoin else {
            return Ok(());
        };
        let used = |ports: &[Admitted]| -> Vec<u8> { ports.iter().filter_map(|m| m.port).collect() };
        for guest in newcomers {
            if let Some(helpers) = &mut self.helpers {
                helpers.took_seat(&guest);
            }
            let name = if guest.name.is_empty() {
                tn(Key::DefaultPlayerName, guest.player)
            } else {
                guest.name.clone()
            };
            let remembered = rejoin
                .memory
                .iter()
                .find(|(seat, _)| *seat == guest.player)
                .map(|(_, port)| *port)
                // Back before the host missed them: they still play there.
                .or_else(|| {
                    let handle = self.players.iter().position(|p| p.seat == guest.player)?;
                    self.ports.latest().get(handle).copied()
                });
            let taken = used(&members);
            let port = match remembered {
                Some(None) => None,
                Some(Some(port)) if !taken.contains(&port) => Some(port),
                _ => (0..rejoin.capacity)
                    .filter_map(|p| u8::try_from(p).ok())
                    .find(|p| !taken.contains(p)),
            };
            // Their old connection closing is no news any more.
            self.seats.retain(|(seat, _)| *seat != guest.player);
            match overlan_lobby::Listener::new(guest.stream) {
                Ok(seat) => self.seats.push((guest.player, seat)),
                Err(error) => {
                    tracing::warn!(%error, "cannot keep the newcomer's seat");
                    room.release(guest.player);
                    continue;
                }
            }
            rejoin.memory.retain(|(seat, _)| *seat != guest.player);
            let misses = rejoin
                .visitors
                .iter()
                .find(|v| v.token == guest.token)
                .map_or(0, |v| v.misses);
            rejoin
                .visitors
                .retain(|v| v.token != guest.token && v.seat != guest.player);
            rejoin.visitors.push(Visitor {
                seat: guest.player,
                token: guest.token,
                misses,
            });
            tracing::info!(player = guest.player, %name, ?port, late = guest.late, "a player joins the game");
            self.news.push(News::Joined(name.clone()));
            members.push(Admitted {
                seat: guest.player,
                address: Some(guest.udp),
                port,
                name,
                screen: guest.screen,
            });
        }
        members.sort_by_key(|m| m.seat);
        self.go_on_with(core, &state, &members)
    }

    /// Sends everyone the host's `state` and goes on from it with `members`
    /// (in the order of their seats).
    fn go_on_with(&mut self, core: &mut Core, state: &[u8], members: &[Admitted]) -> Result<()> {
        let Some(rejoin) = &self.rejoin else {
            bail!("this game cannot go on from a state");
        };
        let resume = Resume {
            epoch: rejoin.epoch + 1,
            players: members
                .iter()
                .map(|m| Member {
                    player: m.seat,
                    name: m.name.clone(),
                    screen: m.screen,
                })
                .collect(),
            peers: members
                .iter()
                .filter_map(|m| {
                    Some(Peer {
                        player: m.seat,
                        address: m.address?,
                    })
                })
                .collect(),
            ports: members.iter().map(|m| wire_port(m.port)).collect(),
            setup: rejoin.setup,
            frame: self.session.current_frame(),
            raw: 0,
            pieces: 0,
        };
        let outboxes = self
            .seats
            .iter()
            .filter(|(seat, _)| members.iter().any(|m| m.seat == *seat))
            .map(|(_, listener)| listener.outbox())
            .collect();
        send_state(state.to_vec(), resume.clone(), outboxes);
        self.restart(core, state, &resume)
    }

    /// Starts a fresh session from `state` with the players of `resume`
    /// (every PC does it from the same state and the same list).
    fn restart(&mut self, core: &mut Core, state: &[u8], resume: &Resume) -> Result<()> {
        let my_seat = self.players[self.local].seat;
        let Some(rejoin) = &mut self.rejoin else {
            bail!("this game cannot go on from a state");
        };
        let mut players = Vec::new();
        let mut local = None;
        for (handle, member) in resume.players.iter().enumerate() {
            let address = if member.player == my_seat {
                local = Some(handle);
                None
            } else if member.player == 1 && !self.hosting {
                Some(rejoin.host.context("the host's address is not known")?)
            } else {
                let peer = resume
                    .peers
                    .iter()
                    .find(|p| p.player == member.player)
                    .with_context(|| format!("nobody says where player {} is", member.player))?;
                Some(peer.address)
            };
            players.push(Player {
                name: member.name.clone(),
                seat: member.player,
                address,
                screen: member.screen,
            });
        }
        let local = local.context("this PC is not in the new list of players")?;
        if !core.load_state(state) {
            bail!("the game does not load the state");
        }
        let udp = self
            .udp
            .as_ref()
            .context("no game socket to go on with")?
            .try_clone()?;
        let socket = UdpNonBlockingSocket::from_socket(udp)?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // fps is ~50-60
        let fps = self.frame_rate.round().max(1.0) as usize;
        let session = Self::build_session(&players, socket, self.delay.delay, fps, true, false)?;
        // Who came: said once, for the ones this PC had not seen.
        for player in &players {
            if player.seat != my_seat && !self.players.iter().any(|p| p.seat == player.seat) && !self.hosting
            {
                self.news.push(News::Joined(player.name.clone()));
            }
        }
        // And who left (the host said so when it decided).
        for (player, reach) in self.players.iter().zip(&self.reach) {
            if !self.hosting && *reach != Reach::Left && !players.iter().any(|p| p.seat == player.seat) {
                self.news.push(News::Left(player.name.clone()));
            }
        }
        let reach = players
            .iter()
            .map(|p| {
                if p.address.is_some() {
                    Reach::Connecting
                } else {
                    Reach::Playing
                }
            })
            .collect();
        let count = players.len();
        let seats_kept: Vec<u8> = players.iter().map(|p| p.seat).collect();
        self.seats.retain(|(seat, _)| seats_kept.contains(seat));
        tracing::info!(
            epoch = resume.epoch,
            frame = resume.frame,
            players = count,
            player = local + 1,
            "going on from a saved state"
        );
        rejoin.epoch = resume.epoch;
        rejoin.resuming = true;
        rejoin.away_since = None;
        rejoin.incoming = None;
        rejoin.reconnected = None;
        rejoin.again = None;
        self.session = session;
        self.local = local;
        self.players = players;
        self.reach = reach;
        self.deadlines = vec![None; count];
        self.ahead = vec![super::Ahead::default(); count];
        self.rates = super::Rates::default();
        self.debt = super::Debt::default();
        self.started = Instant::now();
        self.desynced = false;
        self.ports = Ports::new(resume.ports.iter().copied().map(port_of_wire).collect());
        self.stats = super::Stats::default();
        Ok(())
    }

    /// The controllers, as the host's menu shows them: each player and the
    /// port they play on.
    pub(crate) fn seat_rows(&self) -> Vec<SeatRow> {
        let ports = self.ports.latest();
        (0..self.players.len())
            .filter(|&h| self.reach[h] != Reach::Left)
            .map(|h| SeatRow {
                name: self.players[h].name.clone(),
                me: h == self.local,
                port: ports.get(h).copied().flatten(),
            })
            .collect()
    }

    /// How many controllers players can sit at.
    pub(crate) fn capacity(&self) -> usize {
        self.rejoin.as_ref().map_or(self.players.len(), |r| r.capacity)
    }

    /// The host moves the `row`th player of [`seat_rows`](Self::seat_rows)
    /// to the next (or previous) port, watching being the one after the
    /// last port. A player already there takes the port that was left.
    /// Nothing moves while players are still taking in a state: they would
    /// count the change in the game before it, or not hear it.
    pub(crate) fn move_seat(&mut self, row: usize, forward: bool) {
        if !self.hosting
            || self.rejoin.is_none()
            || self.session.current_state() != ggrs::SessionState::Running
        {
            return;
        }
        let handles: Vec<usize> = (0..self.players.len())
            .filter(|&h| self.reach[h] != Reach::Left)
            .collect();
        let Some(&handle) = handles.get(row) else { return };
        let mut ports = self.ports.latest().to_vec();
        let capacity = self.capacity();
        // Watching, then each port: a ring to step around.
        let ring: Vec<Option<u8>> = std::iter::once(None)
            .chain((0..capacity).filter_map(|p| u8::try_from(p).ok()).map(Some))
            .collect();
        let at = ring.iter().position(|p| *p == ports[handle]).unwrap_or(0);
        let next = if forward {
            (at + 1) % ring.len()
        } else {
            (at + ring.len() - 1) % ring.len()
        };
        let target = ring[next];
        if let Some(target) = target
            && let Some(other) = (0..ports.len()).find(|&h| h != handle && ports[h] == Some(target))
        {
            ports[other] = ports[handle];
        }
        ports[handle] = target;
        let frame = self.session.current_frame() + self.seat_lead();
        let wire: Vec<u8> = ports.iter().map(|p| wire_port(*p)).collect();
        tracing::info!(frame, ?wire, "controllers change");
        self.announce_seats(&ports);
        self.ports.change(frame, ports, self.session.confirmed_frame());
        let notice = Notice::Seats { frame, ports: wire };
        for (_, seat) in &mut self.seats {
            let _ = seat.send(&notice);
        }
    }

    /// Frames ahead a controller change is set, so it reaches every PC
    /// before any runs that far (twice the slowest ping, and then some).
    fn seat_lead(&self) -> i32 {
        let ping = (0..self.players.len())
            .filter(|&h| h != self.local)
            .filter_map(|h| self.ping(h))
            .max()
            .unwrap_or(0);
        let frames = (f64::from(ping) * 2.0 / self.frame_ms).ceil();
        #[allow(clippy::cast_possible_truncation)] // clamped to a few hundred
        let frames = frames.clamp(0.0, 400.0) as i32;
        frames + 30
    }

    /// A controller change from the host: from `frame` on.
    fn apply_seats(&mut self, frame: i32, wire: &[u8]) {
        if wire.len() != self.players.len() {
            tracing::warn!(
                players = wire.len(),
                "controllers for another list of players: ignored"
            );
            return;
        }
        let ports: Vec<Option<u8>> = wire.iter().copied().map(port_of_wire).collect();
        if frame <= self.session.current_frame() {
            // Late: this PC already ran past it, and would run those frames
            // with other controllers than the rest.
            tracing::error!(
                frame,
                now = self.session.current_frame(),
                "a controller change came too late"
            );
            self.desynced = true;
            return;
        }
        self.announce_seats(&ports);
        self.ports.change(frame, ports, self.session.confirmed_frame());
    }

    /// Notices of who plays where now (a change from what is in force).
    fn announce_seats(&mut self, ports: &[Option<u8>]) {
        let before = self.ports.latest();
        for (handle, port) in ports.iter().enumerate() {
            if before.get(handle) != Some(port) && self.reach.get(handle).is_some_and(|r| *r != Reach::Left) {
                self.news.push(News::Seat {
                    name: self.players[handle].name.clone(),
                    me: handle == self.local,
                    port: *port,
                });
            }
        }
    }
}
