//! The owner's view of the diagnostic reports their members sent (a view of
//! the owner tools, see [`super::admin`]): a list by member and date, and an
//! inspector that reads one report in plain words.
//!
//! The server keeps the reports; this screen asks for a page of the list
//! and for one report at a time.

use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length, Pixels};
use overlan_diag::{Kind, Report};
use overlan_ipc::{AdminCommand, ReportInfo, ReportKind, RequestKind, Snapshot};
use overlan_ui::icon::Icon;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::{Presence, avatar};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::cover::icon_tile;
use overlan_ui::widget::list::{list_row, rows};
use overlan_ui::widget::plane::{card, well};
use overlan_ui::widget::rich::rich_card;
use overlan_ui::widget::say;
use overlan_ui::widget::section::{divider, empty, heading, section};
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::tooltip::{Position, tip};
use overlan_ui::widget::truncate::truncate;

use super::admin::{inset, lead};
use super::shell::{Subject, inspector};
use super::{Ctx, network};
use crate::action::{Action, Purpose};
use crate::format;
use crate::i18n::{Key, Lang};

/// The newest lines of a log shown on the page (the saved file has all).
const LOG_LINES: usize = 30;

/// A report opened for reading.
#[derive(Debug, Clone, PartialEq)]
struct Open {
    id: String,
    member: String,
    at: u64,
    json: String,
    dump: Vec<u8>,
    /// The document, when this version of the app can read it.
    report: Option<Report>,
}

/// The reports on the server, as far as they were fetched.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct State {
    listing: Option<Listing>,
    open: Option<Open>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Listing {
    total: u32,
    entries: Vec<ReportInfo>,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Refresh,
    More,
    Open(String),
    Close,
    Save,
}

impl State {
    /// The command that fills the list.
    pub(crate) fn refresh() -> Action {
        fetch(0)
    }

    /// Whether the list was fetched already.
    pub(crate) fn loaded(&self) -> bool {
        self.listing.is_some()
    }

    /// A page of the list arrived (`skip` reports were skipped).
    pub(crate) fn set_listing(&mut self, skip: u32, total: u32, entries: Vec<ReportInfo>) {
        match (&mut self.listing, skip) {
            (Some(listing), skip) if skip > 0 => {
                listing.total = total;
                listing.entries.truncate(skip as usize);
                listing.entries.extend(entries);
            }
            _ => self.listing = Some(Listing { total, entries }),
        }
    }

    /// A report arrived to be read.
    pub(crate) fn opened(&mut self, id: String, json: String, dump: Vec<u8>) {
        let info = self
            .listing
            .as_ref()
            .and_then(|l| l.entries.iter().find(|e| e.id == id));
        self.open = Some(Open {
            member: info.map(|e| e.member.clone()).unwrap_or_default(),
            at: info.map_or(0, |e| e.at),
            report: serde_json::from_str(&json).ok(),
            id,
            json,
            dump,
        });
    }

    /// The report in the inspector.
    pub(crate) fn open_id(&self) -> Option<&str> {
        self.open.as_ref().map(|open| open.id.as_str())
    }

    /// Takes the report out of the inspector.
    pub(crate) fn close(&mut self) {
        self.open = None;
    }

    pub(crate) fn update(&mut self, msg: Msg) -> Option<Action> {
        match msg {
            Msg::Refresh => Some(fetch(0)),
            Msg::More => {
                let shown = u32::try_from(self.listing.as_ref()?.entries.len()).ok()?;
                Some(fetch(shown))
            }
            Msg::Open(id) => Some(Action::Send(
                RequestKind::Admin {
                    request: AdminCommand::GetReport { id: id.clone() },
                },
                Purpose::GetReport(id),
            )),
            Msg::Close => {
                self.close();
                None
            }
            Msg::Save => {
                let open = self.open.as_ref()?;
                Some(Action::SaveReport {
                    id: open.id.clone(),
                    json: open.json.clone(),
                    dump: open.dump.clone(),
                })
            }
        }
    }
}

fn fetch(skip: u32) -> Action {
    Action::Send(
        RequestKind::Admin {
            request: AdminCommand::ListReports { skip },
        },
        Purpose::ListReports(skip),
    )
}

fn kind_name(lang: Lang, kind: ReportKind) -> &'static str {
    lang.t(match kind {
        ReportKind::Session => Key::ReportKindSession,
        ReportKind::Crash => Key::ReportKindCrash,
        ReportKind::Problem => Key::ReportKindProblem,
    })
}

/// The reports, newest first.
pub(super) fn list<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let loading = ctx.loading(|p| matches!(p, Purpose::ListReports(_)));
    let refresh = button(lang.t(Key::Refresh))
        .metrics(m)
        .icon(Icon::Refresh)
        .loading_maybe(loading)
        .on_press_maybe(loading.is_none().then_some(Msg::Refresh));
    let body: Element<'a, Msg> = match &state.listing {
        None if loading.is_some() => {
            let texts = column![skeleton(160, 12, ctx.seconds), skeleton(100, 10, ctx.seconds)].spacing(7);
            inset(card(container(texts).padding(SPACE_LG).width(Length::Fill)))
        }
        None => {
            let text = say::strong(m, lang.t(Key::NoData));
            inset(card(container(text).padding(SPACE_LG).width(Length::Fill)))
        }
        Some(listing) if listing.entries.is_empty() => inset(card(empty(
            m,
            Icon::File,
            lang.t(Key::ReportsEmpty),
            lang.t(Key::ReportsEmptyText),
            None,
        ))),
        Some(listing) => {
            let list = listing
                .entries
                .iter()
                .map(|entry| entry_row(entry, state, ctx))
                .collect();
            let more = (listing.entries.len() < listing.total as usize).then(|| {
                let more = button(lang.t(Key::ReportsMore))
                    .metrics(m)
                    .loading_maybe(loading)
                    .on_press_maybe(loading.is_none().then_some(Msg::More));
                inset(more.view())
            });
            column![rows(list)].push(more).spacing(SPACE_MD).into()
        }
    };
    column![
        inset(lead(m, lang.t(Key::AdminReportsText))),
        column![
            inset(heading(m, lang.t(Key::AdminReports), None, Some(refresh.view()))),
            body,
        ]
        .spacing(SPACE_MD),
    ]
    .spacing(SPACE_LG)
    .into()
}

fn entry_row<'a>(
    entry: &'a ReportInfo,
    state: &State,
    ctx: &Ctx<'_>,
) -> overlan_ui::widget::list::Row<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let what = if entry.game.is_empty() {
        entry.member.clone()
    } else {
        format!("{} \u{b7} {}", entry.member, entry.game)
    };
    let when = format!(
        "{} \u{b7} {}",
        kind_name(lang, entry.kind),
        format::ago(lang, format::unix_now(), entry.at)
    );
    let fetching = ctx.loading(|p| matches!(p, Purpose::GetReport(id) if *id == entry.id));
    let open = Msg::Open(entry.id.clone());
    let cells = row![
        avatar(&entry.member, 32.0, Presence::Plain),
        column![
            truncate(what).size(m.body).font(font::SEMIBOLD),
            truncate(when).size(m.small).line(18.0).color(color::TEXT_2),
        ]
        .width(Length::Fill),
        button(lang.t(Key::ReportsOpen))
            .metrics(m)
            .loading_maybe(fetching)
            .on_press_maybe(fetching.is_none().then(|| open.clone())),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    list_row(cells)
        .height(m.row + 6.0)
        .selected(state.open_id() == Some(entry.id.as_str()))
        .on_press(open)
}

/// The inspector: the open report, or what the reports are.
pub(super) fn detail<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let about = section(
        m,
        lang.t(Key::DiagSection),
        rich_card(m, lang.t(Key::DiagToggleHelp)),
    );
    let Some(open) = &state.open else {
        let line = match &state.listing {
            Some(listing) if listing.entries.is_empty() => lang.t(Key::ReportsEmpty).to_owned(),
            Some(listing) => listing.total.to_string(),
            None if ctx.loading(|p| matches!(p, Purpose::ListReports(_))).is_some() => "\u{2026}".to_owned(),
            None => lang.t(Key::NoData).to_owned(),
        };
        let map = ctx
            .frame
            .large()
            .then(|| network::ways(ctx, snapshot, Key::InUseWithEach))
            .flatten();
        return inspector(
            &ctx.frame,
            Subject {
                mark: Some(icon_tile(Icon::File, 44.0)),
                title: lang.t(Key::AdminReports).to_owned(),
                line: vec![(line, color::TEXT_2)],
                actions: Vec::new(),
                back: None,
            },
            column![about].push(map).spacing(m.gap),
        );
    };
    let listed = state
        .listing
        .as_ref()
        .and_then(|listing| listing.entries.iter().find(|entry| entry.id == open.id));
    let mut line = Vec::new();
    if let Some(kind) = listed.map(|entry| entry.kind) {
        line.push((kind_name(lang, kind).to_owned(), color::TEXT_2));
    }
    if open.at > 0 {
        let when = format::ago(lang, format::unix_now(), open.at);
        line.push((when, color::TEXT_2));
    }
    let folded = ctx.frame.folds_inspector();
    let save = button(lang.t(Key::ReportsSave))
        .metrics(m)
        .variant(Variant::Primary)
        .icon(Icon::Download)
        .folded(folded)
        .on_press(Msg::Save);
    let save = if folded {
        tip(save, lang.t(Key::ReportsSave), Position::Bottom)
    } else {
        save.view()
    };
    let body = if let Some(report) = &open.report {
        let log = report.log_tail.as_deref().filter(|log| !log.is_empty());
        column![facts(ctx, sections(lang, open, report))]
            .push(log.map(|log| log_block(ctx, log)))
            .push(ctx.frame.large().then_some(about))
    } else {
        let kind = listed.map_or(ReportKind::Session, |entry| entry.kind);
        let unreadable = empty(
            m,
            Icon::Alert,
            kind_name(lang, kind),
            lang.t(Key::ReportUnreadable),
            None,
        );
        column![card(unreadable), about]
    };
    inspector(
        &ctx.frame,
        Subject {
            mark: Some(avatar(&open.member, 52.0, Presence::Plain)),
            title: open.member.clone(),
            line,
            actions: vec![save],
            back: ctx
                .frame
                .narrow
                .then(|| (lang.t(Key::ReportsBack).to_owned(), Msg::Close)),
        },
        body.spacing(m.gap),
    )
}

/// Label and value lines, in the order they are read.
type Lines = Vec<(String, String)>;

fn facts<'a>(ctx: &Ctx<'_>, lines: Lines) -> Element<'a, Msg> {
    let m = &ctx.frame.m;
    let label = if ctx.frame.folds_inspector() { 130.0 } else { 190.0 };
    let mut list = column![];
    for (index, (name, value)) in lines.into_iter().enumerate() {
        if index > 0 {
            list = list.push(divider());
        }
        let line = row![
            say::quiet(m, name).width(label),
            say::plain(m, value)
                .color(color::TEXT)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
        ]
        .spacing(SPACE_MD);
        list = list.push(container(line).padding([7.0, 0.0]));
    }
    card(container(list).padding([SPACE_SM, SPACE_LG]).width(Length::Fill)).into()
}

fn log_block<'a>(ctx: &Ctx<'_>, log: &str) -> Element<'a, Msg> {
    let m = &ctx.frame.m;
    let lines: Vec<&str> = log.lines().collect();
    let shown = lines[lines.len().saturating_sub(LOG_LINES)..].join("\n");
    let text = say::small(m, shown)
        .line_height(Pixels(20.0))
        .color(color::TEXT_SOFT)
        .wrapping(iced::widget::text::Wrapping::WordOrGlyph);
    section(
        m,
        ctx.lang.t(Key::RdLog),
        well(container(text).padding(SPACE_LG).width(Length::Fill)),
    )
}

/// The lines being gathered for a report's page: empty ones are left out.
struct Gather {
    lang: Lang,
    lines: Lines,
}

impl Gather {
    fn add(&mut self, key: Key, text: String) {
        if !text.is_empty() {
            self.lines.push((self.lang.t(key).to_owned(), text));
        }
    }
}

/// What a report says, in words.
fn sections(lang: Lang, open: &Open, report: &Report) -> Lines {
    let mut out = Gather {
        lang,
        lines: Vec::new(),
    };
    out.add(Key::RdMember, open.member.clone());
    if open.at > 0 {
        out.add(Key::RdWhen, format::ago(lang, format::unix_now(), open.at));
    }
    let kind = match report.kind {
        Kind::Session => ReportKind::Session,
        Kind::Crash => ReportKind::Crash,
        Kind::Problem => ReportKind::Problem,
    };
    out.add(Key::RdKind, kind_name(lang, kind).to_owned());
    out.add(Key::RdGame, report.game.clone());
    out.add(Key::RdConsole, report.console.clone().unwrap_or_default());
    if let Some(problem) = &report.problem {
        out.add(Key::RdProblem, problem.clone());
    }
    if let Some(crash) = &report.crash {
        crash_lines(&mut out, crash);
    }
    if let Some(session) = &report.session {
        session_lines(&mut out, session);
    }
    for desync in &report.desyncs {
        let (frame, sums) = (desync.frame.to_string(), desync.checksums.join(", "));
        out.add(
            Key::RdDesync,
            lang.tf(Key::RdDesyncValue, &[("frame", &frame), ("sums", &sums)]),
        );
    }
    machine_lines(&mut out, report);
    out.lines
}

fn crash_lines(out: &mut Gather, crash: &overlan_diag::Crash) {
    let lang = out.lang;
    let mut what = crash.cause.clone();
    if let Some(code) = &crash.code {
        what = format!("{what} ({code})");
    }
    if let Some(at) = &crash.at {
        what = lang.tf(Key::RdCrashAt, &[("what", &what), ("at", at)]);
    }
    out.add(Key::RdCrash, what);
    out.add(Key::RdMessage, crash.message.clone().unwrap_or_default());
    out.add(Key::RdRan, format::span(crash.uptime_secs));
    out.add(Key::RdInDriver, crash.in_driver.clone().unwrap_or_default());
    if let Some(fps) = crash.last_fps {
        out.add(Key::RdLastFps, format!("{fps:.0}"));
    }
    if let Some(backtrace) = &crash.backtrace {
        out.add(
            Key::RdBacktrace,
            backtrace.lines().take(12).collect::<Vec<_>>().join("\n"),
        );
    }
}

fn session_lines(out: &mut Gather, session: &overlan_diag::Session) {
    let lang = out.lang;
    out.add(Key::RdMode, session.mode.clone());
    out.add(Key::RdLength, format::span(u64::from(session.secs)));
    // A Switch game played on an older Ryubing has no figures.
    if session.fps_median > 0.0 {
        let (median, low, target) = (
            format!("{:.1}", session.fps_median),
            format!("{:.1}", session.fps_low1),
            format!("{:.1}", session.target_fps),
        );
        out.add(
            Key::RdFps,
            lang.tf(
                Key::RdFpsValue,
                &[("median", &median), ("low", &low), ("target", &target)],
            ),
        );
    }
    if session.stalls > 0 {
        out.add(Key::RdStalls, session.stalls.to_string());
    }
    for peer in &session.peers {
        out.add(Key::RdPlayer, format!("{}: {}", peer.name, peer_line(lang, peer)));
    }
    if let Some(rollback) = &session.rollback {
        let (rewinds, deepest) = (rollback.rewinds.to_string(), rollback.deepest.to_string());
        let (stalled, delay) = (rollback.stalled.to_string(), rollback.delay.to_string());
        out.add(
            Key::RdRollback,
            lang.tf(
                Key::RdRollbackValue,
                &[
                    ("rewinds", &rewinds),
                    ("deepest", &deepest),
                    ("stalled", &stalled),
                    ("delay", &delay),
                ],
            ),
        );
    }
    // Ryubing plays its own sound: the app has no figures for it.
    if session.mode != crate::play::switch::session::MODE {
        let (underruns, breaks) = (
            session.audio.underruns.to_string(),
            session.audio.breaks.to_string(),
        );
        out.add(
            Key::RdAudio,
            lang.tf(
                Key::RdAudioValue,
                &[("underruns", &underruns), ("breaks", &breaks)],
            ),
        );
    }
    out.add(Key::RdEncoder, session.encoder.clone().unwrap_or_default());
    out.add(Key::RdDecoder, session.decoder.clone().unwrap_or_default());
    out.add(Key::RdFallbacks, session.fallbacks.join("; "));
}

fn machine_lines(out: &mut Gather, report: &Report) {
    let lang = out.lang;
    out.add(Key::RdOs, report.machine.os.clone());
    let gpus: Vec<String> = report
        .machine
        .gpus
        .iter()
        .map(|g| match &g.driver {
            Some(driver) => format!("{} ({driver})", g.name),
            None => g.name.clone(),
        })
        .collect();
    out.add(Key::RdGpu, gpus.join("; "));
    out.add(
        Key::RdRenderer,
        report.machine.renderer.clone().unwrap_or_default(),
    );
    out.add(Key::RdPads, report.machine.pads.join("; "));
    out.add(Key::RdFailedEncoders, report.machine.failed_encoders.join("; "));
    let versions = &report.versions;
    out.add(
        Key::RdVersions,
        lang.tf(
            Key::RdVersionsValue,
            &[
                ("play", &versions.play),
                ("app", versions.app.as_deref().unwrap_or("-")),
                ("core", versions.core.as_deref().unwrap_or("-")),
            ],
        ),
    );
    if let Some(service) = &report.service {
        let mut what = service.version.clone();
        if let Some(transport) = &service.transport {
            what = format!("{what}, {transport}");
        }
        if let Some(strict) = service.nat_strict {
            what = format!(
                "{what}, {}",
                lang.t(if strict { Key::RdNatStrict } else { Key::RdNatOpen })
            );
        }
        out.add(Key::RdService, what);
    }
}

fn peer_line(lang: Lang, peer: &overlan_diag::PeerStats) -> String {
    let mut parts = Vec::new();
    if let Some((median, worst)) = peer.ping_ms {
        parts.push(lang.tf(
            Key::RdPing,
            &[("median", &median.to_string()), ("worst", &worst.to_string())],
        ));
    }
    if let Some(jitter) = peer.jitter_ms {
        parts.push(lang.tf(Key::RdJitter, &[("ms", &format!("{jitter:.1}"))]));
    }
    if let Some(loss) = peer.loss_permille {
        parts.push(lang.tf(Key::RdLoss, &[("permille", &loss.to_string())]));
    }
    if let Some(route) = &peer.route {
        parts.push(route.clone());
    }
    parts.join(" \u{b7} ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: &str) -> ReportInfo {
        ReportInfo {
            id: id.into(),
            node_id: 3,
            member: "Ana".into(),
            at: 100,
            kind: ReportKind::Crash,
            game: "Contra".into(),
            dump_bytes: 10,
        }
    }

    #[test]
    fn pages_of_the_list_add_up_and_a_refresh_starts_over() {
        let mut state = State::default();
        state.set_listing(0, 3, vec![info("a"), info("b")]);
        state.set_listing(2, 3, vec![info("c")]);
        assert_eq!(state.listing.as_ref().map(|l| l.entries.len()), Some(3));
        state.set_listing(0, 1, vec![info("z")]);
        assert_eq!(state.listing.as_ref().map(|l| l.entries.len()), Some(1));
    }

    #[test]
    fn asking_for_more_skips_what_is_shown() {
        let mut state = State::default();
        assert!(state.update(Msg::More).is_none());
        state.set_listing(0, 5, vec![info("a"), info("b")]);
        assert_eq!(state.update(Msg::More), Some(fetch(2)));
    }

    #[test]
    fn a_report_is_opened_saved_and_closed() {
        let mut state = State::default();
        state.set_listing(0, 1, vec![info("3-ana/x_crash")]);
        assert!(matches!(
            state.update(Msg::Open("3-ana/x_crash".into())),
            Some(Action::Send(_, Purpose::GetReport(_)))
        ));
        let mut crash = Report::new(Kind::Crash);
        crash.game = "Contra".into();
        crash.crash = Some(overlan_diag::Crash {
            cause: "access violation".into(),
            code: Some("0xc0000005".into()),
            at: Some("core.dll+0x10".into()),
            ..overlan_diag::Crash::default()
        });
        let json = serde_json::to_string(&crash).unwrap_or_default();
        state.opened("3-ana/x_crash".into(), json.clone(), vec![1, 2, 3]);
        let Some(Action::SaveReport {
            id,
            json: saved,
            dump,
        }) = state.update(Msg::Save)
        else {
            panic!("expected a save");
        };
        assert_eq!((id.as_str(), saved, dump), ("3-ana/x_crash", json, vec![1, 2, 3]));
        let Some(open) = state.open.as_ref() else {
            panic!("open");
        };
        let Some(report) = open.report.as_ref() else {
            panic!("readable");
        };
        let lines = sections(Lang::En, open, report);
        let text = lines
            .iter()
            .fold(String::new(), |all, (a, b)| all + &format!("{a}: {b}\n"));
        assert!(text.contains("Ana"), "{text}");
        assert!(
            text.contains("access violation (0xc0000005) at core.dll+0x10"),
            "{text}"
        );
        state.update(Msg::Close);
        assert!(state.open.is_none());
    }

    #[test]
    fn every_kind_of_report_reads_in_both_languages() {
        let mut session = Report::new(Kind::Session);
        session.session = Some(overlan_diag::Session {
            mode: "rollback".into(),
            secs: 600,
            fps_median: 60.0,
            fps_low1: 48.0,
            target_fps: 60.1,
            peers: vec![overlan_diag::PeerStats {
                name: "Luis".into(),
                ping_ms: Some((40, 90)),
                jitter_ms: Some(2.5),
                loss_permille: Some(3),
                route: Some("direct".into()),
            }],
            rollback: Some(overlan_diag::Rollback::default()),
            ..overlan_diag::Session::default()
        });
        for lang in Lang::ALL {
            let open = Open {
                id: "x".into(),
                member: "Ana".into(),
                at: 0,
                json: String::new(),
                dump: Vec::new(),
                report: Some(session.clone()),
            };
            let lines = sections(lang, &open, &session);
            assert!(
                lines.iter().any(|(_, v)| v.contains("Luis") && v.contains("90")),
                "{lang:?}"
            );
        }
    }
}
