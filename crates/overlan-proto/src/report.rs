//! Diagnostic reports: members upload them to the network's server, and the
//! owner reads them back.
//!
//! A report is two byte strings, a gzip-compressed JSON summary followed by an
//! optional crash dump, sent as one blob in chunks that fit a control
//! message. The server never looks inside either; it stores them next to
//! each other and tells the owner what it knows from the header.
//!
//! The upload is stop-and-go with a window: [`ReportRequest::Begin`] opens it
//! (and may be repeated; it is idempotent), the server answers with the
//! offset it holds, and every [`ReportRequest::Chunk`] is answered with the
//! new offset, so a lost datagram only repeats the chunks after the last
//! answer. A server that never sends [`ReportReply::Enabled`] does not take
//! reports.

use serde::{Deserialize, Serialize};

use crate::error::DecodeError;
use crate::limits::MAX_GAME_CHARS;
use crate::types::NodeId;

/// Largest chunk of a report in one message (a control message is at most
/// 1200 bytes).
pub const REPORT_CHUNK: usize = 1000;

/// Largest compressed summary.
pub const MAX_SUMMARY_LEN: usize = 128 * 1024;

/// Largest crash dump.
pub const MAX_DUMP_LEN: usize = 512 * 1024;

/// Largest report (summary and dump together).
pub const MAX_REPORT_BYTES: usize = MAX_SUMMARY_LEN + MAX_DUMP_LEN;

/// Chunks the owner may ask for in one [`ReportRequest::Fetch`].
pub const MAX_FETCH_CHUNKS: u8 = 16;

/// Entries in one [`ReportReply::Listing`].
const MAX_LISTING: usize = 32;

/// Longest report id.
const MAX_ID_LEN: usize = 64;

/// What a report is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    /// What a game session measured, written when it ended.
    Session,
    /// The player stopped unexpectedly.
    Crash,
    /// The player describes a problem.
    Problem,
}

impl ReportKind {
    /// The kind as it appears in file names and ids.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Crash => "crash",
            Self::Problem => "problem",
        }
    }

    /// The kind with this slug.
    pub fn from_slug(slug: &str) -> Option<Self> {
        [Self::Session, Self::Crash, Self::Problem]
            .into_iter()
            .find(|kind| kind.slug() == slug)
    }
}

/// How a report starts: what the server needs to accept it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportHeader {
    /// Chosen by the sender and kept for every retry of the same report, so
    /// sending one twice stores it once.
    pub id: u64,
    /// What it is about.
    pub kind: ReportKind,
    /// The game's title, for the owner's list (may be empty).
    pub game: String,
    /// Bytes of compressed summary.
    pub summary_len: u32,
    /// Bytes of crash dump (zero for none).
    pub dump_len: u32,
}

impl ReportHeader {
    /// Bytes the whole report has.
    pub fn total(&self) -> u32 {
        self.summary_len.saturating_add(self.dump_len)
    }

    fn validate(&self) -> Result<(), DecodeError> {
        if self.summary_len == 0
            || self.summary_len as usize > MAX_SUMMARY_LEN
            || self.dump_len as usize > MAX_DUMP_LEN
        {
            return Err(DecodeError::Invalid("report size"));
        }
        validate_title(&self.game)
    }
}

fn validate_title(title: &str) -> Result<(), DecodeError> {
    if title.chars().count() > MAX_GAME_CHARS || title.chars().any(char::is_control) {
        return Err(DecodeError::Invalid("report title"));
    }
    Ok(())
}

/// Report operations of a client. The first two upload a report; the others
/// are the owner's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportRequest {
    /// Start (or resume) an upload.
    Begin(ReportHeader),
    /// The next part of the report.
    Chunk {
        /// The report's [`ReportHeader::id`].
        id: u64,
        /// Where `data` goes in the report.
        offset: u32,
        /// At most [`REPORT_CHUNK`] bytes.
        data: Vec<u8>,
    },
    /// Owner: the stored reports, newest first, from the `skip`th.
    List {
        /// Entries to skip.
        skip: u32,
    },
    /// Owner: up to `count` chunks of a stored report, from `offset`.
    Fetch {
        /// A [`ReportEntry::id`].
        id: String,
        /// Where to start in the report.
        offset: u32,
        /// How many chunks (at most [`MAX_FETCH_CHUNKS`]).
        count: u8,
    },
}

impl ReportRequest {
    pub(crate) fn validate(&self) -> Result<(), DecodeError> {
        match self {
            Self::Begin(header) => header.validate(),
            Self::Chunk { data, .. } if data.is_empty() || data.len() > REPORT_CHUNK => {
                Err(DecodeError::Invalid("report chunk size"))
            }
            Self::Fetch { id, count, .. } => {
                if *count == 0 || *count > MAX_FETCH_CHUNKS || split_id(id).is_none() {
                    return Err(DecodeError::Invalid("report fetch"));
                }
                Ok(())
            }
            Self::Chunk { .. } | Self::List { .. } => Ok(()),
        }
    }
}

/// Why the server turned a report down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportReject {
    /// The report is over the size limit or inconsistent.
    Invalid,
    /// This member sent too many reports (or too much) lately.
    RateLimited,
    /// The server is taking other reports; try again later.
    Busy,
    /// The server could not store it.
    Failed,
}

/// One stored report, as the owner's list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportEntry {
    /// Names the report in [`ReportRequest::Fetch`]: `<node>/<stamp>_<kind>`.
    pub id: String,
    /// Who sent it.
    pub node: NodeId,
    /// That member's name when the report arrived.
    pub member: String,
    /// Unix time in seconds when the server received it.
    pub at: u64,
    /// What it is about.
    pub kind: ReportKind,
    /// The game's title (may be empty).
    pub game: String,
    /// Bytes of compressed summary.
    pub summary_len: u32,
    /// Bytes of crash dump.
    pub dump_len: u32,
}

impl ReportEntry {
    fn validate(&self) -> Result<(), DecodeError> {
        if split_id(&self.id).is_none() {
            return Err(DecodeError::Invalid("report id"));
        }
        validate_title(&self.game)?;
        validate_title(&self.member)
    }
}

/// What the server tells a client about reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportReply {
    /// This server takes reports; sent with every welcome. Clients keep their
    /// reports on disk until they see it.
    Enabled {
        /// Largest report accepted, in bytes.
        max_bytes: u32,
    },
    /// The first `next` bytes of the report are held (an upload goes on from
    /// there).
    Ack {
        /// The report's id.
        id: u64,
        /// Bytes held.
        next: u32,
    },
    /// The whole report is on the server's disk (also the answer to a
    /// repeated upload).
    Stored {
        /// The report's id.
        id: u64,
    },
    /// The report was not accepted.
    Rejected {
        /// The report's id.
        id: u64,
        /// Why.
        reason: ReportReject,
    },
    /// Answer to [`ReportRequest::List`].
    Listing {
        /// The `skip` that was asked.
        skip: u32,
        /// Reports on the server.
        total: u32,
        /// The entries from `skip` on that fit one message.
        entries: Vec<ReportEntry>,
    },
    /// One chunk of a stored report.
    Data {
        /// The report's id.
        id: String,
        /// Where the chunk is in the report.
        offset: u32,
        /// Bytes the whole report has.
        total: u32,
        /// Bytes of compressed summary at the start of the report.
        summary_len: u32,
        /// The bytes.
        data: Vec<u8>,
    },
    /// The owner asked for a report that is not there.
    NotFound {
        /// The id that was asked.
        id: String,
    },
    /// Only the owner may list and read reports.
    Denied,
}

impl ReportReply {
    pub(crate) fn validate(&self) -> Result<(), DecodeError> {
        match self {
            Self::Listing { entries, .. } => {
                if entries.len() > MAX_LISTING {
                    return Err(DecodeError::Invalid("report listing"));
                }
                entries.iter().try_for_each(ReportEntry::validate)
            }
            Self::Data { id, data, .. } => {
                if split_id(id).is_none() || data.is_empty() || data.len() > REPORT_CHUNK {
                    return Err(DecodeError::Invalid("report data"));
                }
                Ok(())
            }
            Self::NotFound { id } if split_id(id).is_none() => Err(DecodeError::Invalid("report id")),
            _ => Ok(()),
        }
    }
}

/// A moment in UTC, to the second. Report ids carry one (see [`Utc::stamp`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utc {
    /// Year.
    pub year: u32,
    /// Month, 1 to 12.
    pub month: u32,
    /// Day, 1 to 31.
    pub day: u32,
    /// Hour, 0 to 23.
    pub hour: u32,
    /// Minute.
    pub minute: u32,
    /// Second.
    pub second: u32,
}

impl Utc {
    /// The moment `unix` seconds after 1970 (proleptic Gregorian calendar).
    pub fn from_unix(unix: u64) -> Self {
        let (days, secs) = (i64::try_from(unix / 86_400).unwrap_or(0), unix % 86_400);
        // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        let part = |n: i64| u32::try_from(n).unwrap_or(0);
        Self {
            year: part(year),
            month: part(month),
            day: part(day),
            hour: u32::try_from(secs / 3600).unwrap_or(0),
            minute: u32::try_from(secs % 3600 / 60).unwrap_or(0),
            second: u32::try_from(secs % 60).unwrap_or(0),
        }
    }

    /// Seconds after 1970.
    pub fn to_unix(self) -> Option<u64> {
        let (year, month, day) = (i64::from(self.year), i64::from(self.month), i64::from(self.day));
        let year = if month <= 2 { year - 1 } else { year };
        let era = year.div_euclid(400);
        let yoe = year - era * 400;
        let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        let secs = i64::from(self.hour) * 3600 + i64::from(self.minute) * 60 + i64::from(self.second);
        u64::try_from(days * 86_400 + secs).ok()
    }

    /// `YYYYMMDDTHHMMSSZ`, the stamp in report ids and file names.
    pub fn stamp(self) -> String {
        format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// The moment a [`Utc::stamp`] names.
    pub fn from_stamp(stamp: &str) -> Option<Self> {
        let number = |range: std::ops::Range<usize>| stamp.get(range)?.parse().ok();
        (stamp.len() == 16 && stamp.as_bytes()[8] == b'T' && stamp.ends_with('Z')).then_some(())?;
        Some(Self {
            year: number(0..4)?,
            month: number(4..6)?,
            day: number(6..8)?,
            hour: number(9..11)?,
            minute: number(11..13)?,
            second: number(13..15)?,
        })
    }
}

impl std::fmt::Display for Utc {
    /// `2026-12-18 10:15:00 UTC`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// Splits a report id into the member's node and the file stem
/// (`<stamp>_<kind>[_<n>]`), or `None` when it is not one the server hands
/// out. An id is never anything else than digits, a slash, and a name made of
/// letters, digits and underscores, so it cannot leave the report folder.
pub fn split_id(id: &str) -> Option<(NodeId, &str)> {
    if id.len() > MAX_ID_LEN {
        return None;
    }
    let (node, stem) = id.split_once('/')?;
    let node = node
        .parse::<u32>()
        .ok()
        .filter(|_| node.bytes().all(|b| b.is_ascii_digit()))?;
    let mut parts = stem.splitn(3, '_');
    let (stamp, kind, copy) = (parts.next()?, parts.next()?, parts.next());
    let stamp_ok = stamp.len() == 16
        && stamp.bytes().enumerate().all(|(i, b)| match i {
            8 => b == b'T',
            15 => b == b'Z',
            _ => b.is_ascii_digit(),
        });
    let copy_ok = copy.is_none_or(|n| !n.is_empty() && n.len() <= 4 && n.bytes().all(|b| b.is_ascii_digit()));
    (stamp_ok && ReportKind::from_slug(kind).is_some() && copy_ok).then_some((NodeId(node), stem))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{ClientMessage, ServerMessage};

    fn header() -> ReportHeader {
        ReportHeader {
            id: 7,
            kind: ReportKind::Crash,
            game: "Mario Kart".into(),
            summary_len: 900,
            dump_len: 20_000,
        }
    }

    fn entry() -> ReportEntry {
        ReportEntry {
            id: "3/20261218T101500Z_crash".into(),
            node: NodeId(3),
            member: "Ana".into(),
            at: 1_766_052_900,
            kind: ReportKind::Crash,
            game: "Mario Kart".into(),
            summary_len: 900,
            dump_len: 20_000,
        }
    }

    #[test]
    fn reports_round_trip() {
        for request in [
            ReportRequest::Begin(header()),
            ReportRequest::Chunk {
                id: 7,
                offset: 1000,
                data: vec![9; REPORT_CHUNK],
            },
            ReportRequest::List { skip: 8 },
            ReportRequest::Fetch {
                id: "3/20261218T101500Z_crash_2".into(),
                offset: 0,
                count: 16,
            },
        ] {
            let message = ClientMessage::Report(request);
            assert_eq!(ClientMessage::decode(&message.encode()), Ok(message));
        }
        for reply in [
            ReportReply::Enabled { max_bytes: 1 << 20 },
            ReportReply::Ack { id: 7, next: 2000 },
            ReportReply::Stored { id: 7 },
            ReportReply::Rejected {
                id: 7,
                reason: ReportReject::RateLimited,
            },
            ReportReply::Listing {
                skip: 0,
                total: 1,
                entries: vec![entry()],
            },
            ReportReply::Data {
                id: "3/20261218T101500Z_crash".into(),
                offset: 0,
                total: 5,
                summary_len: 3,
                data: vec![1; REPORT_CHUNK],
            },
            ReportReply::NotFound {
                id: "3/20261218T101500Z_crash".into(),
            },
            ReportReply::Denied,
        ] {
            let message = ServerMessage::Report(reply);
            assert_eq!(ServerMessage::decode(&message.encode()), Ok(message));
        }
    }

    #[test]
    fn a_full_chunk_fits_a_control_message() {
        let message = ClientMessage::Report(ReportRequest::Chunk {
            id: u64::MAX,
            offset: u32::MAX,
            data: vec![0; REPORT_CHUNK],
        });
        assert!(message.encode().len() <= crate::limits::MAX_CONTROL_LEN);
        let message = ServerMessage::Report(ReportReply::Data {
            id: "4294967295/20261218T101500Z_problem_9999".into(),
            offset: u32::MAX,
            total: u32::MAX,
            summary_len: u32::MAX,
            data: vec![0; REPORT_CHUNK],
        });
        assert!(message.encode().len() <= crate::limits::MAX_CONTROL_LEN);
    }

    #[test]
    fn sizes_and_titles_are_checked() {
        let bad = |request: ReportRequest| ClientMessage::decode(&ClientMessage::Report(request).encode());
        let mut huge = header();
        huge.dump_len = u32::try_from(MAX_DUMP_LEN).unwrap_or(0) + 1;
        assert!(bad(ReportRequest::Begin(huge)).is_err());
        let mut empty = header();
        empty.summary_len = 0;
        assert!(bad(ReportRequest::Begin(empty)).is_err());
        let mut long = header();
        long.game = "x".repeat(MAX_GAME_CHARS + 1);
        assert!(bad(ReportRequest::Begin(long)).is_err());
        assert!(
            bad(ReportRequest::Chunk {
                id: 1,
                offset: 0,
                data: vec![0; REPORT_CHUNK + 1]
            })
            .is_err()
        );
        assert!(
            bad(ReportRequest::Fetch {
                id: "1/20261218T101500Z_crash".into(),
                offset: 0,
                count: 0
            })
            .is_err()
        );
    }

    #[test]
    fn moments_round_trip_through_unix_time_and_stamps() {
        assert_eq!(Utc::from_unix(0).stamp(), "19700101T000000Z");
        assert_eq!(
            Utc::from_unix(1_766_052_900).to_string(),
            "2025-12-18 10:15:00 UTC"
        );
        for unix in [
            0,
            86_399,
            951_782_400,
            1_709_251_199,
            1_766_052_900,
            4_102_444_800,
        ] {
            let moment = Utc::from_unix(unix);
            assert_eq!(moment.to_unix(), Some(unix));
            assert_eq!(
                Utc::from_stamp(&moment.stamp()).and_then(Utc::to_unix),
                Some(unix)
            );
        }
        assert_eq!(Utc::from_stamp("nonsense"), None);
        assert_eq!(Utc::from_stamp("2026121XT101500Z"), None);
    }

    #[test]
    fn ids_cannot_leave_the_report_folder() {
        assert_eq!(
            split_id("12/20261218T101500Z_session"),
            Some((NodeId(12), "20261218T101500Z_session"))
        );
        assert!(split_id("12/20261218T101500Z_problem_3").is_some());
        for id in [
            "",
            "12",
            "../x/20261218T101500Z_crash",
            "12/../20261218T101500Z_crash",
            "12/20261218T101500Z_crash/..",
            "+12/20261218T101500Z_crash",
            "12/20261218T101500Z_other",
            "12/20261218T101500Z_crash_",
            "12/20261218T101500Z_crash_12345",
            "12/2026121810150Z_crash",
            "12\\20261218T101500Z_crash",
        ] {
            assert!(split_id(id).is_none(), "{id}");
        }
    }
}
