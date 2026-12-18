//! Diagnostic reports from the members: assembled in memory while they
//! arrive, written to disk off the packet path, listed and read back for the
//! owner.
//!
//! - [`ReportHub`] is the sans-I/O part [`crate::core::ServerCore`] drives:
//!   it checks and rate-limits uploads, collects their chunks and hands
//!   finished reports (and the owner's list and read requests) to the
//!   network layer as [`ReportJob`]s.
//! - [`ReportStore`] is the disk part. The network layer runs jobs on the
//!   blocking pool, so the relay never waits for a disk.
//!
//! On disk, every member has a folder `<node>-<name>` holding, per report,
//! `<UTC stamp>_<kind>.json.gz` (the summary), `.dmp` (the crash dump, if
//! any) and `.meta` (a few facts for the list). The summary is written last,
//! so a report appears in the list only when it is complete. A folder is
//! kept under a size quota by dropping its oldest reports, and every report
//! is dropped after the retention period.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use overlan_proto::NodeId;
use overlan_proto::report::{
    MAX_REPORT_BYTES, REPORT_CHUNK, ReportEntry, ReportHeader, ReportKind, ReportReject, ReportReply,
    ReportRequest, split_id,
};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::limiter::TokenBucket;

/// What each member may keep on disk.
pub const DEFAULT_MEMBER_QUOTA: u64 = 20 * 1024 * 1024;
/// How long a report is kept.
pub const DEFAULT_RETENTION: Duration = Duration::from_secs(30 * 24 * 3600);
/// Uploads being assembled at once, across all members.
const MAX_ACTIVE: usize = 16;
/// An upload that got nothing for this long is forgotten.
const UPLOAD_IDLE: Duration = Duration::from_secs(120);
/// How long a stored report's id is remembered, so a repeated upload is
/// answered instead of stored again.
const DONE_MEMORY: Duration = Duration::from_secs(3600);
/// Reports per member: a burst of six, then one every five minutes.
const BEGIN_RATE: f64 = 1.0 / 300.0;
const BEGIN_BURST: f64 = 6.0;
/// Bytes per member: two reports' worth in a burst, then 2 MiB an hour.
const BYTES_RATE: f64 = 2.0 * 1024.0 * 1024.0 / 3600.0;
const BYTES_BURST: f64 = 2.0 * 1024.0 * 1024.0;
/// Owner reads: a burst of 40, then 20 a second.
const READ_RATE: f64 = 20.0;
const READ_BURST: f64 = 40.0;
/// A listing message stays under this many encoded bytes (the limit of a
/// control message is 1200).
const LISTING_BUDGET: usize = 1100;

/// Where reports go and how long they stay.
#[derive(Debug, Clone)]
pub struct ReportConfig {
    /// The folder every member's folder lives in.
    pub dir: PathBuf,
    /// Bytes one member may keep.
    pub member_quota: u64,
    /// How long a report is kept.
    pub retention: Duration,
}

impl ReportConfig {
    /// The default quota and retention, in `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            member_quota: DEFAULT_MEMBER_QUOTA,
            retention: DEFAULT_RETENTION,
        }
    }
}

// ----------------------------------------------------------------------- jobs

/// Disk work the network layer runs off the packet path.
#[derive(Debug)]
pub enum ReportJob {
    /// Write a finished upload.
    Store {
        /// The sender.
        node: NodeId,
        /// The sender's name now.
        member: String,
        /// Unix seconds now.
        at: u64,
        /// What the sender announced.
        header: ReportHeader,
        /// The summary followed by the dump.
        blob: Vec<u8>,
    },
    /// The owner asks for the list.
    List {
        /// The owner.
        node: NodeId,
        /// Entries to skip.
        skip: u32,
    },
    /// The owner asks for parts of a report.
    Fetch {
        /// The owner.
        node: NodeId,
        /// The report.
        id: String,
        /// Where to start.
        offset: u32,
        /// How many chunks.
        count: u8,
    },
}

/// What a [`ReportJob`] produced.
#[derive(Debug)]
pub struct ReportOutcome {
    /// Who the replies are for.
    pub node: NodeId,
    /// The id of the stored upload, when it was stored.
    pub stored: Option<u64>,
    /// What to tell the member.
    pub replies: Vec<ReportReply>,
}

impl ReportJob {
    /// Does the disk work.
    pub fn run(self, store: &ReportStore) -> ReportOutcome {
        match self {
            Self::Store {
                node,
                member,
                at,
                header,
                blob,
            } => {
                let id = header.id;
                match store.store(node, &member, at, &header, &blob) {
                    Ok(()) => ReportOutcome {
                        node,
                        stored: Some(id),
                        replies: vec![ReportReply::Stored { id }],
                    },
                    Err(err) => {
                        warn!(%node, %err, "could not store a report");
                        ReportOutcome {
                            node,
                            stored: None,
                            replies: vec![ReportReply::Rejected {
                                id,
                                reason: ReportReject::Failed,
                            }],
                        }
                    }
                }
            }
            Self::List { node, skip } => {
                let reply = match store.list(skip) {
                    Ok(listing) => listing,
                    Err(err) => {
                        warn!(%err, "could not list the reports");
                        ReportReply::Listing {
                            skip,
                            total: 0,
                            entries: Vec::new(),
                        }
                    }
                };
                ReportOutcome {
                    node,
                    stored: None,
                    replies: vec![reply],
                }
            }
            Self::Fetch {
                node,
                id,
                offset,
                count,
            } => {
                let replies = store.fetch(&id, offset, count).unwrap_or_else(|err| {
                    debug!(%err, "report not readable");
                    vec![ReportReply::NotFound { id }]
                });
                ReportOutcome {
                    node,
                    stored: None,
                    replies,
                }
            }
        }
    }
}

// ------------------------------------------------------------------------ hub

#[derive(Debug)]
struct Upload {
    header: ReportHeader,
    data: Vec<u8>,
    last: Instant,
}

#[derive(Debug)]
struct MemberLimits {
    begins: TokenBucket,
    bytes: TokenBucket,
    reads: TokenBucket,
}

/// The in-memory side of the reports: uploads under way, rate limits and the
/// disk jobs waiting for the network layer.
#[derive(Debug)]
pub struct ReportHub {
    store: ReportStore,
    uploads: HashMap<NodeId, Upload>,
    limits: HashMap<NodeId, MemberLimits>,
    done: HashMap<(NodeId, u64), Instant>,
    jobs: Vec<ReportJob>,
}

/// Who sends a report request.
#[derive(Debug, Clone, Copy)]
pub struct Sender<'a> {
    /// The member.
    pub node: NodeId,
    /// Its name.
    pub name: &'a str,
    /// It is the network's owner.
    pub owner: bool,
}

impl ReportHub {
    /// A hub storing into `config.dir`.
    pub fn new(config: ReportConfig) -> Self {
        Self {
            store: ReportStore::new(config),
            uploads: HashMap::new(),
            limits: HashMap::new(),
            done: HashMap::new(),
            jobs: Vec::new(),
        }
    }

    /// The disk side, for the network layer.
    pub fn store(&self) -> ReportStore {
        self.store.clone()
    }

    /// Disk work waiting to run.
    pub fn take_jobs(&mut self) -> Vec<ReportJob> {
        std::mem::take(&mut self.jobs)
    }

    /// A job finished: remembers a stored upload and returns the replies.
    pub fn finished(&mut self, outcome: ReportOutcome, now: Instant) -> (NodeId, Vec<ReportReply>) {
        if let Some(id) = outcome.stored {
            self.done.insert((outcome.node, id), now);
        }
        (outcome.node, outcome.replies)
    }

    /// Housekeeping, about once a second.
    pub fn tick(&mut self, now: Instant) {
        self.uploads
            .retain(|_, upload| now.saturating_duration_since(upload.last) < UPLOAD_IDLE);
        self.done
            .retain(|_, at| now.saturating_duration_since(*at) < DONE_MEMORY);
        // Full buckets carry no news.
        self.limits.retain(|_, l| {
            let mut probe = (l.begins.clone(), l.bytes.clone());
            !(probe.0.take(BEGIN_BURST, now) && probe.1.take(BYTES_BURST, now))
        });
    }

    /// Handles a request and returns the immediate answers (disk work goes
    /// to [`ReportHub::take_jobs`]).
    pub fn handle(
        &mut self,
        sender: Sender<'_>,
        request: ReportRequest,
        now: Instant,
        unix: u64,
    ) -> Vec<ReportReply> {
        match request {
            ReportRequest::Begin(header) => self.begin(sender, header, now),
            ReportRequest::Chunk { id, offset, data } => self.chunk(sender, id, offset, &data, now, unix),
            ReportRequest::List { skip } => self.owner_job(
                sender,
                now,
                ReportJob::List {
                    node: sender.node,
                    skip,
                },
            ),
            ReportRequest::Fetch { id, offset, count } => self.owner_job(
                sender,
                now,
                ReportJob::Fetch {
                    node: sender.node,
                    id,
                    offset,
                    count,
                },
            ),
        }
    }

    fn limits(&mut self, node: NodeId, now: Instant) -> &mut MemberLimits {
        self.limits.entry(node).or_insert_with(|| MemberLimits {
            begins: TokenBucket::new(BEGIN_RATE, BEGIN_BURST, now),
            bytes: TokenBucket::new(BYTES_RATE, BYTES_BURST, now),
            reads: TokenBucket::new(READ_RATE, READ_BURST, now),
        })
    }

    fn owner_job(&mut self, sender: Sender<'_>, now: Instant, job: ReportJob) -> Vec<ReportReply> {
        if !sender.owner {
            warn!(node = %sender.node, "report read by a member that is not the owner");
            return vec![ReportReply::Denied];
        }
        if self.limits(sender.node, now).reads.take(1.0, now) {
            self.jobs.push(job);
        }
        Vec::new()
    }

    fn begin(&mut self, sender: Sender<'_>, header: ReportHeader, now: Instant) -> Vec<ReportReply> {
        let id = header.id;
        let reject = |reason| vec![ReportReply::Rejected { id, reason }];
        if self.done.contains_key(&(sender.node, id)) {
            return vec![ReportReply::Stored { id }];
        }
        // The same upload again (a retry, a reconnect): say where it is.
        if let Some(upload) = self.uploads.get_mut(&sender.node)
            && upload.header.id == id
        {
            upload.last = now;
            return vec![ReportReply::Ack {
                id,
                next: held(upload),
            }];
        }
        if header.total() as usize > MAX_REPORT_BYTES {
            return reject(ReportReject::Invalid);
        }
        let others = self.uploads.len() - usize::from(self.uploads.contains_key(&sender.node));
        let busy_with_own = self
            .uploads
            .get(&sender.node)
            .is_some_and(|u| now.saturating_duration_since(u.last) < Duration::from_secs(30));
        if others >= MAX_ACTIVE || busy_with_own {
            return reject(ReportReject::Busy);
        }
        let total = f64::from(header.total());
        let limits = self.limits(sender.node, now);
        if !limits.begins.take(1.0, now) || !limits.bytes.take(total, now) {
            warn!(node = %sender.node, "report rate limit");
            return reject(ReportReject::RateLimited);
        }
        self.uploads.insert(
            sender.node,
            Upload {
                data: Vec::with_capacity(header.total() as usize),
                header,
                last: now,
            },
        );
        vec![ReportReply::Ack { id, next: 0 }]
    }

    fn chunk(
        &mut self,
        sender: Sender<'_>,
        id: u64,
        offset: u32,
        bytes: &[u8],
        now: Instant,
        unix: u64,
    ) -> Vec<ReportReply> {
        let Some(upload) = self.uploads.get_mut(&sender.node).filter(|u| u.header.id == id) else {
            // Forgotten (idle, a restart): the sender starts again.
            return Vec::new();
        };
        upload.last = now;
        let held_now = held(upload);
        let fits = upload.data.len() + bytes.len() <= upload.header.total() as usize;
        if offset == held_now && fits {
            upload.data.extend_from_slice(bytes);
        } else if offset == held_now {
            self.uploads.remove(&sender.node);
            return vec![ReportReply::Rejected {
                id,
                reason: ReportReject::Invalid,
            }];
        }
        let held_now = held(upload);
        if held_now < upload.header.total() {
            return vec![ReportReply::Ack { id, next: held_now }];
        }
        let Some(upload) = self.uploads.remove(&sender.node) else {
            return Vec::new();
        };
        self.jobs.push(ReportJob::Store {
            node: sender.node,
            member: sender.name.to_owned(),
            at: unix,
            header: upload.header,
            blob: upload.data,
        });
        // The member is told when the disk has it.
        Vec::new()
    }
}

fn held(upload: &Upload) -> u32 {
    u32::try_from(upload.data.len()).unwrap_or(u32::MAX)
}

// ---------------------------------------------------------------------- store

/// The reports on disk.
#[derive(Debug, Clone)]
pub struct ReportStore {
    config: Arc<ReportConfig>,
}

/// What is kept next to a report's summary for the list.
#[derive(Debug, Serialize, Deserialize)]
struct Meta {
    member: String,
    game: String,
}

/// One report found on disk.
struct Found {
    folder: PathBuf,
    node: NodeId,
    stem: String,
}

impl Found {
    fn file(&self, extension: &str) -> PathBuf {
        self.folder.join(format!("{}.{extension}", self.stem))
    }

    fn id(&self) -> String {
        format!("{}/{}", self.node.0, self.stem)
    }

    /// Bytes of every file of the report.
    fn size(&self) -> u64 {
        ["json.gz", "dmp", "meta"]
            .iter()
            .filter_map(|e| fs::metadata(self.file(e)).ok())
            .map(|m| m.len())
            .sum()
    }

    fn remove(&self) {
        for extension in ["json.gz", "dmp", "meta"] {
            let _ = fs::remove_file(self.file(extension));
        }
    }
}

impl ReportStore {
    /// A store with this configuration.
    pub fn new(config: ReportConfig) -> Self {
        Self {
            config: Arc::new(config),
        }
    }

    /// The member's folder, if it has one.
    fn folder_of(&self, node: NodeId) -> Option<PathBuf> {
        let prefix = format!("{}-", node.0);
        fs::read_dir(&self.config.dir)
            .ok()?
            .filter_map(Result::ok)
            .find(|e| e.file_name().to_string_lossy().starts_with(&prefix) && e.path().is_dir())
            .map(|e| e.path())
    }

    fn folders(&self) -> Vec<(NodeId, PathBuf)> {
        let Ok(entries) = fs::read_dir(&self.config.dir) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let node = name.split_once('-')?.0.parse().ok()?;
                Some((NodeId(node), e.path()))
            })
            .collect()
    }

    /// The reports in a folder, oldest first (the stamp sorts by time).
    fn reports_in(node: NodeId, folder: &Path) -> Vec<Found> {
        let Ok(entries) = fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut found: Vec<Found> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let stem = name.strip_suffix(".json.gz")?.to_owned();
                split_id(&format!("{}/{stem}", node.0))?;
                Some(Found {
                    folder: folder.to_path_buf(),
                    node,
                    stem,
                })
            })
            .collect();
        found.sort_by(|a, b| a.stem.cmp(&b.stem));
        found
    }

    fn all(&self) -> Vec<Found> {
        self.folders()
            .into_iter()
            .flat_map(|(node, folder)| Self::reports_in(node, &folder))
            .collect()
    }

    /// Writes a report, then drops the member's oldest ones while it is over
    /// its quota.
    pub fn store(
        &self,
        node: NodeId,
        member: &str,
        at: u64,
        header: &ReportHeader,
        blob: &[u8],
    ) -> io::Result<()> {
        let split = header.summary_len as usize;
        if blob.len() != header.total() as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "size mismatch"));
        }
        let folder = match self.folder_of(node) {
            Some(folder) => folder,
            None => {
                let folder = self.config.dir.join(format!("{}-{}", node.0, slug(member)));
                fs::create_dir_all(&folder)?;
                folder
            }
        };
        let stamp = stamp_of(at);
        let kind = header.kind.slug();
        let mut stem = format!("{stamp}_{kind}");
        let mut copy = 0;
        while folder.join(format!("{stem}.json.gz")).exists() {
            copy += 1;
            stem = format!("{stamp}_{kind}_{copy}");
        }
        let found = Found { folder, node, stem };
        let (summary, dump) = blob.split_at(split);
        if !dump.is_empty() {
            write_file(&found.file("dmp"), dump)?;
        }
        let meta = serde_json::to_vec(&Meta {
            member: member.to_owned(),
            game: header.game.clone(),
        })?;
        write_file(&found.file("meta"), &meta)?;
        // The summary last: its presence is what makes a report complete.
        let written = write_file(&found.file("json.gz"), summary);
        if written.is_err() {
            found.remove();
        }
        written?;
        info!(%node, id = %found.id(), bytes = blob.len(), "report stored");
        self.enforce_quota(node, &found.folder);
        Ok(())
    }

    fn enforce_quota(&self, node: NodeId, folder: &Path) {
        let mut reports = Self::reports_in(node, folder);
        let mut used: u64 = reports.iter().map(Found::size).sum();
        // Always keep the newest.
        while used > self.config.member_quota && reports.len() > 1 {
            let oldest = reports.remove(0);
            used = used.saturating_sub(oldest.size());
            debug!(%node, id = %oldest.id(), "report dropped for the quota");
            oldest.remove();
        }
    }

    /// Drops reports older than the retention, strays left by a crash while
    /// writing, and empty folders. Returns the number of reports dropped.
    pub fn prune(&self, now_unix: u64) -> usize {
        let oldest = now_unix.saturating_sub(self.config.retention.as_secs());
        let mut dropped = 0;
        for (node, folder) in self.folders() {
            let reports = Self::reports_in(node, &folder);
            for report in &reports {
                let stamp = report.stem.split('_').next().unwrap_or_default();
                if unix_of(stamp).is_some_and(|at| at < oldest) {
                    report.remove();
                    dropped += 1;
                }
            }
            remove_strays(&folder, &reports);
            // Fails (and keeps the folder) unless it is empty.
            let _ = fs::remove_dir(&folder);
        }
        if dropped > 0 {
            info!(dropped, "old reports dropped");
        }
        dropped
    }

    /// The `skip`th report on, newest first, as many as fit a message.
    pub fn list(&self, skip: u32) -> io::Result<ReportReply> {
        let mut all = self.all();
        all.sort_by(|a, b| b.stem.cmp(&a.stem).then(b.node.cmp(&a.node)));
        let total = u32::try_from(all.len()).unwrap_or(u32::MAX);
        let mut entries = Vec::new();
        for found in all.iter().skip(skip as usize) {
            let Some(entry) = entry_of(found) else {
                continue;
            };
            entries.push(entry);
            let probe = ReportReply::Listing {
                skip,
                total,
                entries: entries.clone(),
            };
            if overlan_proto::control::ServerMessage::Report(probe)
                .encode()
                .len()
                > LISTING_BUDGET
            {
                entries.pop();
                break;
            }
        }
        Ok(ReportReply::Listing { skip, total, entries })
    }

    /// Up to `count` chunks of a report from `offset` (the summary and then
    /// the dump, as one run of bytes).
    pub fn fetch(&self, id: &str, offset: u32, count: u8) -> io::Result<Vec<ReportReply>> {
        let not_found = || io::Error::from(io::ErrorKind::NotFound);
        let (node, stem) = split_id(id).ok_or_else(not_found)?;
        let folder = self.folder_of(node).ok_or_else(not_found)?;
        let found = Found {
            folder,
            node,
            stem: stem.to_owned(),
        };
        let summary_len = fs::metadata(found.file("json.gz"))?.len();
        let dump_len = fs::metadata(found.file("dmp")).map_or(0, |m| m.len());
        let total = summary_len + dump_len;
        let to_u32 = |n: u64| u32::try_from(n).map_err(|_| io::Error::from(io::ErrorKind::InvalidData));
        let mut replies = Vec::new();
        let mut at = u64::from(offset);
        let end = (at + u64::from(count) * REPORT_CHUNK as u64).min(total);
        while at < end {
            let len = (end - at).min(REPORT_CHUNK as u64);
            // A chunk never straddles the two files: the next one starts at
            // the dump.
            let (file, from, len) = if at < summary_len {
                (found.file("json.gz"), at, len.min(summary_len - at))
            } else {
                (found.file("dmp"), at - summary_len, len)
            };
            let mut data = vec![0; usize::try_from(len).unwrap_or(0)];
            let mut file = File::open(file)?;
            file.seek(SeekFrom::Start(from))?;
            file.read_exact(&mut data)?;
            replies.push(ReportReply::Data {
                id: id.to_owned(),
                offset: to_u32(at)?,
                total: to_u32(total)?,
                summary_len: to_u32(summary_len)?,
                data,
            });
            at += len;
        }
        if replies.is_empty() {
            return Err(not_found());
        }
        Ok(replies)
    }
}

fn entry_of(found: &Found) -> Option<ReportEntry> {
    let (stamp, rest) = found.stem.split_once('_')?;
    let kind = ReportKind::from_slug(rest.split('_').next()?)?;
    let meta: Meta = fs::read(found.file("meta"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Meta {
            member: String::new(),
            game: String::new(),
        });
    Some(ReportEntry {
        id: found.id(),
        node: found.node,
        member: meta.member,
        at: unix_of(stamp)?,
        kind,
        game: meta.game,
        summary_len: u32::try_from(fs::metadata(found.file("json.gz")).ok()?.len()).ok()?,
        dump_len: fs::metadata(found.file("dmp"))
            .ok()
            .and_then(|m| u32::try_from(m.len()).ok())
            .unwrap_or(0),
    })
}

/// Deletes what a crash left half-written: files that belong to no complete
/// report and are not new.
fn remove_strays(folder: &Path, reports: &[Found]) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let complete = reports.iter().any(|r| {
            name.strip_prefix(&r.stem)
                .is_some_and(|rest| rest.starts_with('.'))
        });
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > Duration::from_secs(3600)));
        if !complete && old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Writes through a temporary name, so a reader never sees half a file.
fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let staging = path.with_extension("tmp");
    let mut file = File::create(&staging)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(staging, path)
}

/// A name that is safe in a folder name: letters, digits, `-` and `_`.
fn slug(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(24)
        .collect();
    if slug.is_empty() {
        "member".to_owned()
    } else {
        slug
    }
}

/// `YYYYMMDDTHHMMSSZ` for a Unix time in seconds.
fn stamp_of(unix: u64) -> String {
    let (days, secs) = (unix / 86_400, unix % 86_400);
    let (year, month, day) = civil_from_days(i64::try_from(days).unwrap_or(0));
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// The Unix time of a stamp made by [`stamp_of`].
fn unix_of(stamp: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| stamp.get(range)?.parse::<i64>().ok();
    let days = days_from_civil(number(0..4)?, number(4..6)?, number(6..8)?);
    u64::try_from(days * 86_400 + number(9..11)? * 3600 + number(11..13)? * 60 + number(13..15)?).ok()
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("overlan-reports-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn header(id: u64, kind: ReportKind, summary: usize, dump: usize) -> ReportHeader {
        ReportHeader {
            id,
            kind,
            game: "Mario Kart".into(),
            summary_len: u32::try_from(summary).unwrap_or(0),
            dump_len: u32::try_from(dump).unwrap_or(0),
        }
    }

    #[test]
    fn stamps_round_trip() {
        assert_eq!(stamp_of(0), "19700101T000000Z");
        assert_eq!(stamp_of(1_766_052_900), "20251218T101500Z");
        for unix in [
            0,
            86_399,
            951_782_400,
            1_709_251_199,
            1_766_052_900,
            4_102_444_800,
        ] {
            assert_eq!(unix_of(&stamp_of(unix)), Some(unix));
        }
        assert_eq!(unix_of("nonsense"), None);
    }

    #[test]
    fn folder_names_are_safe() {
        assert_eq!(slug("Ana María"), "Ana_Mar_a");
        assert_eq!(slug("../../etc"), "______etc");
        assert_eq!(slug(""), "member");
        assert_eq!(slug(&"x".repeat(100)).len(), 24);
    }

    #[test]
    fn a_stored_report_is_listed_and_read_back_in_chunks() {
        let dir = temp("roundtrip");
        let store = ReportStore::new(ReportConfig::new(&dir));
        let summary = vec![1u8; 1500];
        let dump = vec![2u8; 2500];
        let blob = [summary.clone(), dump.clone()].concat();
        store
            .store(
                NodeId(4),
                "Ana",
                1_766_052_900,
                &header(1, ReportKind::Crash, 1500, 2500),
                &blob,
            )
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(dir.join("4-Ana").join("20251218T101500Z_crash.dmp").exists());

        let ReportReply::Listing { total, entries, .. } = store.list(0).unwrap_or_else(|e| panic!("{e}"))
        else {
            panic!("a listing");
        };
        assert_eq!(total, 1);
        assert_eq!(entries[0].id, "4/20251218T101500Z_crash");
        assert_eq!(
            (entries[0].member.as_str(), entries[0].game.as_str()),
            ("Ana", "Mario Kart")
        );
        assert_eq!((entries[0].summary_len, entries[0].dump_len), (1500, 2500));

        let mut got = Vec::new();
        let mut offset = 0;
        while offset < 4000 {
            let replies = store
                .fetch(&entries[0].id, offset, 16)
                .unwrap_or_else(|e| panic!("{e}"));
            for reply in replies {
                let ReportReply::Data {
                    offset: at,
                    data,
                    total,
                    ..
                } = reply
                else {
                    panic!("data");
                };
                assert_eq!((at as usize, total), (got.len(), 4000));
                got.extend_from_slice(&data);
            }
            offset = u32::try_from(got.len()).unwrap_or(0);
        }
        assert_eq!(got, blob);
        assert!(store.fetch("4/20251218T101500Z_session", 0, 1).is_err());
        assert!(store.fetch("9/20251218T101500Z_crash", 0, 1).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn two_reports_in_one_second_keep_apart() {
        let dir = temp("same-second");
        let store = ReportStore::new(ReportConfig::new(&dir));
        for id in 0..3 {
            store
                .store(
                    NodeId(1),
                    "Ana",
                    100,
                    &header(id, ReportKind::Session, 3, 0),
                    b"abc",
                )
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let names: Vec<String> = ReportStore::reports_in(NodeId(1), &dir.join("1-Ana"))
            .into_iter()
            .map(|f| f.stem)
            .collect();
        assert_eq!(
            names,
            [
                "19700101T000140Z_session",
                "19700101T000140Z_session_1",
                "19700101T000140Z_session_2"
            ]
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_quota_drops_the_oldest_and_keeps_the_newest() {
        let dir = temp("quota");
        let mut config = ReportConfig::new(&dir);
        config.member_quota = 1100;
        let store = ReportStore::new(config);
        for at in 0..5u64 {
            store
                .store(
                    NodeId(2),
                    "Luis",
                    at * 10,
                    &header(at, ReportKind::Session, 300, 0),
                    &[7; 300],
                )
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let kept: Vec<String> = ReportStore::reports_in(NodeId(2), &dir.join("2-Luis"))
            .into_iter()
            .map(|f| f.stem)
            .collect();
        // Each report is 300 bytes plus a small note: three fit 1100.
        assert_eq!(kept.len(), 3);
        assert!(kept.last().is_some_and(|s| s.starts_with("19700101T000040Z")));
        // Another member is not affected.
        store
            .store(
                NodeId(3),
                "Eva",
                5,
                &header(9, ReportKind::Session, 300, 0),
                &[7; 300],
            )
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(ReportStore::reports_in(NodeId(3), &dir.join("3-Eva")).len(), 1);
        // A report bigger than the whole quota is still kept.
        store
            .store(
                NodeId(4),
                "Big",
                5,
                &header(9, ReportKind::Crash, 2000, 0),
                &[7; 2000],
            )
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(ReportStore::reports_in(NodeId(4), &dir.join("4-Big")).len(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn pruning_drops_old_reports_and_empty_folders() {
        let dir = temp("prune");
        let mut config = ReportConfig::new(&dir);
        config.retention = Duration::from_secs(1000);
        let store = ReportStore::new(config);
        store
            .store(
                NodeId(1),
                "Old",
                100,
                &header(1, ReportKind::Crash, 3, 3),
                b"abcdef",
            )
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .store(
                NodeId(2),
                "Mixed",
                100,
                &header(2, ReportKind::Crash, 3, 0),
                b"abc",
            )
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .store(
                NodeId(2),
                "Mixed",
                1900,
                &header(3, ReportKind::Crash, 3, 0),
                b"abc",
            )
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.prune(2000), 2);
        assert!(!dir.join("1-Old").exists(), "an empty folder goes too");
        let left = ReportStore::reports_in(NodeId(2), &dir.join("2-Mixed"));
        assert_eq!(left.len(), 1);
        assert!(left[0].stem.starts_with("19700101T003140Z"));
        assert!(!dir.join("2-Mixed").join("19700101T000140Z_crash.meta").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn listing_pages_stay_within_a_message() {
        let dir = temp("paging");
        let store = ReportStore::new(ReportConfig::new(&dir));
        let name = "ñ".repeat(32);
        for at in 0..40u64 {
            let mut h = header(at, ReportKind::Session, 3, 0);
            h.game = "é".repeat(48);
            store
                .store(NodeId(1), &name, at, &h, b"abc")
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let mut seen = 0;
        loop {
            let ReportReply::Listing { entries, total, skip } =
                store.list(seen).unwrap_or_else(|e| panic!("{e}"))
            else {
                panic!("a listing");
            };
            assert_eq!(total, 40);
            let size = overlan_proto::control::ServerMessage::Report(ReportReply::Listing {
                skip,
                total,
                entries: entries.clone(),
            })
            .encode()
            .len();
            assert!(size <= overlan_proto::limits::MAX_CONTROL_LEN, "{size}");
            if entries.is_empty() {
                break;
            }
            seen += u32::try_from(entries.len()).unwrap_or(0);
        }
        assert_eq!(seen, 40);
        let _ = fs::remove_dir_all(dir);
    }

    fn owner() -> Sender<'static> {
        Sender {
            node: NodeId(1),
            name: "Owner",
            owner: true,
        }
    }

    fn member(node: u32) -> Sender<'static> {
        Sender {
            node: NodeId(node),
            name: "Ana",
            owner: false,
        }
    }

    /// A whole upload; returns the answer to its start.
    fn upload(hub: &mut ReportHub, who: Sender<'_>, id: u64, size: usize, now: Instant) -> Vec<ReportReply> {
        let begun = hub.handle(
            who,
            ReportRequest::Begin(header(id, ReportKind::Crash, 10, size - 10)),
            now,
            5,
        );
        if matches!(begun.as_slice(), [ReportReply::Ack { .. }]) {
            for (n, chunk) in vec![9u8; size].chunks(REPORT_CHUNK).enumerate() {
                let offset = u32::try_from(n * REPORT_CHUNK).unwrap_or(0);
                hub.handle(
                    who,
                    ReportRequest::Chunk {
                        id,
                        offset,
                        data: chunk.to_vec(),
                    },
                    now,
                    5,
                );
            }
        }
        begun
    }

    #[test]
    fn an_upload_is_assembled_in_order_and_handed_to_the_disk() {
        let mut hub = ReportHub::new(ReportConfig::new(temp("hub-order")));
        let now = Instant::now();
        let replies = hub.handle(
            member(2),
            ReportRequest::Begin(header(5, ReportKind::Crash, 10, 2490)),
            now,
            5,
        );
        assert_eq!(replies, [ReportReply::Ack { id: 5, next: 0 }]);
        let chunk = |offset: u32| ReportRequest::Chunk {
            id: 5,
            offset,
            data: vec![1; 1000],
        };
        // A chunk from the future is not taken: the answer says where we are.
        assert_eq!(
            hub.handle(member(2), chunk(1000), now, 5),
            [ReportReply::Ack { id: 5, next: 0 }]
        );
        assert_eq!(
            hub.handle(member(2), chunk(0), now, 5),
            [ReportReply::Ack { id: 5, next: 1000 }]
        );
        // The same chunk again changes nothing.
        assert_eq!(
            hub.handle(member(2), chunk(0), now, 5),
            [ReportReply::Ack { id: 5, next: 1000 }]
        );
        // Beginning again says where it is, even from another connection.
        assert_eq!(
            hub.handle(
                member(2),
                ReportRequest::Begin(header(5, ReportKind::Crash, 10, 2490)),
                now,
                5
            ),
            [ReportReply::Ack { id: 5, next: 1000 }]
        );
        assert_eq!(
            hub.handle(member(2), chunk(1000), now, 5),
            [ReportReply::Ack { id: 5, next: 2000 }]
        );
        assert!(hub.take_jobs().is_empty());
        let last = ReportRequest::Chunk {
            id: 5,
            offset: 2000,
            data: vec![1; 500],
        };
        assert!(hub.handle(member(2), last, now, 5).is_empty());
        let mut jobs = hub.take_jobs();
        assert_eq!(jobs.len(), 1);
        let outcome = jobs.remove(0).run(&hub.store());
        assert_eq!(outcome.replies, [ReportReply::Stored { id: 5 }]);
        hub.finished(outcome, now);
        // A late repeat of the upload is answered without storing again.
        assert_eq!(
            hub.handle(
                member(2),
                ReportRequest::Begin(header(5, ReportKind::Crash, 10, 2490)),
                now,
                5
            ),
            [ReportReply::Stored { id: 5 }]
        );
        assert!(hub.take_jobs().is_empty());
        let _ = fs::remove_dir_all(&hub.store.config.dir);
    }

    #[test]
    fn oversized_and_rate_exceeding_uploads_are_refused() {
        let mut hub = ReportHub::new(ReportConfig::new(temp("hub-limits")));
        let now = Instant::now();
        let too_big = ReportHeader {
            dump_len: u32::try_from(overlan_proto::report::MAX_DUMP_LEN).unwrap_or(0),
            summary_len: u32::try_from(overlan_proto::report::MAX_SUMMARY_LEN).unwrap_or(0) + 1,
            ..header(1, ReportKind::Crash, 1, 0)
        };
        assert_eq!(
            hub.handle(member(2), ReportRequest::Begin(too_big), now, 5),
            [ReportReply::Rejected {
                id: 1,
                reason: ReportReject::Invalid
            }]
        );
        // Chunks beyond the announced size are refused.
        hub.handle(
            member(2),
            ReportRequest::Begin(header(2, ReportKind::Crash, 10, 0)),
            now,
            5,
        );
        assert_eq!(
            hub.handle(
                member(2),
                ReportRequest::Chunk {
                    id: 2,
                    offset: 0,
                    data: vec![0; 11]
                },
                now,
                5
            ),
            [ReportReply::Rejected {
                id: 2,
                reason: ReportReject::Invalid
            }]
        );
        // Six uploads in a burst, then the member must wait.
        let mut limited = 0;
        for id in 10..20 {
            let replies = upload(&mut hub, member(3), id, 100, now);
            hub.take_jobs();
            limited += replies
                .iter()
                .filter(|r| {
                    matches!(
                        r,
                        ReportReply::Rejected {
                            reason: ReportReject::RateLimited,
                            ..
                        }
                    )
                })
                .count();
        }
        assert_eq!(limited, 4);
        // Another member is not held back, and time refills the bucket.
        assert_eq!(
            upload(&mut hub, member(4), 30, 100, now),
            [ReportReply::Ack { id: 30, next: 0 }]
        );
        let later = now + Duration::from_secs(600);
        let replies = hub.handle(
            member(3),
            ReportRequest::Begin(header(40, ReportKind::Crash, 10, 0)),
            later,
            5,
        );
        assert_eq!(replies, [ReportReply::Ack { id: 40, next: 0 }]);
        let _ = fs::remove_dir_all(&hub.store.config.dir);
    }

    #[test]
    fn the_byte_budget_limits_big_reports() {
        let mut hub = ReportHub::new(ReportConfig::new(temp("hub-bytes")));
        let now = Instant::now();
        let big = |id| header(id, ReportKind::Crash, 100_000, 500_000);
        let mut answers = Vec::new();
        for id in 1..=5 {
            let replies = hub.handle(member(2), ReportRequest::Begin(big(id)), now, 5);
            answers.push(replies[0].clone());
            // Finish nothing: an unfinished upload is replaced after 30 s.
            hub.uploads.clear();
        }
        // 2 MiB of budget: three reports of 600 000 bytes, then refused.
        assert!(matches!(answers[2], ReportReply::Ack { .. }));
        assert!(matches!(
            answers[3],
            ReportReply::Rejected {
                reason: ReportReject::RateLimited,
                ..
            }
        ));
        let _ = fs::remove_dir_all(&hub.store.config.dir);
    }

    #[test]
    fn only_the_owner_lists_and_reads() {
        let mut hub = ReportHub::new(ReportConfig::new(temp("hub-owner")));
        let now = Instant::now();
        for request in [
            ReportRequest::List { skip: 0 },
            ReportRequest::Fetch {
                id: "1/20251218T101500Z_crash".into(),
                offset: 0,
                count: 1,
            },
        ] {
            assert_eq!(
                hub.handle(member(2), request.clone(), now, 5),
                [ReportReply::Denied]
            );
            assert!(hub.handle(owner(), request, now, 5).is_empty());
        }
        assert_eq!(hub.take_jobs().len(), 2, "only the owner's requests become jobs");
        let _ = fs::remove_dir_all(&hub.store.config.dir);
    }

    #[test]
    fn idle_uploads_are_forgotten_and_the_server_stays_bounded() {
        let mut hub = ReportHub::new(ReportConfig::new(temp("hub-idle")));
        let now = Instant::now();
        for node in 10..30 {
            hub.handle(
                member(node),
                ReportRequest::Begin(header(1, ReportKind::Crash, 10, 0)),
                now,
                5,
            );
        }
        assert_eq!(hub.uploads.len(), MAX_ACTIVE);
        hub.tick(now + UPLOAD_IDLE + Duration::from_secs(1));
        assert!(hub.uploads.is_empty());
        let _ = fs::remove_dir_all(&hub.store.config.dir);
    }
}
