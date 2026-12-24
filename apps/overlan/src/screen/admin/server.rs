//! The machine that connects everyone: its figures, and telling the members
//! that it moved.

use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length};
use overlan_ipc::{ServerStats, Snapshot};
use overlan_ui::icon::Icon;
use overlan_ui::style::input::{input, invalid};
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{Metrics, SPACE_LG, SPACE_MD, SPACE_SM};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::cover::icon_tile;
use overlan_ui::widget::input::field_for;
use overlan_ui::widget::list::{fitted_row, rows};
use overlan_ui::widget::plane::card;
use overlan_ui::widget::rich::rich_card;
use overlan_ui::widget::say;
use overlan_ui::widget::section::{heading, section};
use overlan_ui::widget::skeleton::skeleton;

use super::{Figure, Msg, State, back, inset, lead, parse_endpoints};
use crate::action::Purpose;
use crate::format;
use crate::i18n::{Key, Lang};
use crate::screen::shell::{Subject, inspector};
use crate::screen::{Ctx, network};

const FIGURES: [Figure; 3] = [Figure::Uptime, Figure::Online, Figure::Relayed];

impl Figure {
    /// Its icon, its name and what it means.
    const fn look(self) -> (Icon, Key, Key) {
        match self {
            Self::Uptime => (Icon::Clock, Key::StatsUptime, Key::StatsUptimeHelp),
            Self::Online => (Icon::Users, Key::StatsOnline, Key::AdminServerText),
            Self::Relayed => (Icon::Server, Key::StatsRelayed, Key::StatsRelayedTip),
        }
    }

    fn value(self, lang: Lang, stats: &ServerStats) -> String {
        match self {
            Self::Uptime => format::uptime(stats.uptime_secs),
            Self::Online => stats.online.to_string(),
            Self::Relayed => format::bytes(lang, stats.relayed_bytes),
        }
    }
}

pub(super) fn list<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let refreshing = ctx.loading(|p| matches!(p, Purpose::Stats));
    let refresh = button(lang.t(Key::Refresh))
        .metrics(m)
        .icon(Icon::Refresh)
        .loading_maybe(refreshing)
        .on_press_maybe(refreshing.is_none().then_some(Msg::RefreshStats));
    let figures: Element<'a, Msg> = if state.stats.is_none() && refreshing.is_none() {
        card(
            container(say::quiet(m, lang.t(Key::NoData)))
                .padding(SPACE_LG)
                .width(Length::Fill),
        )
        .into()
    } else {
        card(rows(FIGURES.map(|figure| figure_row(state, ctx, figure)).into())).into()
    };
    let usage = column![
        lead(m, lang.t(Key::AdminServerText)),
        column![
            heading(m, lang.t(Key::ServerSection), None, Some(refresh.view())),
            figures
        ]
        .spacing(SPACE_MD),
    ]
    .spacing(SPACE_LG);
    inset(column![usage, section(m, lang.t(Key::AdvancedZone), mover(state, ctx))].spacing(m.gap))
}

fn figure_row<'a>(state: &State, ctx: &Ctx<'_>, figure: Figure) -> overlan_ui::widget::list::Row<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let value: Element<'a, Msg> = match &state.stats {
        Some(known) => say::plain(m, figure.value(lang, known)).into(),
        None => skeleton(60, 12, ctx.seconds).into(),
    };
    let name = say::strong(m, lang.t(figure.look().1)).width(Length::Fill);
    let least = if *m == Metrics::LARGE { 60.0 } else { 52.0 };
    fitted_row(
        row![name, value].spacing(SPACE_LG).align_y(Alignment::Center),
        [9.0, SPACE_LG],
        least,
    )
    .selected(state.figure == figure)
    .on_press(Msg::ChooseFigure(figure))
}

/// The form that announces a new address of the server.
fn mover<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let busy = ctx.loading(|p| matches!(p, Purpose::PublishMove));
    let valid = parse_endpoints(&state.move_to).is_some();
    let wrong = !state.move_to.trim().is_empty() && !valid;
    let hint = if wrong {
        say::small(m, lang.t(Key::MoveInvalid)).color(color::DANGER_TEXT)
    } else {
        say::small(m, lang.t(Key::MoveHint))
    };
    let line = row![
        field_for(m, lang.t(Key::MovePlaceholder), &state.move_to)
            .style(if wrong { invalid } else { input })
            .on_input(Msg::MoveTo)
            .on_submit(Msg::Move),
        button(lang.t(Key::MoveAction))
            .metrics(m)
            .variant(Variant::Danger)
            .loading_maybe(busy)
            .on_press_maybe((valid && busy.is_none()).then_some(Msg::Move)),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let wraps = iced::widget::text::Wrapping::WordOrGlyph;
    let content = column![
        column![
            say::strong(m, lang.t(Key::MoveSection)),
            say::small(m, lang.t(Key::MoveExplain)).wrapping(wraps),
        ]
        .spacing(4),
        line,
        hint.wrapping(wraps),
    ]
    .spacing(SPACE_MD);
    card(container(content).padding(SPACE_LG).width(Length::Fill)).into()
}

pub(super) fn detail<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Msg> {
    let (lang, m) = (ctx.lang, &ctx.frame.m);
    let (icon, name, help) = state.figure.look();
    let value = match &state.stats {
        Some(known) => state.figure.value(lang, known),
        None if ctx.loading(|p| matches!(p, Purpose::Stats)).is_some() => "\u{2026}".to_owned(),
        None => lang.t(Key::NoData).to_owned(),
    };
    let body = column![rich_card(m, lang.t(help))]
        .push(network::ways(ctx, snapshot, Key::InUseWithEach))
        .push(section(
            m,
            lang.t(Key::MoveSection),
            rich_card(m, lang.t(Key::MoveHint)),
        ))
        .push(network::your_connection(ctx, snapshot))
        .push(ctx.frame.large().then(|| network::good_to_know(ctx)))
        .spacing(m.gap);
    inspector(
        &ctx.frame,
        Subject {
            mark: Some(icon_tile(icon, 44.0)),
            title: lang.t(name).to_owned(),
            line: vec![(value, color::TEXT_2)],
            actions: Vec::new(),
            back: back(ctx),
        },
        body,
    )
}
