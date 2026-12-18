//! The two ends of a diagnostic report transfer, as small state machines the
//! host drives: [`Upload`] sends a member's report to the server and
//! [`Download`] reads a stored one for the owner.
//!
//! Both only decide which [`ReportRequest`]s to send next. The host sends them
//! with [`crate::Command::Report`], passes the answers
//! ([`crate::Event::Report`]) to `on_reply` and calls `poll` now and then so a
//! lost datagram is noticed. Nothing here sleeps or sends by itself, and a
//! transfer can be dropped and started again at any time: the server keeps
//! what it got for a while, so an upload goes on where it stopped.

use std::time::{Duration, Instant};

use overlan_proto::report::{
    MAX_DUMP_LEN, MAX_FETCH_CHUNKS, MAX_REPORT_BYTES, MAX_SUMMARY_LEN, REPORT_CHUNK, ReportHeader,
    ReportKind, ReportReject, ReportReply, ReportRequest,
};

/// Chunks sent before the server's answer: enough to fill a path, few enough
/// not to disturb a game that starts meanwhile.
const WINDOW: usize = 8;
/// Silence after which a transfer sends its last step again.
const STALL: Duration = Duration::from_millis(1500);
/// Stalls in a row after which a transfer gives up.
const MAX_STALLS: u8 = 8;

/// What the host does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step<T> {
    /// Nothing yet.
    Wait,
    /// Send these requests.
    Send(Vec<ReportRequest>),
    /// The transfer is over.
    Done(T),
}

/// How an upload ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadEnd {
    /// The server stored the report.
    Stored,
    /// The server refused it.
    Rejected(ReportReject),
    /// The server stopped answering.
    TimedOut,
}

/// Why a report cannot be sent at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TooLarge {
    /// The compressed summary is over its limit.
    Summary,
    /// The dump is over its limit.
    Dump,
}

/// A report on its way to the server.
#[derive(Debug)]
pub struct Upload {
    header: ReportHeader,
    blob: Vec<u8>,
    /// Bytes the server holds, as far as we know.
    acked: usize,
    /// Bytes sent (at least `acked`).
    sent: usize,
    begun: bool,
    last: Instant,
    stalls: u8,
}

impl Upload {
    /// Prepares an upload. `id` stays the same for every attempt at the same
    /// report; `summary` is the compressed summary and `dump` the crash dump
    /// (empty for none).
    ///
    /// # Errors
    ///
    /// [`TooLarge`] when a part is over its limit.
    pub fn new(
        id: u64,
        kind: ReportKind,
        game: String,
        summary: &[u8],
        dump: &[u8],
        now: Instant,
    ) -> Result<Self, TooLarge> {
        if summary.is_empty() || summary.len() > MAX_SUMMARY_LEN {
            return Err(TooLarge::Summary);
        }
        if dump.len() > MAX_DUMP_LEN {
            return Err(TooLarge::Dump);
        }
        Ok(Self {
            header: ReportHeader {
                id,
                kind,
                game,
                summary_len: u32::try_from(summary.len()).unwrap_or(u32::MAX),
                dump_len: u32::try_from(dump.len()).unwrap_or(u32::MAX),
            },
            blob: [summary, dump].concat(),
            acked: 0,
            sent: 0,
            begun: false,
            last: now,
            stalls: 0,
        })
    }

    /// The report's id.
    pub fn id(&self) -> u64 {
        self.header.id
    }

    /// What to send now: the start, or after a silence the last step again.
    pub fn poll(&mut self, now: Instant) -> Step<UploadEnd> {
        if !self.begun {
            self.begun = true;
            self.last = now;
            return Step::Send(vec![ReportRequest::Begin(self.header.clone())]);
        }
        if now.saturating_duration_since(self.last) < STALL {
            return Step::Wait;
        }
        self.stalls += 1;
        if self.stalls >= MAX_STALLS {
            return Step::Done(UploadEnd::TimedOut);
        }
        // Start again from what the server confirmed: the start repeated
        // (the server says where it is) brings the chunks after it.
        self.last = now;
        self.sent = self.acked;
        Step::Send(vec![ReportRequest::Begin(self.header.clone())])
    }

    /// Takes the server's answer.
    pub fn on_reply(&mut self, reply: &ReportReply, now: Instant) -> Step<UploadEnd> {
        match reply {
            ReportReply::Ack { id, next } if *id == self.header.id => {
                self.last = now;
                self.stalls = 0;
                self.acked = (*next as usize).min(self.blob.len());
                // The server holds less than was sent (a chunk was lost): go
                // on from what it holds.
                self.sent = self.sent.max(self.acked);
                let chunks = self.chunks();
                if chunks.is_empty() {
                    Step::Wait
                } else {
                    Step::Send(chunks)
                }
            }
            ReportReply::Stored { id } if *id == self.header.id => Step::Done(UploadEnd::Stored),
            ReportReply::Rejected { id, reason } if *id == self.header.id => {
                Step::Done(UploadEnd::Rejected(*reason))
            }
            _ => Step::Wait,
        }
    }

    /// The chunks that fill the window after what the server confirmed.
    fn chunks(&mut self) -> Vec<ReportRequest> {
        let end = (self.acked + WINDOW * REPORT_CHUNK).min(self.blob.len());
        let mut chunks = Vec::new();
        while self.sent < end {
            let next = (self.sent + REPORT_CHUNK).min(end);
            chunks.push(ReportRequest::Chunk {
                id: self.header.id,
                offset: u32::try_from(self.sent).unwrap_or(u32::MAX),
                data: self.blob[self.sent..next].to_vec(),
            });
            self.sent = next;
        }
        chunks
    }
}

/// A stored report read by the owner.
#[derive(Debug)]
pub struct Download {
    id: String,
    data: Vec<u8>,
    /// Where the burst asked for ends.
    asked_to: usize,
    summary_len: usize,
    started: bool,
    last: Instant,
    stalls: u8,
}

/// How a download ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadEnd {
    /// The report: the compressed summary and the dump (empty for none).
    Report {
        /// The compressed summary.
        summary: Vec<u8>,
        /// The crash dump.
        dump: Vec<u8>,
    },
    /// The server has no such report (or the sender may not read it).
    NotFound,
    /// The server stopped answering, or sent something that does not fit.
    Failed,
}

impl Download {
    /// Starts reading the report `id` (a `ReportEntry::id`).
    pub fn new(id: String, now: Instant) -> Self {
        Self {
            id,
            data: Vec::new(),
            asked_to: 0,
            summary_len: 0,
            started: false,
            last: now,
            stalls: 0,
        }
    }

    fn request(&mut self) -> Step<DownloadEnd> {
        let offset = self.data.len();
        self.asked_to = offset + usize::from(MAX_FETCH_CHUNKS) * REPORT_CHUNK;
        Step::Send(vec![ReportRequest::Fetch {
            id: self.id.clone(),
            offset: u32::try_from(offset).unwrap_or(u32::MAX),
            count: MAX_FETCH_CHUNKS,
        }])
    }

    /// What to send now: the first request, or after a silence the last one
    /// again.
    pub fn poll(&mut self, now: Instant) -> Step<DownloadEnd> {
        if !self.started {
            self.started = true;
            self.last = now;
            return self.request();
        }
        if now.saturating_duration_since(self.last) < STALL {
            return Step::Wait;
        }
        self.stalls += 1;
        if self.stalls >= MAX_STALLS {
            return Step::Done(DownloadEnd::Failed);
        }
        self.last = now;
        self.request()
    }

    /// Takes the server's answer.
    pub fn on_reply(&mut self, reply: &ReportReply, now: Instant) -> Step<DownloadEnd> {
        match reply {
            ReportReply::Data {
                id,
                offset,
                total,
                summary_len,
                data,
            } if *id == self.id => {
                let total = *total as usize;
                if total > MAX_REPORT_BYTES || *summary_len as usize > total {
                    return Step::Done(DownloadEnd::Failed);
                }
                self.summary_len = *summary_len as usize;
                // Chunks that arrive out of order are dropped: the next
                // request starts from what is held.
                if *offset as usize != self.data.len() || self.data.len() + data.len() > total {
                    return Step::Wait;
                }
                self.last = now;
                self.stalls = 0;
                self.data.extend_from_slice(data);
                if self.data.len() == total {
                    let dump = self.data.split_off(self.summary_len);
                    return Step::Done(DownloadEnd::Report {
                        summary: std::mem::take(&mut self.data),
                        dump,
                    });
                }
                if self.data.len() >= self.asked_to {
                    return self.request();
                }
                Step::Wait
            }
            ReportReply::NotFound { id } if *id == self.id => Step::Done(DownloadEnd::NotFound),
            ReportReply::Denied => Step::Done(DownloadEnd::NotFound),
            _ => Step::Wait,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upload(size: usize) -> (Upload, Instant) {
        let now = Instant::now();
        let summary = vec![1; 100];
        let dump = vec![2; size - 100];
        let up = Upload::new(9, ReportKind::Crash, "Game".into(), &summary, &dump, now)
            .unwrap_or_else(|e| panic!("{e:?}"));
        (up, now)
    }

    /// A server that holds what arrives in order and answers like the real
    /// one.
    #[derive(Default)]
    struct Server {
        held: usize,
        total: usize,
    }

    impl Server {
        fn handle(&mut self, request: &ReportRequest) -> Option<ReportReply> {
            match request {
                ReportRequest::Begin(h) => {
                    self.total = h.total() as usize;
                    Some(ReportReply::Ack {
                        id: h.id,
                        next: u32::try_from(self.held).unwrap_or(0),
                    })
                }
                ReportRequest::Chunk { id, offset, data } => {
                    if *offset as usize == self.held {
                        self.held += data.len();
                    }
                    if self.held == self.total {
                        Some(ReportReply::Stored { id: *id })
                    } else {
                        Some(ReportReply::Ack {
                            id: *id,
                            next: u32::try_from(self.held).unwrap_or(0),
                        })
                    }
                }
                _ => None,
            }
        }
    }

    /// Runs an upload against a server that loses the datagrams `lose`
    /// selects (by sequence number).
    fn run(size: usize, lose: impl Fn(usize) -> bool) -> (UploadEnd, usize) {
        let (mut up, mut now) = upload(size);
        let mut server = Server::default();
        let mut seq = 0;
        let mut rounds = 0;
        let mut pending = match up.poll(now) {
            Step::Send(r) => r,
            other => panic!("{other:?}"),
        };
        loop {
            rounds += 1;
            assert!(rounds < 10_000);
            let mut replies = Vec::new();
            for request in pending.drain(..) {
                seq += 1;
                if lose(seq) {
                    continue;
                }
                replies.extend(server.handle(&request));
            }
            for reply in replies {
                match up.on_reply(&reply, now) {
                    Step::Send(more) => pending.extend(more),
                    Step::Done(end) => return (end, server.held),
                    Step::Wait => {}
                }
            }
            if pending.is_empty() {
                now += STALL;
                match up.poll(now) {
                    Step::Send(more) => pending.extend(more),
                    Step::Done(end) => return (end, server.held),
                    Step::Wait => {}
                }
            }
        }
    }

    #[test]
    fn an_upload_fills_the_window_and_ends_stored() {
        let (mut up, now) = upload(20_000);
        let Step::Send(first) = up.poll(now) else {
            panic!("the start");
        };
        assert!(matches!(first.as_slice(), [ReportRequest::Begin(_)]));
        let Step::Send(chunks) = up.on_reply(&ReportReply::Ack { id: 9, next: 0 }, now) else {
            panic!("chunks");
        };
        assert_eq!(chunks.len(), WINDOW);
        // Each answer slides the window by what it confirmed.
        let Step::Send(more) = up.on_reply(&ReportReply::Ack { id: 9, next: 2000 }, now) else {
            panic!("more");
        };
        assert_eq!(more.len(), 2);
        assert_eq!(run(20_000, |_| false), (UploadEnd::Stored, 20_000));
    }

    #[test]
    fn lost_datagrams_are_sent_again() {
        for lost in [
            vec![2],
            vec![3, 4, 5],
            vec![1],
            (1..40).filter(|n| n % 3 == 0).collect::<Vec<_>>(),
        ] {
            let (end, held) = run(30_000, |n| lost.contains(&n));
            assert_eq!((end, held), (UploadEnd::Stored, 30_000), "{lost:?}");
        }
    }

    #[test]
    fn a_silent_server_ends_the_upload() {
        let (end, held) = run(5000, |_| true);
        assert_eq!((end, held), (UploadEnd::TimedOut, 0));
    }

    #[test]
    fn a_refusal_ends_it_and_other_reports_are_ignored() {
        let (mut up, now) = upload(500);
        up.poll(now);
        assert_eq!(up.on_reply(&ReportReply::Stored { id: 1 }, now), Step::Wait);
        assert_eq!(
            up.on_reply(
                &ReportReply::Rejected {
                    id: 9,
                    reason: ReportReject::RateLimited
                },
                now
            ),
            Step::Done(UploadEnd::Rejected(ReportReject::RateLimited))
        );
    }

    #[test]
    fn a_resumed_upload_goes_on_where_the_server_is() {
        let (mut up, now) = upload(10_000);
        up.poll(now);
        let Step::Send(chunks) = up.on_reply(&ReportReply::Ack { id: 9, next: 6000 }, now) else {
            panic!("chunks");
        };
        assert!(matches!(
            chunks.first(),
            Some(ReportRequest::Chunk { offset: 6000, .. })
        ));
    }

    #[test]
    fn sizes_are_limited() {
        let now = Instant::now();
        let summary = vec![0; MAX_SUMMARY_LEN + 1];
        assert_eq!(
            Upload::new(1, ReportKind::Session, String::new(), &summary, &[], now).err(),
            Some(TooLarge::Summary)
        );
        let dump = vec![0; MAX_DUMP_LEN + 1];
        assert_eq!(
            Upload::new(1, ReportKind::Session, String::new(), b"x", &dump, now).err(),
            Some(TooLarge::Dump)
        );
        assert_eq!(
            Upload::new(1, ReportKind::Session, String::new(), &[], &[], now).err(),
            Some(TooLarge::Summary)
        );
    }

    fn serve(blob: &[u8], summary_len: usize, id: &str, request: &ReportRequest) -> Vec<ReportReply> {
        let ReportRequest::Fetch { offset, count, .. } = request else {
            return Vec::new();
        };
        blob.chunks(REPORT_CHUNK)
            .enumerate()
            .skip(*offset as usize / REPORT_CHUNK)
            .take(usize::from(*count))
            .map(|(n, data)| ReportReply::Data {
                id: id.to_owned(),
                offset: u32::try_from(n * REPORT_CHUNK).unwrap_or(0),
                total: u32::try_from(blob.len()).unwrap_or(0),
                summary_len: u32::try_from(summary_len).unwrap_or(0),
                data: data.to_vec(),
            })
            .collect()
    }

    #[test]
    fn a_download_reads_every_burst_and_splits_the_report() {
        let id = "3/20261218T101500Z_crash";
        let blob: Vec<u8> = (0..40_000u32).map(|n| (n % 251) as u8).collect();
        let mut down = Download::new(id.into(), Instant::now());
        let now = Instant::now();
        let mut requests = match down.poll(now) {
            Step::Send(r) => r,
            other => panic!("{other:?}"),
        };
        let mut lost_once = false;
        let end = loop {
            let request = requests.pop().unwrap_or_else(|| panic!("a request"));
            let mut replies = serve(&blob, 1234, id, &request);
            // The third chunk of the second burst is lost once.
            if !lost_once && matches!(request, ReportRequest::Fetch { offset, .. } if offset > 0) {
                lost_once = true;
                replies.remove(2);
            }
            let mut done = None;
            for reply in &replies {
                match down.on_reply(reply, now) {
                    Step::Send(r) => requests.extend(r),
                    Step::Done(end) => done = Some(end),
                    Step::Wait => {}
                }
            }
            if let Some(end) = done {
                break end;
            }
            if requests.is_empty() {
                match down.poll(now + STALL) {
                    Step::Send(r) => requests.extend(r),
                    other => panic!("{other:?}"),
                }
            }
        };
        assert_eq!(
            end,
            DownloadEnd::Report {
                summary: blob[..1234].to_vec(),
                dump: blob[1234..].to_vec()
            }
        );
    }

    #[test]
    fn a_download_of_nothing_ends() {
        let id = "3/20261218T101500Z_crash";
        let mut down = Download::new(id.into(), Instant::now());
        let now = Instant::now();
        down.poll(now);
        assert_eq!(
            down.on_reply(&ReportReply::NotFound { id: id.into() }, now),
            Step::Done(DownloadEnd::NotFound)
        );
        assert_eq!(
            down.on_reply(&ReportReply::Denied, now),
            Step::Done(DownloadEnd::NotFound)
        );
        let mut lying = Download::new(id.into(), now);
        lying.poll(now);
        let huge = ReportReply::Data {
            id: id.into(),
            offset: 0,
            total: u32::MAX,
            summary_len: 0,
            data: vec![1],
        };
        assert_eq!(lying.on_reply(&huge, now), Step::Done(DownloadEnd::Failed));
    }
}
