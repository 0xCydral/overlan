//! How a game is played: alone, with rollback netplay (after a waiting
//! room), over an emulated link cable, or on a shared screen.

mod helper;
mod helpers;
mod lan;
mod link;
mod lobby;
pub(crate) mod netsim;
mod rejoin;
mod rollback;
pub(crate) mod speed;
mod timing;

use anyhow::{Result, bail};

use crate::libretro::{Core, host};
use crate::nerd::Insight;
use crate::pad::Pad;
use crate::share::{ShareHost, ShareViewer};

pub(crate) use self::helper::Helper;
pub(crate) use self::helpers::Helpers;
#[cfg(windows)]
pub(crate) use self::helpers::job::Job;
pub(crate) use self::lan::Lan;
pub(crate) use self::link::Link;
pub(crate) use self::lobby::Lobby;
pub(crate) use self::rejoin::{RECONNECT_FOR, Reconnect, Rejoiner};
pub(crate) use self::rollback::{DEFAULT_DELAY, Rollback, SyncTest, checksum};

/// How the session is going, in a word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Status {
    /// Playing alone.
    Solo,
    /// Reaching the other players.
    Connecting,
    /// In the waiting room: `players` of at most `max` are in.
    Lobby {
        players: usize,
        max: usize,
        hosting: bool,
    },
    /// The room is open; nobody has joined yet (sharing, link cable).
    Waiting,
    /// Playing together; the slowest connection's ping.
    Playing { ping_ms: Option<u32> },
    /// Sharing the screen with friends.
    Sharing { viewers: usize },
    /// Watching (and playing in) a friend's shared screen.
    Watching { ping_ms: Option<u32> },
    /// Someone's connection is shaky.
    Unstable,
    /// The game stands still: these players stopped answering. The host
    /// decides (`decides`) whether to go on without them, or after `secs`
    /// more seconds it does by itself.
    Paused {
        waiting: Vec<String>,
        secs: u32,
        decides: bool,
    },
    /// This PC lost the game and is trying to take its seat again.
    Reconnecting { secs: u32 },
    /// The game goes on from a saved state: players came back or joined.
    Resuming,
    /// A DS game of three or more waits for `name`, whose connection
    /// dropped; the game goes on without them in `seconds` (when known).
    Stalled { name: String, seconds: Option<u32> },
    /// Every other player left.
    Left,
    /// The host closed the room before the game started.
    Closed,
    /// The host stopped sharing the screen being watched.
    HostLeft,
    /// The others went on without this PC (a DS game of three or more
    /// whose host dropped it: its connection stopped).
    Dropped,
    /// The games stopped matching (rollback): the session must restart.
    Desynced,
}

/// Something that just happened, shown for a moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum News {
    Joined(String),
    Left(String),
    /// A player left a game whose consoles all run here: theirs stays idle.
    LeftIdle(String),
    HostClosed,
    /// A notice about the picture quality, already worded.
    Quality(String),
    /// A player's controller changed (`port` 0-based; `None`: they only
    /// watch now).
    Seat {
        name: String,
        me: bool,
        port: Option<u8>,
    },
}

/// A player and the controller they play on, for the host's menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeatRow {
    pub(crate) name: String,
    pub(crate) me: bool,
    /// 0-based controller port; `None`: only watching.
    pub(crate) port: Option<u8>,
}

/// One player, as the overlay shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlayerView {
    /// 1-based player number (which controller they are).
    pub(crate) number: usize,
    pub(crate) name: String,
    /// This PC's player.
    pub(crate) me: bool,
    pub(crate) signal: Signal,
}

/// How a player's connection is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Signal {
    /// This PC.
    Me,
    /// In the waiting room.
    Waiting,
    Connecting,
    Good {
        ping_ms: Option<u32>,
    },
    Unstable,
    Left,
}

/// A player's name as the player lists show it: a friend who plays by
/// watching the host's screen is marked as such.
pub(crate) fn shown_name(name: &str, screen: bool) -> String {
    if screen {
        crate::i18n::tf(crate::i18n::Key::ScreenPlayer, &[("name", name)])
    } else {
        name.to_owned()
    }
}

/// One way of playing.
#[derive(Debug)]
pub(crate) enum Session {
    Solo,
    /// Waiting for everyone before a rollback game.
    Lobby(Box<Lobby>),
    Rollback(Box<Rollback>),
    Link(Link),
    /// Ad hoc play: every PC runs its own console, the core talks to the others.
    Lan(Lan),
    /// Determinism self-check of the core (no network).
    SyncTest(Box<SyncTest>),
    /// Sharing the screen.
    Share(Box<ShareHost>),
    /// Watching a shared screen (no core runs here).
    View(Box<ShareViewer>),
    /// A host's helper: plays a seat for a friend who watches the host's
    /// screen, and shows them its own.
    Helper(Box<Helper>),
}

impl Session {
    /// Advances the game by one frame with the local player's buttons;
    /// returns the frames that ran.
    pub(crate) fn step(&mut self, core: Option<&mut Core>, local: Pad) -> Result<u32> {
        if let Self::View(viewer) = self {
            // Pictures are counted as the window shows them.
            viewer.step(local);
            return Ok(0);
        }
        let Some(core) = core else {
            bail!("no game is loaded");
        };
        match self {
            Self::View(_) => Ok(0),
            Self::Helper(helper) => helper.step(core),
            Self::Share(share) => {
                share.step(core, local);
                Ok(1)
            }
            Self::Solo => {
                host::with(|h| {
                    h.inputs = [Pad::default(); host::MAX_PORTS];
                    h.inputs[0] = local;
                });
                core.run();
                Ok(1)
            }
            Self::Lobby(lobby) => {
                if let Some(started) = lobby.step(local, core.av.timing.fps)? {
                    // Every PC sets the consoles up the same way before the
                    // first frame.
                    core.prepare_players(started.players);
                    match &started.state {
                        // A game already running: go on from the others' state.
                        Some(state) if !core.load_state(state) => {
                            bail!("the game does not load the state of the others");
                        }
                        Some(_) => {}
                        None => core.start_link(&started.names, &started.saves, started.clock_ms),
                    }
                    core.set_view(started.local);
                    *self = Self::Rollback(Box::new(started.rollback));
                }
                Ok(0)
            }
            Self::Rollback(rollback) => rollback.step(core, local),
            Self::SyncTest(test) => test.step(core, local).map(|()| 1),
            Self::Link(link) => {
                link.step(core, local);
                Ok(1)
            }
            Self::Lan(lan) => {
                lan.step();
                host::with(|h| {
                    h.inputs = [Pad::default(); host::MAX_PORTS];
                    h.inputs[0] = local;
                });
                core.run();
                Ok(1)
            }
        }
    }

    /// Whether run-ahead may follow the frames of this session: alone, as
    /// the host of a shared screen (every viewer benefits) and in rollback
    /// (the extra frame starts after the session's own step and goes back
    /// before the next one, so the session never sees it). Not on a link
    /// cable, whose packets must not be sent twice.
    pub(crate) fn allows_run_ahead(&self) -> bool {
        match self {
            Self::Solo | Self::Share(_) | Self::Rollback(_) => true,
            Self::Helper(helper) => helper.play().allows_run_ahead(),
            _ => false,
        }
    }

    /// Whether the last step replayed old frames (rollback only).
    pub(crate) fn rewound(&self) -> bool {
        match self {
            Self::Rollback(rollback) => rollback.rewound(),
            Self::Helper(helper) => helper.play().rewound(),
            _ => false,
        }
    }

    /// Whether this game waits for the other players' (rollback): their
    /// slowness then shows up as waiting here, see [`speed::Meter`].
    pub(crate) fn waits_for_others(&self) -> bool {
        match self {
            Self::Rollback(_) => true,
            Self::Helper(helper) => helper.play().waits_for_others(),
            _ => false,
        }
    }

    /// This PC's speed, once a second: `fps` frames per second (`None`
    /// when no frame ran) of a game meant to run at `nominal`. The session
    /// tells the other players.
    pub(crate) fn report_speed(&mut self, fps: Option<f64>, nominal: f64) {
        match self {
            Self::Rollback(rollback) => rollback.report_speed(fps, nominal),
            Self::Link(link) => link.report_speed(fps, nominal),
            Self::Share(share) => share.report_speed(fps, nominal),
            Self::Helper(helper) => {
                helper.play_mut().report_speed(fps, nominal);
                helper.share().report_speed(fps, nominal);
            }
            Self::View(viewer) => viewer.report_speed(fps),
            Self::Solo | Self::Lan(_) | Self::Lobby(_) | Self::SyncTest(_) => {}
        }
    }

    /// How fast every player's game runs (empty when playing alone).
    pub(crate) fn speeds(&self) -> Vec<speed::SpeedView> {
        match self {
            Self::Rollback(rollback) => rollback.speeds(),
            Self::Link(link) => link.speeds(),
            Self::Share(share) => share.speeds(),
            Self::Helper(helper) => helper.play().speeds(),
            Self::View(viewer) => viewer.speeds(),
            Self::Solo | Self::Lan(_) | Self::Lobby(_) | Self::SyncTest(_) => Vec::new(),
        }
    }

    /// What the advanced panel shows about the way of playing.
    pub(crate) fn insight(&self) -> Insight {
        match self {
            Self::Rollback(rollback) => rollback.insight(),
            Self::Link(link) => link.insight(),
            Self::Share(share) => share.insight(),
            Self::Helper(helper) => helper.play().insight(),
            Self::View(viewer) => viewer.insight(),
            Self::Solo | Self::Lan(_) | Self::Lobby(_) | Self::SyncTest(_) => Insight::default(),
        }
    }

    pub(crate) fn status(&self) -> Status {
        match self {
            Self::Solo => Status::Solo,
            Self::Lobby(lobby) => lobby.status(),
            Self::Rollback(rollback) => rollback.status(),
            Self::Link(link) => link.status(),
            Self::Lan(lan) => lan.status(),
            Self::SyncTest(test) => test.status(),
            Self::Share(share) => share.status(),
            Self::Helper(helper) => helper.play().status(),
            Self::View(viewer) => viewer.status(),
        }
    }

    /// Everyone in the game (empty when playing alone).
    pub(crate) fn players(&self) -> Vec<PlayerView> {
        match self {
            Self::Lobby(lobby) => lobby.players(),
            Self::Lan(lan) => lan.players(),
            Self::Rollback(rollback) => rollback.players(),
            Self::Share(share) => share.players(),
            Self::Helper(helper) => helper.play().players(),
            Self::View(viewer) => viewer.players(),
            Self::Solo | Self::Link(_) | Self::SyncTest(_) => Vec::new(),
        }
    }

    /// What happened since the last call.
    pub(crate) fn take_news(&mut self) -> Vec<News> {
        match self {
            Self::Lobby(lobby) => lobby.take_news(),
            Self::Lan(lan) => lan.take_news(),
            Self::Rollback(rollback) => rollback.take_news(),
            Self::Share(share) => share.take_news(),
            Self::Helper(helper) => {
                // What happens on the friend's screen is not news here.
                let _ = helper.share().take_news();
                helper.play_mut().take_news()
            }
            Self::View(viewer) => viewer.take_news(),
            Self::Solo | Self::Link(_) | Self::SyncTest(_) => Vec::new(),
        }
    }

    /// This PC's player in a rollback game (0-based), once it started.
    pub(crate) fn local_player(&self) -> Option<usize> {
        match self {
            Self::Rollback(rollback) => Some(rollback.local()),
            Self::Helper(helper) => helper.play().local_player(),
            _ => None,
        }
    }

    /// Who plays on which controller, when the host may change it (a
    /// rollback game that can go on from a saved state, or a shared screen);
    /// empty otherwise.
    pub(crate) fn seat_rows(&self) -> Vec<SeatRow> {
        match self {
            Self::Rollback(rollback) if rollback.can_rejoin() && rollback.hosts() => rollback.seat_rows(),
            Self::Share(share) => share.seat_rows(),
            _ => Vec::new(),
        }
    }

    /// The host moves the `row`th player of [`seat_rows`](Self::seat_rows)
    /// to the next or previous controller.
    pub(crate) fn move_seat(&mut self, row: usize, forward: bool) {
        match self {
            Self::Rollback(rollback) => rollback.move_seat(row, forward),
            Self::Share(share) => share.move_seat(row, forward),
            _ => {}
        }
    }

    /// Whether the game may pause: only when nobody else depends on it.
    pub(crate) fn can_pause(&self) -> bool {
        matches!(self, Self::Solo)
    }

    /// How much longer than usual the next frame should take: above 1 when
    /// this game runs ahead of the others, so everyone stays in step.
    pub(crate) fn pace(&self) -> f64 {
        match self {
            Self::Rollback(rollback) => rollback.pace(),
            Self::Helper(helper) => helper.play().pace(),
            Self::Solo
            | Self::Lobby(_)
            | Self::Link(_)
            | Self::Lan(_)
            | Self::SyncTest(_)
            | Self::Share(_)
            | Self::View(_) => 1.0,
        }
    }

    /// Picks up a shared screen's newest picture (watching only); `true`
    /// when there is one to draw.
    pub(crate) fn collect_picture(&mut self) -> bool {
        match self {
            Self::View(viewer) => viewer.collect(),
            _ => false,
        }
    }

    /// Whether this session watches a shared screen.
    pub(crate) fn watches(&self) -> bool {
        matches!(self, Self::View(_))
    }

    /// The shared screen being watched.
    pub(crate) fn share_viewer(&self) -> Option<&ShareViewer> {
        match self {
            Self::View(viewer) => Some(viewer),
            _ => None,
        }
    }

    /// Whether this session streams its picture to viewers.
    pub(crate) fn shares(&self) -> bool {
        matches!(self, Self::Share(_) | Self::Helper(_))
    }

    /// The shared screen's settings, when sharing.
    pub(crate) fn share_host(&mut self) -> Option<&mut ShareHost> {
        match self {
            Self::Share(share) => Some(share),
            Self::Helper(helper) => Some(helper.share()),
            _ => None,
        }
    }

    /// Streams the frame that just ran (sharing only).
    pub(crate) fn send_shared(&mut self, core: Option<&Core>, sound: &[i16]) -> Result<()> {
        match (self, core) {
            (Self::Share(share), Some(core)) => share.send(core, sound),
            (Self::Helper(helper), Some(core)) => helper.share().send(core, sound),
            _ => Ok(()),
        }
    }

    /// Whether the session is over and the program should end by itself: a
    /// host's helper whose game or friend is gone.
    pub(crate) fn finished(&self) -> bool {
        matches!(self, Self::Helper(helper) if helper.finished())
    }

    /// Whether the cartridge save is kept: rollback needs every game to
    /// start identical, so it neither loads nor writes saves.
    pub(crate) fn keeps_saves(&self) -> bool {
        !matches!(
            self,
            Self::Lobby(_) | Self::Rollback(_) | Self::SyncTest(_) | Self::View(_) | Self::Helper(_)
        )
    }
}
