//! Messages exchanged between the GUI and the service.
//!
//! Everything is plain serializable data: the GUI never touches keys,
//! sockets or the virtual adapter. One request produces exactly one
//! response with the same `id`; the service also pushes [`Event`]s.

use std::net::{Ipv4Addr, SocketAddr};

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
    /// Downloaded and verified: [`RequestKind::ApplyUpdate`] can start it.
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

    #[test]
    fn every_response_variant_serializes() {
        let snapshot = Snapshot {
            service_version: "0.1.0".into(),
            status: Status::Connected,
            network_name: Some("Friday".into()),
            me: None,
            transport: Some(Transport::Udp),
            server_quality: Quality::default(),
            members: Vec::new(),
            hosting: None,
            chat: Vec::new(),
            problem: None,
            update: Some(UpdateInfo {
                version: "0.2.0".into(),
                notes: "Fixes".into(),
                ready: true,
            }),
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
    }
}
