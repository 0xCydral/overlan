//! Messages exchanged between the GUI and the service.
//!
//! Everything is plain serializable data: the GUI never touches keys,
//! sockets or the virtual adapter. One request produces exactly one
//! response with the same `id`; the service also pushes [`Event`]s.

use std::net::{Ipv4Addr, SocketAddr};

pub use overlan_update::UpdateChannel;
use serde::{Deserialize, Serialize};

/// Protocol version; bumped on incompatible changes.
pub const IPC_VERSION: u32 = 1;

/// A request from the GUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// Correlation id chosen by the GUI.
    pub id: u64,
    /// The command.
    pub command: RequestKind,
}

/// Commands the GUI can issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RequestKind {
    /// Current full state.
    GetState,
    /// Join a network with an invite code (or claim it with a bootstrap code).
    Join {
        /// `OVL1-…` code.
        code: String,
        /// Display name.
        name: String,
        /// Claim ownership (bootstrap codes only).
        as_owner: bool,
    },
    /// Go online.
    Connect,
    /// Go offline (keeps membership).
    Disconnect,
    /// Leave the network and forget it on this device.
    Leave,
    /// Change the display name.
    SetName {
        /// New name.
        name: String,
    },
    /// Announce what this device hosts (`None` to stop).
    SetHosting {
        /// The game, if any.
        hosting: Option<Hosting>,
    },
    /// Send a chat message.
    Chat {
        /// Text.
        text: String,
    },
    /// Reapply the operating system network configuration.
    RepairNetwork,
    /// Owner-only operation.
    Admin {
        /// The operation.
        request: AdminCommand,
    },
    /// Look for a new release now. Answered with [`Response::Update`] once
    /// the release list was read (before the download finishes).
    CheckForUpdates,
    /// Install the downloaded update now. The service restarts and the app
    /// is reopened.
    ApplyUpdate,
    /// Change future checks. Available only with a channel-aware snapshot.
    SetUpdateChannel {
        /// The selected release feed.
        channel: UpdateChannel,
    },
    /// Install only the offer the user approved.
    ApplyRelease {
        /// Feed the offer came from.
        channel: UpdateChannel,
        /// Exact numeric release shown.
        version: String,
    },
    /// Change how this device connects (kept across restarts). Applied at
    /// once, without dropping the connection where possible.
    SetConnection {
        /// The new choices.
        connection: ConnectionPrefs,
    },
    /// Send a diagnostic report to the network's server (see
    /// `docs/ARCHITECTURE.md`). Answered when the server has stored it.
    SubmitReport {
        /// The report.
        report: ReportUpload,
    },
}

/// What a diagnostic report is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    /// What a game session measured.
    Session,
    /// The player stopped unexpectedly.
    Crash,
    /// The member described a problem.
    Problem,
}

/// A report to send. The document and the dump are exactly what Overlan Play
/// and the app wrote: the service adds what only it knows and compresses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportUpload {
    /// The same for every attempt to send this report, so sending it twice
    /// stores it once.
    pub id: u64,
    /// What it is about.
    pub kind: ReportKind,
    /// The game's title, for the owner's list.
    pub game: String,
    /// The report's JSON document.
    pub json: String,
    /// The crash dump (empty for none).
    #[serde(with = "base64_bytes", default)]
    pub dump: Vec<u8>,
}

/// A stored report in the owner's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportInfo {
    /// Names the report (for [`AdminCommand::GetReport`]).
    pub id: String,
    /// Who sent it.
    pub node_id: u32,
    /// That member's name when it arrived.
    pub member: String,
    /// Unix seconds when the server got it.
    pub at: u64,
    /// What it is about.
    pub kind: ReportKind,
    /// The game's title.
    pub game: String,
    /// Bytes of crash dump.
    pub dump_bytes: u32,
}

/// Bytes as base64 in JSON (a plain list of numbers is four times as big).
mod base64_bytes {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

/// How the user wants this device to reach the server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportChoice {
    /// UDP, with TCP while UDP is blocked.
    #[default]
    Auto,
    /// UDP whenever it works at all.
    Udp,
    /// TCP whenever it works at all.
    Tcp,
}

/// Which path the user wants traffic to other members to take.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathChoice {
    /// The fastest path.
    #[default]
    Auto,
    /// Direct peer-to-peer.
    Direct,
    /// Through another member.
    Shortcut,
    /// Through the server.
    Relay,
}

/// The user's connection choices.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionPrefs {
    /// How to reach the server.
    #[serde(default)]
    pub transport: TransportChoice,
    /// How to reach other members.
    #[serde(default)]
    pub path: PathChoice,
}

/// Why traffic to a member does not take the path the user chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathNote {
    /// Direct chosen, but both routers are strict.
    DirectBothStrict,
    /// Direct chosen, but this device reaches the server over TCP.
    DirectServerTcp,
    /// Direct chosen, but the direct path is not open (yet).
    DirectNotOpen,
    /// Shortcut chosen, but the member's version cannot use shortcuts.
    ShortcutUnsupported,
    /// Shortcut chosen, but no member has direct paths to both ends.
    ShortcutNoMember,
    /// Relay chosen, but the server cannot be reached right now.
    RelayServerDown,
}

/// A hosted game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hosting {
    /// Free-form game name.
    pub game: String,
    /// Port players connect to, if the game needs one.
    pub port: Option<u16>,
}

/// Owner-only operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AdminCommand {
    /// Create a single-use invite.
    CreateInvite {
        /// Label (usually the invitee's name).
        label: String,
    },
    /// List pending invites.
    ListInvites,
    /// Revoke a pending invite.
    RevokeInvite {
        /// Invite id.
        id: u32,
    },
    /// Remove a member.
    RemoveMember {
        /// Member id.
        node_id: u32,
    },
    /// Server statistics.
    Stats,
    /// Tell every member that the server moved (signed with the owner key).
    PublishMove {
        /// New server endpoints.
        endpoints: Vec<SocketAddr>,
    },
    /// Rename the network for every member.
    RenameNetwork {
        /// The new name.
        name: String,
    },
    /// The diagnostic reports the server holds, newest first, from the
    /// `skip`th (a page; ask again for more).
    ListReports {
        /// Reports to skip.
        skip: u32,
    },
    /// One stored report.
    GetReport {
        /// A [`ReportInfo::id`].
        id: String,
    },
}

/// Answer to a [`Request`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    /// Success with nothing to return.
    Ok,
    /// The full state.
    State(Box<Snapshot>),
    /// An invite was created.
    Invite {
        /// Invite id.
        id: u32,
        /// Code to share.
        code: String,
        /// Unix seconds.
        expires_at: u64,
    },
    /// Pending invites.
    Invites {
        /// The invites, soonest expiry first.
        invites: Vec<InviteInfo>,
    },
    /// Server statistics.
    Stats(ServerStats),
    /// A page of the stored reports.
    Reports {
        /// Reports on the server.
        total: u32,
        /// The page.
        entries: Vec<ReportInfo>,
    },
    /// A stored report: its document (decompressed) and crash dump.
    Report {
        /// The report's id.
        id: String,
        /// The JSON document.
        json: String,
        /// The crash dump (empty for none).
        #[serde(with = "base64_bytes", default)]
        dump: Vec<u8>,
    },
    /// Result of [`RequestKind::CheckForUpdates`]: the newer release, or
    /// `None` when this one is the latest.
    Update {
        /// The release on offer, if any.
        update: Option<UpdateInfo>,
    },
    /// The request failed.
    Error(Failure),
}

/// Why a request failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// Stable machine-readable code for the GUI to translate.
    pub code: FailureCode,
    /// Technical detail for logs (English, not shown as-is to users).
    pub detail: String,
}

/// Stable failure codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    /// The invite code is malformed.
    InvalidCode,
    /// The server rejected the code (used, expired or revoked).
    CodeRejected,
    /// The server could not be reached.
    Unreachable,
    /// Not joined to any network.
    NotJoined,
    /// Not connected right now.
    Offline,
    /// The operation needs the owner role.
    Forbidden,
    /// The target does not exist.
    NotFound,
    /// Invalid input (name too long, etc.).
    InvalidInput,
    /// The virtual adapter could not be created.
    AdapterFailed,
    /// The release list could not be read or its signature is not valid.
    UpdateCheckFailed,
    /// There is no downloaded update to install.
    NoUpdate,
    /// The update could not be started.
    UpdateFailed,
    /// The service is busy (joining a network); try again shortly.
    Busy,
    /// The network's server does not take diagnostic reports (yet).
    Unsupported,
    /// Anything else.
    Internal,
}

/// A pending invite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteInfo {
    /// Invite id.
    pub id: u32,
    /// Label.
    pub label: String,
    /// Unix seconds.
    pub expires_at: u64,
}

/// A newer release the service found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    /// Version, `MAJOR.MINOR.PATCH`.
    pub version: String,
    /// Release notes (plain text, may be empty).
    pub notes: String,
    /// Downloaded and verified: [`Snapshot::install_request`] can start it.
    pub ready: bool,
}

/// Server resource usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerStats {
    /// Seconds since the server started.
    pub uptime_secs: u64,
    /// Members online.
    pub online: u32,
    /// Bytes relayed since start.
    pub relayed_bytes: u64,
}

/// Overall connection status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// No network configured on this device.
    NotJoined,
    /// Joining with a code.
    Joining,
    /// Offline by choice.
    Disconnected,
    /// Trying to reach the server.
    Connecting,
    /// Online.
    Connected,
    /// This device was removed by the owner.
    Removed,
}

/// Link quality numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quality {
    /// Median round trip in milliseconds.
    pub rtt_ms: Option<u32>,
    /// Packet loss in percent.
    pub loss_pct: Option<u8>,
    /// Jitter in milliseconds.
    pub jitter_ms: Option<u32>,
}

/// How this device reaches the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    /// UDP (normal).
    Udp,
    /// TCP fallback (UDP blocked).
    Tcp,
}

/// How this device reaches a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    /// Direct peer-to-peer.
    Direct,
    /// Through the server.
    Relay,
    /// Through another member, which is faster than the other paths.
    Shortcut,
}

/// The part a path plays for a member right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathRole {
    /// Carries the traffic.
    Main,
    /// Carries a copy of each game packet.
    Copies,
    /// Measured and ready, not used.
    Standby,
}

/// One way to reach a member and how it measures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathInfo {
    /// Kind of path.
    pub kind: PathKind,
    /// The member's public address (direct) or the member in the middle
    /// (shortcut, by node id).
    pub detail: Option<String>,
    /// What it is used for.
    pub role: PathRole,
    /// Comparable cost in ms (round trip plus loss and jitter penalties).
    pub score_ms: Option<u32>,
    /// Latency, loss and jitter.
    pub quality: Quality,
    /// Its last probes all went unanswered.
    pub dead: bool,
}

/// Why traffic to a member uses its current path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RouteReason {
    /// Not enough measurements yet.
    Measuring,
    /// The only path that works.
    Only,
    /// No other path is clearly faster.
    Fastest,
    /// Moved here recently because it was clearly faster.
    Switched,
    /// Moved here because the previous path stopped working.
    Replaced,
    /// Another path is faster and is proving it.
    Confirming {
        /// The faster path.
        to: PathKind,
        /// Evaluations won so far.
        count: u8,
        /// Evaluations needed.
        needed: u8,
    },
    /// Another path proved faster; the switch waits for the hold to end.
    Holding {
        /// The faster path.
        to: PathKind,
    },
}

/// How the current path to a member was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteInfo {
    /// Why this path.
    pub reason: RouteReason,
    /// Seconds before another (non-emergency) switch is allowed.
    pub hold_left_secs: u32,
    /// Path changes in the last 5 minutes.
    pub recent_switches: u8,
    /// Seconds since the path last changed.
    pub since_switch_secs: Option<u32>,
}

/// State of the direct path to a member.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DirectState {
    /// Open and verified.
    Open,
    /// Hole punching in progress.
    Punching,
    /// A "many doors" attempt is running.
    ManyDoors {
        /// Attempt number.
        attempt: u32,
    },
    /// Not open; the next attempt is scheduled.
    Retrying {
        /// Attempts so far.
        attempts: u32,
        /// Seconds until the next one.
        retry_in_secs: u32,
    },
    /// Both routers are strict.
    BothStrict,
    /// Not possible right now.
    #[default]
    Unavailable,
}

/// Member role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Regular member.
    Member,
    /// Network owner.
    Owner,
}

/// This device in the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfInfo {
    /// Member id.
    pub node_id: u32,
    /// Display name.
    pub name: String,
    /// Overlay address.
    pub address: Ipv4Addr,
    /// Role.
    pub role: Role,
}

/// Another member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    /// Member id.
    pub node_id: u32,
    /// Display name.
    pub name: String,
    /// Overlay address.
    pub address: Ipv4Addr,
    /// Role.
    pub role: Role,
    /// Online now.
    pub online: bool,
    /// Unix seconds last seen online.
    pub last_seen: u64,
    /// What they host.
    pub hosting: Option<Hosting>,
    /// Path from this device, when connected.
    pub path: Option<PathKind>,
    /// Quality from this device to them.
    pub quality: Quality,
    /// Their own latency to the server.
    pub server_rtt_ms: Option<u32>,
    /// Every path to them, measured (newer services only).
    #[serde(default)]
    pub paths: Vec<PathInfo>,
    /// How the current path was chosen.
    #[serde(default)]
    pub route: Option<RouteInfo>,
    /// The direct path.
    #[serde(default)]
    pub direct: DirectState,
    /// Their NAT is strict, once known.
    #[serde(default)]
    pub nat_strict: Option<bool>,
    /// A copy of each game packet also travels a second path.
    #[serde(default)]
    pub racing: bool,
    /// They run a version with the fastest-path features (`None` when this
    /// service is too old to tell).
    #[serde(default)]
    pub up_to_date: Option<bool>,
    /// Their app version, once their Overlan said (0.14 and later).
    #[serde(default)]
    pub version: Option<String>,
    /// Why the path the user chose is not the one in use, if so.
    #[serde(default)]
    pub note: Option<PathNote>,
}

/// One chat message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    /// Unique, increasing message id (use it to de-duplicate).
    pub id: u64,
    /// Author id.
    pub from: u32,
    /// Author name at the time of display.
    pub from_name: String,
    /// Text.
    pub text: String,
    /// Unix milliseconds.
    pub at: u64,
}

/// Everything the GUI shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Service version.
    pub service_version: String,
    /// Status.
    pub status: Status,
    /// Network name, once joined.
    pub network_name: Option<String>,
    /// This device, once connected.
    pub me: Option<SelfInfo>,
    /// Transport to the server.
    pub transport: Option<Transport>,
    /// Quality to the server.
    pub server_quality: Quality,
    /// The server address in use.
    #[serde(default)]
    pub server_address: Option<std::net::SocketAddr>,
    /// This device's public address as the server sees it.
    #[serde(default)]
    pub public_address: Option<std::net::SocketAddr>,
    /// This device's NAT is strict, once checked.
    #[serde(default)]
    pub nat_strict: Option<bool>,
    /// Other members.
    pub members: Vec<Member>,
    /// What this device hosts.
    pub hosting: Option<Hosting>,
    /// Recent chat.
    pub chat: Vec<ChatMessage>,
    /// Last problem worth showing (stable code), if any.
    pub problem: Option<FailureCode>,
    /// A newer release, once found.
    #[serde(default)]
    pub update: Option<UpdateInfo>,
    /// Selected feed, or None for old services and unsupported platforms.
    #[serde(default)]
    pub update_channel: Option<UpdateChannel>,
    /// The user's connection choices (`None` from services too old to
    /// have them).
    #[serde(default)]
    pub connection: Option<ConnectionPrefs>,
    /// While connected over TCP: seconds until UDP is tried again (`None`
    /// when UDP is not being tried).
    #[serde(default)]
    pub udp_retry_in_secs: Option<u32>,
    /// The server takes diagnostic reports.
    #[serde(default)]
    pub reports: bool,
}

impl Snapshot {
    /// Bind installation to the displayed offer, except on legacy services.
    #[must_use]
    pub fn install_request(&self) -> Option<RequestKind> {
        let offer = self.update.as_ref().filter(|update| update.ready)?;
        Some(match self.update_channel {
            Some(channel) => RequestKind::ApplyRelease {
                channel,
                version: offer.version.clone(),
            },
            None => RequestKind::ApplyUpdate,
        })
    }
}

/// Something the service pushes to the GUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The state changed; the full snapshot follows.
    State(Box<Snapshot>),
    /// A new chat message.
    Chat(ChatMessage),
}

/// Any message from the service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServiceMessage {
    /// Greeting sent once per connection.
    Hello {
        /// IPC protocol version.
        version: u32,
    },
    /// Answer to a request.
    Response {
        /// Correlation id.
        id: u64,
        /// The answer.
        response: Response,
    },
    /// Pushed event.
    Event(Event),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip_as_json() {
        let requests = [
            RequestKind::GetState,
            RequestKind::Join {
                code: "OVL1-ABC".into(),
                name: "Ana".into(),
                as_owner: false,
            },
            RequestKind::SetHosting {
                hosting: Some(Hosting {
                    game: "Hytale".into(),
                    port: Some(5520),
                }),
            },
            RequestKind::CheckForUpdates,
            RequestKind::ApplyUpdate,
            RequestKind::SetUpdateChannel {
                channel: UpdateChannel::Nightly,
            },
            RequestKind::ApplyRelease {
                channel: UpdateChannel::Stable,
                version: "0.2.0".into(),
            },
            RequestKind::SetConnection {
                connection: ConnectionPrefs {
                    transport: TransportChoice::Tcp,
                    path: PathChoice::Shortcut,
                },
            },
            RequestKind::Admin {
                request: AdminCommand::CreateInvite { label: "luis".into() },
            },
            RequestKind::Admin {
                request: AdminCommand::PublishMove {
                    endpoints: vec!["203.0.113.4:443".parse().unwrap_or_else(|_| unreachable!())],
                },
            },
        ];
        for (id, command) in requests.into_iter().enumerate() {
            let request = Request {
                id: id as u64,
                command,
            };
            let json = serde_json::to_string(&request).unwrap_or_else(|e| panic!("{e}"));
            let back: Request = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(back, request);
        }
    }

    fn sample_member() -> Member {
        Member {
            node_id: 3,
            name: "Akira".into(),
            address: Ipv4Addr::new(10, 88, 0, 3),
            role: Role::Member,
            online: true,
            last_seen: 0,
            hosting: None,
            path: Some(PathKind::Relay),
            quality: Quality::default(),
            server_rtt_ms: Some(40),
            paths: vec![PathInfo {
                kind: PathKind::Direct,
                detail: Some("38.250.148.170:1198".into()),
                role: PathRole::Copies,
                score_ms: Some(61),
                quality: Quality::default(),
                dead: false,
            }],
            route: Some(RouteInfo {
                reason: RouteReason::Confirming {
                    to: PathKind::Direct,
                    count: 2,
                    needed: 5,
                },
                hold_left_secs: 0,
                recent_switches: 1,
                since_switch_secs: None,
            }),
            direct: DirectState::Retrying {
                attempts: 1,
                retry_in_secs: 20,
            },
            nat_strict: Some(true),
            racing: true,
            up_to_date: Some(true),
            version: Some("0.14.0".into()),
            note: Some(PathNote::DirectBothStrict),
        }
    }

    #[test]
    fn a_member_from_an_older_service_still_parses() {
        let json = r#"{"node_id":3,"name":"Akira","address":"10.88.0.3","role":"member","online":true,
            "last_seen":0,"hosting":null,"path":"relay","quality":{"rtt_ms":43,"loss_pct":0,"jitter_ms":1},
            "server_rtt_ms":40}"#;
        let member: Member = serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(member.paths, Vec::new());
        assert_eq!(member.direct, DirectState::Unavailable);
        assert_eq!(member.up_to_date, None);
        assert_eq!(member.version, None);
        assert_eq!(member.note, None);
    }

    #[test]
    fn every_response_variant_serializes() {
        let snapshot = Snapshot {
            service_version: "0.1.0".into(),
            reports: false,
            status: Status::Connected,
            network_name: Some("Friday".into()),
            me: None,
            transport: Some(Transport::Udp),
            server_quality: Quality::default(),
            server_address: Some("130.94.105.228:443".parse().unwrap_or_else(|e| panic!("{e}"))),
            public_address: None,
            nat_strict: Some(false),
            members: vec![sample_member()],
            hosting: None,
            chat: Vec::new(),
            problem: None,
            update_channel: Some(UpdateChannel::Nightly),
            update: Some(UpdateInfo {
                version: "0.2.0".into(),
                notes: "Fixes".into(),
                ready: true,
            }),
            connection: Some(ConnectionPrefs::default()),
            udp_retry_in_secs: Some(40),
        };
        let responses = [
            Response::Ok,
            Response::State(Box::new(snapshot.clone())),
            Response::Invite {
                id: 1,
                code: "OVL1-X".into(),
                expires_at: 9,
            },
            Response::Invites {
                invites: vec![InviteInfo {
                    id: 1,
                    label: "luis".into(),
                    expires_at: 9,
                }],
            },
            Response::Stats(ServerStats {
                uptime_secs: 1,
                online: 2,
                relayed_bytes: 3,
            }),
            Response::Update { update: None },
            Response::Update {
                update: Some(UpdateInfo {
                    version: "0.2.0".into(),
                    notes: String::new(),
                    ready: false,
                }),
            },
            Response::Error(Failure {
                code: FailureCode::Internal,
                detail: "x".into(),
            }),
        ];
        for response in responses {
            let message = ServiceMessage::Response { id: 3, response };
            let json = serde_json::to_string(&message).unwrap_or_else(|e| panic!("{e}"));
            let back: ServiceMessage = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(back, message);
        }
        let events = [
            Event::State(Box::new(snapshot)),
            Event::Chat(ChatMessage {
                id: 4,
                from: 1,
                from_name: "Ana".into(),
                text: "hi".into(),
                at: 5,
            }),
        ];
        for event in events {
            let message = ServiceMessage::Event(event);
            let json = serde_json::to_string(&message).unwrap_or_else(|e| panic!("{e}"));
            let back: ServiceMessage = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(back, message);
        }
    }

    #[test]
    fn json_shape_is_stable() {
        let json = serde_json::to_string(&RequestKind::Connect).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(json, r#"{"type":"connect"}"#);
        let failure = Response::Error(Failure {
            code: FailureCode::CodeRejected,
            detail: "used".into(),
        });
        let json = serde_json::to_string(&failure).unwrap_or_else(|e| panic!("{e}"));
        assert!(json.contains(r#""code":"code_rejected""#), "{json}");

        let json = serde_json::to_string(&RequestKind::CheckForUpdates).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(json, r#"{"type":"check_for_updates"}"#);
        let json = serde_json::to_string(&RequestKind::ApplyUpdate).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(json, r#"{"type":"apply_update"}"#);
        let update = Response::Update {
            update: Some(UpdateInfo {
                version: "0.2.0".into(),
                notes: "n".into(),
                ready: true,
            }),
        };
        let json = serde_json::to_string(&update).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            json,
            r#"{"type":"update","update":{"version":"0.2.0","notes":"n","ready":true}}"#
        );
    }

    #[test]
    fn a_snapshot_without_update_still_parses() {
        // Services from before updates existed do not send the field.
        let json = r#"{"service_version":"0.1.0","status":"connected","network_name":null,"me":null,
            "transport":null,"server_quality":{"rtt_ms":null,"loss_pct":null,"jitter_ms":null},
            "members":[],"hosting":null,"chat":[],"problem":null}"#;
        let snapshot: Snapshot = serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(snapshot.update, None);
        assert_eq!(snapshot.update_channel, None);
        assert_eq!(snapshot.connection, None);
        assert_eq!(snapshot.udp_retry_in_secs, None);
    }

    #[test]
    fn connection_choices_have_a_stable_shape() {
        let request = RequestKind::SetConnection {
            connection: ConnectionPrefs {
                transport: TransportChoice::Udp,
                path: PathChoice::Relay,
            },
        };
        let json = serde_json::to_string(&request).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            json,
            r#"{"type":"set_connection","connection":{"transport":"udp","path":"relay"}}"#
        );
        // Missing fields mean automatic.
        let prefs: ConnectionPrefs = serde_json::from_str("{}").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(prefs, ConnectionPrefs::default());
    }
}
