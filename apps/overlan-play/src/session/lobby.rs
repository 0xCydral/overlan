//! The waiting room of a game every PC runs (rollback): friends take seats
//! in the host's room, everyone sees who is in, and the game starts when
//! the host presses Start (or when the room is full). Until then the game
//! has not run a single frame, so every PC starts from the same moment.

use std::net::SocketAddr;

use anyhow::Result;
use ggrs::UdpNonBlockingSocket;
use overlan_lobby::{Heard, Listener, Member, Notice, Peer, Room};
use serde::{Deserialize, Serialize};

use super::rollback::{Player, Rollback};
use super::{News, PlayerView, Signal, Status};
use crate::libretro::button;
use crate::pad::Pad;

/// Players needed before the host can start.
const MIN_PLAYERS: usize = 2;

/// Which side of the room this PC is on.
#[derive(Debug)]
enum Role {
    Host {
        room: Room,
        guests: Vec<Seated>,
    },
    Guest {
        /// The seat in the host's room.
        seat: Listener,
        /// Where the host's game listens.
        host: SocketAddr,
        /// This PC's seat number.
        number: u8,
    },
}

/// A guest seated in the host's room.
#[derive(Debug)]
struct Seated {
    member: Member,
    /// Where their game listens.
    address: SocketAddr,
    seat: Listener,
    /// Their game save, once they sent it (empty: none). A guest counts as
    /// ready from then on.
    save: Option<Vec<u8>>,
}

/// What every PC needs to start the game the same way, sent by the host
/// with the start.
#[derive(Debug, Default, Serialize, Deserialize)]
struct StartData {
    /// The cartridge clocks' start (the host's time).
    clock_ms: i64,
    /// Every player's game save, as hex, by player; empty when none.
    saves: Vec<String>,
}

/// A game that starts once everyone is in.
pub(crate) struct Lobby {
    /// Taken out when the game starts.
    role: Option<Role>,
    socket: Option<UdpNonBlockingSocket>,
    delay: usize,
    /// Everyone in the room, by seat (the host is seat 1).
    members: Vec<Member>,
    max_players: usize,
    /// Start was held on the previous frame (a press starts the game once).
    start_held: bool,
    /// The host closed the room before the game started.
    closed: bool,
    /// This player's game save, for games that start with everyone's.
    save: Option<Vec<u8>>,
    /// The game runs in lockstep (it cannot rewind).
    lockstep: bool,
    news: Vec<News>,
}

impl std::fmt::Debug for Lobby {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lobby")
            .field("role", &self.role)
            .field("members", &self.members)
            .finish_non_exhaustive()
    }
}

/// A game that just started: the session, the number of players, this
/// PC's player (0-based), every player's save and the clocks' start.
pub(crate) struct Started {
    pub(crate) rollback: Rollback,
    pub(crate) players: usize,
    pub(crate) local: usize,
    /// Every player's name, by player.
    pub(crate) names: Vec<String>,
    pub(crate) saves: Vec<Option<Vec<u8>>>,
    pub(crate) clock_ms: i64,
}

impl Lobby {
    /// The host's side: `room` is open, `socket` holds the UDP port it
    /// promised.
    pub(crate) fn host(
        room: Room,
        socket: UdpNonBlockingSocket,
        delay: usize,
        name: &str,
        save: Option<Vec<u8>>,
    ) -> Self {
        let max_players = usize::from(room.max_players());
        Self {
            role: Some(Role::Host {
                room,
                guests: Vec::new(),
            }),
            socket: Some(socket),
            delay,
            members: vec![Member {
                player: 1,
                name: name.to_owned(),
            }],
            max_players,
            start_held: true,
            closed: false,
            save,
            lockstep: false,
            news: Vec::new(),
        }
    }

    /// A guest's side, seated as `number` in the room of the host whose
    /// game listens at `host`.
    pub(crate) fn guest(
        mut seat: Listener,
        host: SocketAddr,
        number: u8,
        socket: UdpNonBlockingSocket,
        delay: usize,
        save: Option<&[u8]>,
    ) -> Self {
        // Ready: the host starts once every guest has sent its save.
        let data = save.map(overlan_lobby::to_hex).unwrap_or_default();
        if let Err(error) = seat.send(&Notice::Save { data }) {
            tracing::warn!(%error, "cannot send the save to the host");
        }
        Self {
            role: Some(Role::Guest { seat, host, number }),
            socket: Some(socket),
            delay,
            members: Vec::new(),
            max_players: 0,
            start_held: true,
            closed: false,
            save: None,
            lockstep: false,
            news: Vec::new(),
        }
    }

    /// Plays the game in lockstep: for games that cannot rewind, such as
    /// every player's DS running on every PC. Every PC must agree.
    pub(crate) fn with_lockstep(mut self, lockstep: bool) -> Self {
        self.lockstep = lockstep;
        self
    }

    /// Follows the room; returns the session once the game starts.
    pub(crate) fn step(&mut self, local: Pad, fps: f64) -> Result<Option<Started>> {
        let pressed = local.buttons & (1 << button::START) != 0;
        let start = pressed && !self.start_held;
        self.start_held = pressed;
        match &self.role {
            Some(Role::Host { .. }) => self.host_step(start, fps),
            Some(Role::Guest { .. }) => self.guest_step(fps),
            None => Ok(None),
        }
    }

    fn host_step(&mut self, start: bool, fps: f64) -> Result<Option<Started>> {
        let Some(Role::Host { room, guests }) = &mut self.role else {
            return Ok(None);
        };
        let mut changed = false;
        while let Some(guest) = room.guest() {
            let name = if guest.name.is_empty() {
                crate::i18n::tn(crate::i18n::Key::DefaultPlayerName, guest.player)
            } else {
                guest.name.clone()
            };
            match Listener::new(guest.stream) {
                Ok(seat) => {
                    tracing::info!(player = guest.player, %name, "a friend joined the room");
                    self.news.push(News::Joined(name.clone()));
                    guests.push(Seated {
                        member: Member {
                            player: guest.player,
                            name,
                        },
                        address: guest.udp,
                        seat,
                        save: None,
                    });
                    changed = true;
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot keep the friend's seat");
                    room.release(guest.player);
                }
            }
        }
        let mut left = Vec::new();
        for (index, guest) in guests.iter_mut().enumerate() {
            while let Some(heard) = guest.seat.next() {
                match heard {
                    Heard::Gone => {
                        left.push(index);
                        break;
                    }
                    Heard::Notice(Notice::Save { data }) => {
                        guest.save = Some(overlan_lobby::from_hex(&data).unwrap_or_default());
                    }
                    // Nobody plays yet: no speeds to show.
                    Heard::Notice(_) | Heard::Rates(_) => {}
                }
            }
        }
        for index in left.into_iter().rev() {
            let guest = guests.remove(index);
            tracing::info!(player = guest.member.player, "a friend left the room");
            room.release(guest.member.player);
            self.news.push(News::Left(guest.member.name));
            changed = true;
        }
        if changed {
            let host = self.members.first().cloned();
            self.members = host
                .into_iter()
                .chain(guests.iter().map(|g| g.member.clone()))
                .collect();
            self.members.sort_by_key(|m| m.player);
            #[allow(clippy::cast_possible_truncation)] // at most five players
            let roster = Notice::Roster {
                players: self.members.clone(),
                max_players: self.max_players as u8,
            };
            for guest in guests.iter_mut() {
                let _ = guest.seat.send(&roster);
            }
        }
        let players = self.members.len();
        let ready = guests.iter().all(|g| g.save.is_some());
        let full = players >= self.max_players && players >= MIN_PLAYERS;
        if ready && (full || (start && players >= MIN_PLAYERS)) {
            return self.host_start(fps).map(Some);
        }
        Ok(None)
    }

    fn host_start(&mut self, fps: f64) -> Result<Started> {
        let Some(Role::Host { room, mut guests }) = self.role.take() else {
            anyhow::bail!("only the host starts the game");
        };
        room.start();
        guests.sort_by_key(|g| g.member.player);
        let peers: Vec<Peer> = guests
            .iter()
            .map(|g| Peer {
                player: g.member.player,
                address: g.address,
            })
            .collect();
        let clock_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
        let mut saves = vec![self.save.take().filter(|s| !s.is_empty())];
        saves.extend(guests.iter_mut().map(|g| g.save.take().filter(|s| !s.is_empty())));
        let data = StartData {
            clock_ms,
            saves: saves
                .iter()
                .map(|s| s.as_deref().map(overlan_lobby::to_hex).unwrap_or_default())
                .collect(),
        };
        let start = Notice::Start {
            players: self.members.clone(),
            peers,
            extra: serde_json::to_string(&data)?,
        };
        for guest in &mut guests {
            if let Err(error) = guest.seat.send(&start) {
                tracing::warn!(%error, player = guest.member.player, "cannot tell a friend the game starts");
            }
        }
        let mut players = vec![Player {
            name: self.members[0].name.clone(),
            address: None,
        }];
        let mut seats = Vec::new();
        for guest in guests {
            seats.push((players.len(), guest.seat));
            players.push(Player {
                name: guest.member.name,
                address: Some(guest.address),
            });
        }
        let names = players.iter().map(|p| p.name.clone()).collect();
        let count = players.len();
        tracing::info!(players = count, "the game starts");
        let socket = self
            .socket
            .take()
            .ok_or_else(|| anyhow::anyhow!("the game already started"))?;
        let rollback = Rollback::start(players, socket, self.delay, fps, self.lockstep)?
            .with_seats(seats, true)
            .with_room(room);
        Ok(Started {
            rollback,
            players: count,
            local: 0,
            names,
            saves,
            clock_ms,
        })
    }

    fn guest_step(&mut self, fps: f64) -> Result<Option<Started>> {
        let heard: Vec<Heard> = match &self.role {
            Some(Role::Guest { seat, .. }) => std::iter::from_fn(|| seat.next()).take(64).collect(),
            _ => return Ok(None),
        };
        for heard in heard {
            match heard {
                Heard::Gone => {
                    if !self.closed {
                        tracing::info!("the host closed the room");
                        self.closed = true;
                        self.news.push(News::HostClosed);
                    }
                    return Ok(None);
                }
                Heard::Notice(Notice::Roster { players, max_players }) => {
                    self.max_players = usize::from(max_players);
                    self.update_roster(players);
                }
                Heard::Notice(Notice::Start {
                    players,
                    peers,
                    extra,
                }) => {
                    let data: StartData = serde_json::from_str(&extra).unwrap_or_default();
                    return self.guest_start(players, &peers, &data, fps).map(Some);
                }
                // Nobody plays yet: no speeds to show.
                Heard::Notice(_) | Heard::Rates(_) => {}
            }
        }
        Ok(None)
    }

    fn update_roster(&mut self, players: Vec<Member>) {
        let number = self.number();
        if !self.members.is_empty() {
            for member in &players {
                if member.player != number && !self.members.iter().any(|m| m.player == member.player) {
                    self.news.push(News::Joined(member.name.clone()));
                }
            }
            for member in &self.members {
                if !players.iter().any(|m| m.player == member.player) {
                    self.news.push(News::Left(member.name.clone()));
                }
            }
        }
        self.members = players;
    }

    fn guest_start(
        &mut self,
        mut members: Vec<Member>,
        peers: &[Peer],
        data: &StartData,
        fps: f64,
    ) -> Result<Started> {
        let Some(Role::Guest { seat, host, number }) = self.role.take() else {
            anyhow::bail!("only a guest is told the game starts");
        };
        members.sort_by_key(|m| m.player);
        let mut local = 0;
        let mut players = Vec::new();
        for (handle, member) in members.iter().enumerate() {
            let address = if member.player == number {
                local = handle;
                None
            } else if member.player == 1 {
                Some(host)
            } else {
                let peer = peers.iter().find(|p| p.player == member.player).ok_or_else(|| {
                    anyhow::anyhow!("the host did not say where player {} is", member.player)
                })?;
                Some(peer.address)
            };
            players.push(Player {
                name: member.name.clone(),
                address,
            });
        }
        let names = players.iter().map(|p| p.name.clone()).collect();
        let count = players.len();
        tracing::info!(players = count, player = local + 1, "the game starts");
        let socket = self
            .socket
            .take()
            .ok_or_else(|| anyhow::anyhow!("the game already started"))?;
        // The host is always the first player.
        let rollback = Rollback::start(players, socket, self.delay, fps, self.lockstep)?
            .with_seats(vec![(0, seat)], false);
        let saves = data
            .saves
            .iter()
            .map(|hex| overlan_lobby::from_hex(hex).filter(|s| !s.is_empty()))
            .collect();
        Ok(Started {
            rollback,
            players: count,
            local,
            names,
            saves,
            clock_ms: data.clock_ms,
        })
    }

    pub(crate) fn status(&self) -> Status {
        if self.closed {
            return Status::Closed;
        }
        Status::Lobby {
            players: self.members.len(),
            max: self.max_players,
            hosting: matches!(self.role, Some(Role::Host { .. })),
        }
    }

    /// Who is in the room.
    pub(crate) fn players(&self) -> Vec<PlayerView> {
        let number = self.number();
        self.members
            .iter()
            .enumerate()
            .map(|(index, member)| PlayerView {
                number: index + 1,
                name: member.name.clone(),
                me: member.player == number,
                signal: if member.player == number {
                    Signal::Me
                } else {
                    Signal::Waiting
                },
            })
            .collect()
    }

    /// This PC's seat number.
    fn number(&self) -> u8 {
        match &self.role {
            Some(Role::Guest { number, .. }) => *number,
            _ => 1,
        }
    }

    pub(crate) fn take_news(&mut self) -> Vec<News> {
        std::mem::take(&mut self.news)
    }
}
