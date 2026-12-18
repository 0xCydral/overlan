//! Diagnostic reports (see `docs/PROTOCOL.md`) added control messages. A
//! release from before them must ignore them, never misread them as
//! something else, and the current build must still read what that release
//! sends. Both old programs decode control messages with `if let Ok(..)`, so
//! a message they cannot decode is dropped and the session goes on.

use overlan_proto::control::{ClientMessage, ServerMessage};
use overlan_proto::report::{ReportHeader, ReportKind, ReportReply, ReportRequest};
use overlan_proto_v013::control as old;

fn reports_to_the_server() -> Vec<ClientMessage> {
    vec![
        ClientMessage::Report(ReportRequest::Begin(ReportHeader {
            id: 7,
            kind: ReportKind::Crash,
            game: "Contra".into(),
            summary_len: 400,
            dump_len: 1000,
        })),
        ClientMessage::Report(ReportRequest::Chunk {
            id: 7,
            offset: 0,
            data: vec![1, 2, 3],
        }),
        ClientMessage::Report(ReportRequest::List { skip: 0 }),
        ClientMessage::Report(ReportRequest::Fetch {
            id: "3-ana/x_crash".into(),
            offset: 0,
            count: 4,
        }),
    ]
}

#[test]
fn a_release_without_reports_does_not_understand_report_requests() {
    for message in reports_to_the_server() {
        assert!(
            old::ClientMessage::decode(&message.encode()).is_err(),
            "{message:?} must not be read as something else"
        );
    }
}

#[test]
fn a_release_without_reports_does_not_understand_report_replies() {
    for reply in [
        ReportReply::Enabled {
            max_bytes: 640 * 1024,
        },
        ReportReply::Stored { id: 7 },
        ReportReply::Denied,
    ] {
        let message = ServerMessage::Report(reply);
        assert!(
            old::ServerMessage::decode(&message.encode()).is_err(),
            "{message:?}"
        );
    }
}

#[test]
fn what_a_release_without_reports_sends_is_still_read() {
    let sent = [
        old::ClientMessage::Chat("hello".into()),
        old::ClientMessage::Stats {
            server_rtt_ms: 40,
            loss_pct: 1,
        },
        old::ClientMessage::Presence(None),
    ];
    for message in sent {
        let read = ClientMessage::decode(&message.encode());
        assert!(read.is_ok(), "{message:?}: {read:?}");
    }
    let pong = old::ServerMessage::Pong(5);
    assert_eq!(ServerMessage::decode(&pong.encode()), Ok(ServerMessage::Pong(5)));
}
