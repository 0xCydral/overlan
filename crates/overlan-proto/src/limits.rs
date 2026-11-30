//! Protocol limits. Values outside these bounds are rejected on decode.

/// Maximum overlay MTU (bytes of IP packet carried in one datagram).
pub const MTU: u16 = 1380;

/// Largest datagram accepted from the network. Covers an MTU-sized packet
/// plus all headers with generous headroom, and every TCP frame.
pub const MAX_DATAGRAM_LEN: usize = 2048;

/// Largest encoded control message or handshake payload.
pub const MAX_CONTROL_LEN: usize = 1200;

/// Maximum length of a display name, in characters.
pub const MAX_NAME_CHARS: usize = 32;

/// Maximum length of a hosted game name, in characters.
pub const MAX_GAME_CHARS: usize = 48;

/// Maximum length of a chat message, in characters.
pub const MAX_CHAT_CHARS: usize = 1000;

/// Maximum length of a network name, in bytes (UTF-8).
pub const MAX_NETWORK_NAME_LEN: usize = 32;

/// Maximum number of endpoints in an invite or move notice.
pub const MAX_SERVER_ENDPOINTS: usize = 4;

/// Maximum number of candidate endpoints exchanged for hole punching.
pub const MAX_CANDIDATES: usize = 8;

/// Maximum number of members in one network.
pub const MAX_MEMBERS: usize = 250;

/// Maximum number of chat entries sent as history.
pub const MAX_CHAT_HISTORY: usize = 50;

/// Maximum entries in one route report between peers (fits in
/// [`MAX_CONTROL_LEN`] with room to spare).
pub const MAX_ROUTE_REPORTS: usize = 100;
