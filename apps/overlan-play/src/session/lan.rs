//! Ad hoc play over the room: every PC runs its own console and the core
//! talks to the others' by itself, over Overlan's virtual network (PPSSPP's
//! ad hoc mode through the built-in ad hoc server of the host's PC).
//!
//! The room carries no game data here. It only knows who is in, so the
//! overlay can list the players and tell when somebody comes or goes; the
//! game starts at once and friends may join while it runs.

use std::net::TcpStream;

use anyhow::Result;
use overlan_lobby::{Heard, Listener, Member, Notice, Room};

use super::{News, PlayerView, Signal, Status};
use crate::i18n::{Key, tn};

/// Which side of the room this PC is on.
#[derive(Debug)]
enum End {
    /// Holds the room; the friends' seats are listened to.
    Host {
        room: Room,
        guests: Vec<(Member, Listener)>,
    },
    /// Joined a room; the host's seat is listened to.
    Guest(Listener),
}

/// An ad hoc session.
#[derive(Debug)]
pub(crate) struct Lan {
    end: End,
    /// Everyone in the room, the host first.
    members: Vec<Member>,
    /// This PC's player number (the host is 1).
    number: u8,
    news: Vec<News>,
    /// The host left or closed the room (guests only).
    closed: bool,
}

impl Lan {
    /// Holds `room`, with this PC's player called `name`.
    pub(crate) fn host(room: Room, name: &str) -> Self {
        Self {
            end: End::Host {
                room,
                guests: Vec::new(),
            },
            members: vec![Member {
                player: 1,
                name: name.to_owned(),
                screen: false,
            }],
            number: 1,
            news: Vec::new(),
            closed: false,
        }
    }

    /// Joins as player `number` over the seat's connection.
    pub(crate) fn guest(stream: TcpStream, number: u8) -> Result<Self> {
        Ok(Self {
            end: End::Guest(Listener::new(stream)?),
            members: Vec::new(),
            number,
            news: Vec::new(),
            closed: false,
        })
    }

    /// Follows who comes and goes. The game itself never waits for this.
    pub(crate) fn step(&mut self) {
        match &mut self.end {
            End::Host { room, guests } => {
                let mut changed = false;
                while let Some(guest) = room.guest() {
                    let name = if guest.name.is_empty() {
                        tn(Key::DefaultPlayerName, guest.player)
                    } else {
                        guest.name.clone()
                    };
                    match Listener::new(guest.stream) {
                        Ok(seat) => {
                            tracing::info!(player = guest.player, %name, "a friend joined the room");
                            self.news.push(News::Joined(name.clone()));
                            guests.push((
                                Member {
                                    player: guest.player,
                                    name,
                                    screen: false,
                                },
                                seat,
                            ));
                            changed = true;
                        }
                        Err(error) => {
                            tracing::warn!(%error, "cannot keep the friend's seat");
                            room.release(guest.player);
                        }
                    }
                }
                guests.retain(|(member, seat)| {
                    let mut gone = false;
                    while let Some(heard) = seat.next() {
                        gone |= heard == Heard::Gone;
                    }
                    if gone {
                        tracing::info!(player = member.player, "a friend left the room");
                        room.release(member.player);
                        self.news.push(News::Left(member.name.clone()));
                        changed = true;
                    }
                    !gone
                });
                if changed {
                    self.members.truncate(1);
                    self.members
                        .extend(guests.iter().map(|(member, _)| member.clone()));
                    self.members.sort_by_key(|m| m.player);
                    let roster = Notice::Roster {
                        players: self.members.clone(),
                        max_players: room.max_players(),
                    };
                    for (_, seat) in guests.iter_mut() {
                        let _ = seat.send(&roster);
                    }
                }
            }
            End::Guest(seat) => {
                while let Some(heard) = seat.next() {
                    match heard {
                        Heard::Gone => self.closed = true,
                        Heard::Notice(Notice::Roster { players, .. }) => {
                            for member in &players {
                                if member.player != self.number
                                    && !self.members.is_empty()
                                    && !self.members.iter().any(|m| m.player == member.player)
                                {
                                    self.news.push(News::Joined(member.name.clone()));
                                }
                            }
                            for member in &self.members {
                                if !players.iter().any(|m| m.player == member.player) {
                                    self.news.push(News::Left(member.name.clone()));
                                }
                            }
                            self.members = players;
                        }
                        Heard::Notice(_) | Heard::Rates(_) => {}
                    }
                }
            }
        }
    }

    pub(crate) fn status(&self) -> Status {
        if self.closed {
            Status::HostLeft
        } else if self.members.len() > 1 {
            Status::Playing { ping_ms: None }
        } else {
            Status::Waiting
        }
    }

    /// Everyone in the room.
    pub(crate) fn players(&self) -> Vec<PlayerView> {
        self.members
            .iter()
            .map(|member| {
                let me = member.player == self.number;
                PlayerView {
                    number: usize::from(member.player),
                    name: member.name.clone(),
                    me,
                    signal: if me {
                        Signal::Me
                    } else {
                        Signal::Good { ping_ms: None }
                    },
                }
            })
            .collect()
    }

    pub(crate) fn take_news(&mut self) -> Vec<News> {
        std::mem::take(&mut self.news)
    }
}
