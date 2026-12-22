//! Diagnostic reports in the service: sends the app's reports to the
//! network's server, and reads stored ones back for the owner.
//!
//! The service is the only program that talks to the server. The app (which
//! runs as the user and owns the queue of reports on the user's disk) hands a
//! report over IPC; nothing here reads a file chosen by an unprivileged
//! user. A report goes out only while no game is open, one at a time, and
//! the answer to the app comes when the server has stored it, so the app can
//! drop it from its queue.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

use overlan_core::report::{Download, DownloadEnd, Step, TooLarge, Upload, UploadEnd};
use overlan_diag::{Report, ServiceFacts, pack, scrub};
use overlan_ipc::{self as ipc, FailureCode, Response};
use overlan_proto::report::{MAX_REPORT_BYTES, ReportKind, ReportReject, ReportReply, ReportRequest};

use crate::convert::failure;
use crate::runtime::ClientId;

/// The longest a report may take to reach the server.
const UPLOAD_DEADLINE: Duration = Duration::from_secs(180);
/// The longest the owner waits for a stored report.
const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(60);
/// The longest the owner waits for a page of the list.
const LIST_DEADLINE: Duration = Duration::from_secs(10);
/// How often the service looks for a game that opened during an upload.
const GAME_CHECK: Duration = Duration::from_secs(2);
/// How much of the log a report carries.
const LOG_TAIL: u64 = 16 * 1024;
/// The largest document the owner is given (a report is only ever as big as
/// the app wrote it).
const MAX_DOCUMENT: usize = 160 * 1024;

/// What the runtime does for the reports.
#[derive(Debug, PartialEq)]
pub(crate) enum Out {
    /// Send a request to the server.
    Send(ReportRequest),
    /// Answer an IPC request.
    Respond {
        client: ClientId,
        request: u64,
        response: Response,
    },
}

#[derive(Debug)]
struct Sending {
    client: ClientId,
    request: u64,
    upload: Upload,
    deadline: Instant,
}

#[derive(Debug)]
struct Fetching {
    client: ClientId,
    request: u64,
    id: String,
    download: Download,
    deadline: Instant,
}

#[derive(Debug)]
struct Listing {
    client: ClientId,
    request: u64,
    deadline: Instant,
}

/// The reports' state.
#[derive(Debug)]
pub(crate) struct Reports {
    /// The server said it takes reports (on this connection).
    enabled: bool,
    upload: Option<Sending>,
    download: Option<Fetching>,
    list: Option<Listing>,
    next_game_check: Instant,
}

impl Reports {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            enabled: false,
            upload: None,
            download: None,
            list: None,
            next_game_check: now,
        }
    }

    /// The server takes reports.
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    /// An upload is under way.
    pub(crate) fn sending(&self) -> bool {
        self.upload.is_some()
    }

    /// Something is waiting for the server (the service ticks reports only
    /// then).
    pub(crate) fn busy(&self) -> bool {
        self.upload.is_some() || self.download.is_some() || self.list.is_some()
    }

    /// The server connection was lost: the next one says again whether it
    /// takes reports. An upload goes on after reconnecting (the server keeps
    /// what it got for a while).
    pub(crate) fn connection_lost(&mut self) {
        self.enabled = false;
    }

    /// The network was left: nothing that waits may reach the next one's
    /// server (a report carries the service's log).
    pub(crate) fn reset(&mut self) -> Vec<Out> {
        self.enabled = false;
        [
            self.upload.take().map(|s| (s.client, s.request)),
            self.download.take().map(|d| (d.client, d.request)),
            self.list.take().map(|l| (l.client, l.request)),
        ]
        .into_iter()
        .flatten()
        .map(|(client, request)| {
            respond(
                client,
                request,
                failure(FailureCode::Offline, "the network was left"),
            )
        })
        .collect()
    }

    /// Starts sending a report.
    pub(crate) fn submit(
        &mut self,
        client: ClientId,
        request: u64,
        header: (u64, ReportKind, String),
        (summary, dump): (&[u8], &[u8]),
        now: Instant,
    ) -> Vec<Out> {
        let (id, kind, game) = header;
        let upload = match Upload::new(id, kind, game, summary, dump, now) {
            Ok(upload) => upload,
            Err(too_large) => {
                let what = match too_large {
                    TooLarge::Summary => "the report is too large",
                    TooLarge::Dump => "the crash dump is too large",
                };
                return vec![respond(client, request, failure(FailureCode::InvalidInput, what))];
            }
        };
        self.upload = Some(Sending {
            client,
            request,
            upload,
            deadline: now + UPLOAD_DEADLINE,
        });
        self.poll(now, true)
    }

    /// Starts asking for a page of the list.
    pub(crate) fn list(&mut self, client: ClientId, request: u64, skip: u32, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        if let Some(previous) = self.list.replace(Listing {
            client,
            request,
            deadline: now + LIST_DEADLINE,
        }) {
            out.push(respond(
                previous.client,
                previous.request,
                failure(FailureCode::Busy, "another list was asked for"),
            ));
        }
        out.push(Out::Send(ReportRequest::List { skip }));
        out
    }

    /// Starts reading a stored report.
    pub(crate) fn get(&mut self, client: ClientId, request: u64, id: String, now: Instant) -> Vec<Out> {
        if overlan_proto::report::split_id(&id).is_none() {
            return vec![respond(
                client,
                request,
                failure(FailureCode::InvalidInput, "not a report id"),
            )];
        }
        if self.download.is_some() {
            return vec![respond(
                client,
                request,
                failure(FailureCode::Busy, "reading another report"),
            )];
        }
        self.download = Some(Fetching {
            client,
            request,
            id: id.clone(),
            download: Download::new(id, now),
            deadline: now + DOWNLOAD_DEADLINE,
        });
        self.poll(now, true)
    }

    /// What the server said.
    pub(crate) fn on_reply(&mut self, reply: ReportReply, now: Instant) -> Vec<Out> {
        match reply {
            ReportReply::Enabled { .. } => {
                self.enabled = true;
                Vec::new()
            }
            ReportReply::Listing { total, entries, .. } => {
                let Some(list) = self.list.take() else {
                    return Vec::new();
                };
                let entries = entries.into_iter().map(info).collect();
                vec![respond(
                    list.client,
                    list.request,
                    Response::Reports { total, entries },
                )]
            }
            ReportReply::Denied => {
                let mut out = Vec::new();
                for (client, request) in [
                    self.list.take().map(|l| (l.client, l.request)),
                    self.download.take().map(|d| (d.client, d.request)),
                ]
                .into_iter()
                .flatten()
                {
                    out.push(respond(
                        client,
                        request,
                        failure(FailureCode::Forbidden, "only the owner can read reports"),
                    ));
                }
                out
            }
            reply => self.transfer(&reply, now),
        }
    }

    /// An answer that belongs to the upload or the download.
    fn transfer(&mut self, reply: &ReportReply, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        if let Some(mut sending) = self.upload.take() {
            match sending.upload.on_reply(reply, now) {
                Step::Send(requests) => out.extend(requests.into_iter().map(Out::Send)),
                Step::Done(end) => {
                    out.push(respond(sending.client, sending.request, upload_response(end)));
                    return out;
                }
                Step::Wait => {}
            }
            self.upload = Some(sending);
        }
        if let Some(mut fetching) = self.download.take() {
            match fetching.download.on_reply(reply, now) {
                Step::Send(requests) => out.extend(requests.into_iter().map(Out::Send)),
                Step::Done(end) => {
                    out.push(respond(
                        fetching.client,
                        fetching.request,
                        download_response(&fetching.id, end),
                    ));
                    return out;
                }
                Step::Wait => {}
            }
            self.download = Some(fetching);
        }
        out
    }

    /// Housekeeping, about ten times a second: repeats what was lost, gives
    /// up on what takes too long, and stops sending when a game opens.
    pub(crate) fn tick(
        &mut self,
        now: Instant,
        connected: bool,
        game_open: impl FnOnce() -> bool,
    ) -> Vec<Out> {
        let mut out = Vec::new();
        if self.upload.is_some() && now >= self.next_game_check {
            self.next_game_check = now + GAME_CHECK;
            if game_open()
                && let Some(sending) = self.upload.take()
            {
                out.push(respond(
                    sending.client,
                    sending.request,
                    failure(FailureCode::Busy, "a game is open"),
                ));
            }
        }
        out.extend(self.expire(now));
        if connected {
            out.extend(self.poll(now, connected));
        }
        out
    }

    fn expire(&mut self, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        let timeout = || failure(FailureCode::Unreachable, "no answer from the server");
        if self.upload.as_ref().is_some_and(|s| now >= s.deadline)
            && let Some(s) = self.upload.take()
        {
            out.push(respond(s.client, s.request, timeout()));
        }
        if self.download.as_ref().is_some_and(|d| now >= d.deadline)
            && let Some(d) = self.download.take()
        {
            out.push(respond(d.client, d.request, timeout()));
        }
        if self.list.as_ref().is_some_and(|l| now >= l.deadline)
            && let Some(l) = self.list.take()
        {
            out.push(respond(l.client, l.request, timeout()));
        }
        out
    }

    /// Asks the transfers what to send now.
    fn poll(&mut self, now: Instant, connected: bool) -> Vec<Out> {
        let mut out = Vec::new();
        if !connected {
            return out;
        }
        if let Some(mut sending) = self.upload.take() {
            match sending.upload.poll(now) {
                Step::Send(requests) => out.extend(requests.into_iter().map(Out::Send)),
                Step::Done(end) => {
                    out.push(respond(sending.client, sending.request, upload_response(end)));
                    return out;
                }
                Step::Wait => {}
            }
            self.upload = Some(sending);
        }
        if let Some(mut fetching) = self.download.take() {
            match fetching.download.poll(now) {
                Step::Send(requests) => out.extend(requests.into_iter().map(Out::Send)),
                Step::Done(end) => {
                    out.push(respond(
                        fetching.client,
                        fetching.request,
                        download_response(&fetching.id, end),
                    ));
                    return out;
                }
                Step::Wait => {}
            }
            self.download = Some(fetching);
        }
        out
    }
}

/// The end of the service's log: the last lines within `LOG_TAIL` bytes.
pub(crate) fn log_tail(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL))).ok()?;
    let mut bytes = Vec::new();
    file.take(LOG_TAIL).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    // The first line is probably cut.
    let text = if len > LOG_TAIL {
        text.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        &text
    };
    Some(text.to_owned())
}

fn respond(client: ClientId, request: u64, response: Response) -> Out {
    Out::Respond {
        client,
        request,
        response,
    }
}

fn upload_response(end: UploadEnd) -> Response {
    match end {
        UploadEnd::Stored => Response::Ok,
        UploadEnd::Rejected(ReportReject::Invalid) => {
            failure(FailureCode::InvalidInput, "the server refused the report")
        }
        UploadEnd::Rejected(ReportReject::RateLimited | ReportReject::Busy) => {
            failure(FailureCode::Busy, "the server is not taking reports right now")
        }
        UploadEnd::Rejected(ReportReject::Failed) => {
            failure(FailureCode::Internal, "the server could not store the report")
        }
        UploadEnd::TimedOut => failure(FailureCode::Unreachable, "no answer from the server"),
    }
}

fn download_response(id: &str, end: DownloadEnd) -> Response {
    match end {
        DownloadEnd::Report { summary, dump } => match pack::gunzip(&summary, MAX_DOCUMENT) {
            Ok(json) => Response::Report {
                id: id.to_owned(),
                json: String::from_utf8_lossy(&json).into_owned(),
                dump,
            },
            Err(_) => failure(FailureCode::Internal, "the stored report cannot be read"),
        },
        DownloadEnd::NotFound => failure(FailureCode::NotFound, "no such report"),
        DownloadEnd::Failed => failure(FailureCode::Unreachable, "no answer from the server"),
    }
}

fn info(entry: overlan_proto::report::ReportEntry) -> ipc::ReportInfo {
    ipc::ReportInfo {
        id: entry.id,
        node_id: entry.node.0,
        member: entry.member,
        at: entry.at,
        kind: kind_to_ipc(entry.kind),
        game: entry.game,
        dump_bytes: entry.dump_len,
    }
}

/// The wire's kind for the app's.
pub(crate) fn kind_from_ipc(kind: ipc::ReportKind) -> ReportKind {
    match kind {
        ipc::ReportKind::Session => ReportKind::Session,
        ipc::ReportKind::Crash => ReportKind::Crash,
        ipc::ReportKind::Problem => ReportKind::Problem,
    }
}

fn kind_to_ipc(kind: ReportKind) -> ipc::ReportKind {
    match kind {
        ReportKind::Session => ipc::ReportKind::Session,
        ReportKind::Crash => ipc::ReportKind::Crash,
        ReportKind::Problem => ipc::ReportKind::Problem,
    }
}

/// The compressed document and the dump, ready to send: the app's document
/// with what the service knows added, and the service's log scrubbed. A
/// document the service cannot read (a newer app's) goes out as it is.
pub(crate) fn package(
    upload: &ipc::ReportUpload,
    facts: ServiceFacts,
) -> Result<(Vec<u8>, Vec<u8>), Response> {
    let json = match serde_json::from_str::<Report>(&upload.json) {
        Ok(mut report) => {
            let mut facts = facts;
            facts.log_tail = facts.log_tail.map(|tail| scrub::text(&tail));
            report.service = Some(facts);
            serde_json::to_vec(&report).unwrap_or_default()
        }
        Err(_) => upload.json.clone().into_bytes(),
    };
    let summary = pack::gzip(&json);
    if summary.is_empty() || summary.len() + upload.dump.len() > MAX_REPORT_BYTES {
        return Err(failure(FailureCode::InvalidInput, "the report is too large"));
    }
    Ok((summary, upload.dump.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use overlan_proto::NodeId;
    use overlan_proto::report::ReportEntry;

    fn upload(kind: ipc::ReportKind) -> ipc::ReportUpload {
        let mut report = Report::new(ReportKind::Problem);
        report.game = "Zelda".into();
        report.problem = Some("it froze".into());
        ipc::ReportUpload {
            id: report.id,
            kind,
            game: report.game.clone(),
            json: serde_json::to_string(&report).unwrap_or_default(),
            dump: vec![7; 3000],
        }
    }

    #[test]
    fn the_service_adds_its_facts_and_scrubs_its_log() {
        let facts = ServiceFacts {
            version: "0.17.0".into(),
            nat_strict: Some(true),
            transport: Some("udp".into()),
            log_tail: Some(r"opened C:\Users\Ana\x.nds ok".into()),
        };
        let (summary, dump) =
            package(&upload(ipc::ReportKind::Problem), facts).unwrap_or_else(|_| panic!("packaged"));
        assert_eq!(dump.len(), 3000);
        let json = pack::gunzip(&summary, 100_000).unwrap_or_default();
        let report: Report = serde_json::from_slice(&json).unwrap_or_default();
        assert_eq!(report.problem.as_deref(), Some("it froze"));
        let service = report.service.unwrap_or_default();
        assert_eq!(
            (service.version.as_str(), service.nat_strict),
            ("0.17.0", Some(true))
        );
        assert_eq!(service.log_tail.as_deref(), Some("opened <game file> ok"));
    }

    #[test]
    fn the_log_tail_is_the_end_of_the_file_from_a_whole_line() {
        let path = std::env::temp_dir().join(format!("overlan-logtail-{}.log", std::process::id()));
        let lines = (0..2000).fold(String::new(), |text, n| text + &format!("line {n:04}\n"));
        std::fs::write(&path, &lines).unwrap_or_else(|e| panic!("{e}"));
        let tail = log_tail(&path).unwrap_or_default();
        assert!(tail.len() as u64 <= LOG_TAIL);
        assert!(tail.starts_with("line ") && tail.ends_with("line 1999\n"));
        std::fs::write(&path, "short\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(log_tail(&path).as_deref(), Some("short\n"));
        let _ = std::fs::remove_file(&path);
        assert_eq!(log_tail(&path), None);
    }

    #[test]
    fn a_report_over_the_limit_is_not_sent() {
        let mut big = upload(ipc::ReportKind::Crash);
        big.dump = vec![1; MAX_REPORT_BYTES];
        assert!(package(&big, ServiceFacts::default()).is_err());
    }

    #[test]
    fn an_upload_ends_with_the_servers_answer() {
        let now = Instant::now();
        let mut reports = Reports::new(now);
        let out = reports.submit(1, 10, (9, ReportKind::Crash, "G".into()), (b"abc", &[]), now);
        assert!(matches!(out.as_slice(), [Out::Send(ReportRequest::Begin(_))]));
        assert!(reports.sending());
        let out = reports.on_reply(ReportReply::Ack { id: 9, next: 0 }, now);
        assert!(matches!(out.as_slice(), [Out::Send(ReportRequest::Chunk { .. })]));
        let out = reports.on_reply(ReportReply::Stored { id: 9 }, now);
        assert_eq!(out, [respond(1, 10, Response::Ok)]);
        assert!(!reports.sending());
    }

    #[test]
    fn an_upload_gives_way_to_a_game_and_to_time() {
        let now = Instant::now();
        let mut reports = Reports::new(now);
        reports.submit(1, 10, (9, ReportKind::Session, String::new()), (b"abc", &[]), now);
        let out = reports.tick(now, true, || true);
        assert!(matches!(
            out.as_slice(),
            [Out::Respond { response: Response::Error(f), .. }] if f.code == FailureCode::Busy
        ));
        reports.submit(
            1,
            11,
            (10, ReportKind::Session, String::new()),
            (b"abc", &[]),
            now,
        );
        let out = reports.tick(now + UPLOAD_DEADLINE + Duration::from_secs(1), true, || false);
        assert!(matches!(
            out.as_slice(),
            [Out::Respond { response: Response::Error(f), .. }] if f.code == FailureCode::Unreachable
        ));
    }

    #[test]
    fn nothing_is_sent_while_disconnected() {
        let now = Instant::now();
        let mut reports = Reports::new(now);
        reports.submit(1, 10, (9, ReportKind::Session, String::new()), (b"abc", &[]), now);
        let out = reports.tick(now + Duration::from_secs(5), false, || false);
        assert_eq!(out.len(), 0);
        assert!(reports.sending());
    }

    #[test]
    fn nothing_waiting_survives_leaving_the_network() {
        let now = Instant::now();
        let mut reports = Reports::new(now);
        reports.on_reply(ReportReply::Enabled { max_bytes: 1 << 20 }, now);
        reports.submit(1, 10, (9, ReportKind::Crash, "G".into()), (b"abc", &[]), now);
        reports.get(2, 11, "3/20261218T101500Z_crash".into(), now);
        reports.list(2, 12, 0, now);
        let answered: Vec<_> = reports
            .reset()
            .into_iter()
            .map(|out| match out {
                Out::Respond {
                    request,
                    response: Response::Error(f),
                    ..
                } => (request, f.code),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            answered,
            [10, 11, 12].map(|request| (request, FailureCode::Offline))
        );
        assert!(!reports.enabled() && !reports.busy());
        // The next network's server gets nothing of it.
        assert_eq!(reports.tick(now + Duration::from_secs(5), true, || false), []);
    }

    #[test]
    fn the_owner_lists_and_a_member_is_denied() {
        let now = Instant::now();
        let mut reports = Reports::new(now);
        let out = reports.list(2, 5, 0, now);
        assert_eq!(out, [Out::Send(ReportRequest::List { skip: 0 })]);
        let entry = ReportEntry {
            id: "3/20261218T101500Z_crash".into(),
            node: NodeId(3),
            member: "Ana".into(),
            at: 5,
            kind: ReportKind::Crash,
            game: "G".into(),
            summary_len: 10,
            dump_len: 20,
        };
        let out = reports.on_reply(
            ReportReply::Listing {
                skip: 0,
                total: 1,
                entries: vec![entry],
            },
            now,
        );
        assert!(matches!(
            out.as_slice(),
            [Out::Respond { response: Response::Reports { total: 1, entries }, .. }] if entries[0].dump_bytes == 20
        ));
        reports.list(2, 6, 0, now);
        let out = reports.on_reply(ReportReply::Denied, now);
        assert!(matches!(
            out.as_slice(),
            [Out::Respond { response: Response::Error(f), .. }] if f.code == FailureCode::Forbidden
        ));
        // Ids that are not report ids never reach the server.
        let out = reports.get(2, 7, "../../etc/passwd".into(), now);
        assert!(matches!(
            out.as_slice(),
            [Out::Respond {
                response: Response::Error(_),
                ..
            }]
        ));
    }
}
