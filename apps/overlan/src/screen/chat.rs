//! Group chat: the conversation and a message box.
//!
//! Messages from the same person within a few minutes are grouped under
//! one name, as in any chat. A right click on a message copies it.

use std::collections::VecDeque;

use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, space, stack, text, text_input};
use iced::{Alignment, Color, Element, Length, Padding};
use overlan_ipc::{ChatMessage, RequestKind, Snapshot, Status};
use overlan_ui::icon::Icon;
use overlan_ui::style::input as input_style;
use overlan_ui::style::light::fall;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, TEXT_SMALL};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::{Presence, avatar};
use overlan_ui::widget::button::{button, icon_button};
use overlan_ui::widget::kit::{bordered, page_header};
use overlan_ui::widget::menu::right_click;
use overlan_ui::widget::plane::card;
use overlan_ui::widget::say;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::section::{divider, heading};
use overlan_ui::widget::tooltip::{Position, tip};
use overlan_ui::widget::truncate::truncate;

use super::shell::wrapped;
use super::{Ctx, empty_state};
use crate::action::{Action, Purpose, Tab};
use crate::format;
use crate::i18n::{Key, Lang};
use crate::validate;

/// Messages closer than this to the previous one of the same person join
/// its group, in milliseconds.
const GROUP_WITHIN_MS: u64 = 5 * 60 * 1000;
/// The id of the message box, to focus it.
pub(crate) const INPUT: &str = "chat-input";
/// Height over which the messages of the [`dock`] fade out at the top.
const FADE: f32 = 28.0;

/// The message being typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    draft: String,
    /// Messages the service has not accepted yet, oldest first (it answers
    /// them in order).
    sending: VecDeque<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Draft(String),
    Send,
    /// Start a message to someone (from their menu).
    Mention(String),
    /// The "@" button: starts a mention where the text ends.
    At,
    /// Right click on a message: copies it.
    Copy(String),
}

impl State {
    pub(crate) fn update(&mut self, msg: Msg) -> Option<Action> {
        match msg {
            Msg::Draft(text) => {
                self.draft = validate::limit(&text, validate::MAX_CHAT_CHARS);
                None
            }
            Msg::Send => {
                let text = validate::chat_text(&self.draft)?;
                self.draft.clear();
                self.sending.push_back(text.clone());
                Some(Action::Send(RequestKind::Chat { text }, Purpose::Chat))
            }
            Msg::Mention(name) => {
                let mention = format!("@{name} ");
                if !self.draft.starts_with(&mention) {
                    self.draft =
                        validate::limit(&format!("{mention}{}", self.draft), validate::MAX_CHAT_CHARS);
                }
                Some(Action::Navigate(Tab::Chat))
            }
            Msg::At => {
                let gap = if self.draft.is_empty() || self.draft.ends_with(' ') {
                    ""
                } else {
                    " "
                };
                self.draft = validate::limit(&format!("{}{gap}@", self.draft), validate::MAX_CHAT_CHARS);
                None
            }
            Msg::Copy(text) => Some(Action::Copy(text)),
        }
    }

    /// The service accepted the oldest message on its way.
    pub(crate) fn sent(&mut self) {
        self.sending.pop_front();
    }

    /// The oldest message on its way could not go: it returns to the field,
    /// unless something else was typed there meanwhile.
    pub(crate) fn not_sent(&mut self) {
        if let Some(text) = self.sending.pop_front()
            && self.draft.is_empty()
        {
            self.draft = text;
        }
    }
}

/// The page.
pub(crate) fn view<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let header = page_header(lang.t(Key::NavChat), who_reads(lang, snapshot), Vec::new());
    let conversation = bordered(
        column![
            scroll(container(history(ctx, snapshot)).padding(SPACE_XL))
                .anchor_bottom()
                .height(Length::Fill),
            divider(),
            container(composer(state, ctx, snapshot)).padding([SPACE_MD, SPACE_XL]),
        ]
        .height(Length::Fill),
    )
    .height(Length::Fill);
    super::shell::centered_fill(column![header, conversation].spacing(24).height(Length::Fill))
}

/// The chat inside another page, under a list or under the inspector: a
/// title, the last messages and the box to write. It fills the room it
/// gets. `ground` is the color of the plane it lies on, into which the
/// messages fade at the top.
pub(crate) fn dock<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    ground: Color,
) -> Element<'a, Msg> {
    let m = &ctx.frame.m;
    let title = heading(
        m,
        ctx.lang.t(Key::NavChat),
        Some(who_reads(ctx.lang, snapshot)),
        None,
    );
    let log: Element<'a, Msg> = if snapshot.chat.is_empty() {
        // Small enough for the least room a dock gets.
        let words = column![
            say::strong(m, ctx.lang.t(Key::ChatEmptyTitle)),
            say::quiet(m, ctx.lang.t(Key::ChatEmptyText))
                .align_x(Alignment::Center)
                .wrapping(Wrapping::WordOrGlyph),
        ]
        .align_x(Alignment::Center);
        container(words).padding([0.0, m.pad]).center(Length::Fill).into()
    } else {
        scroll(
            container(history(ctx, snapshot))
                .padding(Padding::from([SPACE_LG, m.pad]))
                .width(Length::Fill),
        )
        .anchor_bottom()
        .height(Length::Fill)
        .into()
    };
    let fade = container(space())
        .width(Length::Fill)
        .height(FADE)
        .style(move |_theme| container::Style {
            background: Some(fall(ground, color::with_alpha(ground, 0.0), None, FADE)),
            ..container::Style::default()
        });
    column![
        container(title).padding(Padding::from([SPACE_LG, m.pad]).bottom(SPACE_XS)),
        stack![log, fade].height(Length::Fill),
        container(composer(state, ctx, snapshot)).padding(Padding::from([0.0, m.pad]).bottom(SPACE_LG)),
    ]
    .into()
}

/// "6 online now", or this device's state while it is not connected.
fn who_reads(lang: Lang, snapshot: &Snapshot) -> String {
    if snapshot.status != Status::Connected {
        return lang.t(super::shell::status_key(snapshot.status)).to_owned();
    }
    match snapshot.members.iter().filter(|m| m.online).count() {
        0 => lang.t(Key::MembersSummaryAlone).to_owned(),
        online => lang.tf(Key::ChatWhoReads, &[("n", &online.to_string())]),
    }
}

/// The messages, grouped by person; or what will show up here.
fn history<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let my_id = snapshot.me.as_ref().map(|me| me.node_id);
    let now = format::unix_now();
    if snapshot.chat.is_empty() {
        return empty_state(
            Icon::Chat,
            lang.t(Key::ChatEmptyTitle),
            lang.t(Key::ChatEmptyText),
            None,
        );
    }
    let mut list = column![].spacing(ctx.frame.m.gap - SPACE_SM);
    let mut group: Vec<&ChatMessage> = Vec::new();
    for message in &snapshot.chat {
        let joins = group.last().is_some_and(|last| {
            last.from == message.from && message.at.saturating_sub(last.at) < GROUP_WITHIN_MS
        });
        if !joins && !group.is_empty() {
            list = list.push(group_view(ctx, &group, my_id, now));
            group.clear();
        }
        group.push(message);
    }
    if !group.is_empty() {
        list = list.push(group_view(ctx, &group, my_id, now));
    }
    list.width(Length::Fill).into()
}

/// The box to write a message, and how to use it.
fn composer<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let connected = snapshot.status == Status::Connected;
    let placeholder = if connected {
        Key::ChatPlaceholder
    } else {
        Key::ChatOfflinePlaceholder
    };
    let input = text_input(lang.t(placeholder), &state.draft)
        .id(INPUT)
        .on_input_maybe(connected.then_some(Msg::Draft))
        .on_submit_maybe(connected.then_some(Msg::Send))
        .size(m.body)
        .padding([7.0, 8.0])
        .style(input_style::plain);
    let can_send = connected && validate::chat_text(&state.draft).is_some();
    let at = tip(
        icon_button(Icon::AtSign)
            .metrics(m)
            .on_press_maybe(connected.then_some(Msg::At)),
        lang.t(Key::ChatMention),
        Position::Top,
    );
    let send = button(lang.t(Key::ChatSend))
        .icon(Icon::Send)
        .metrics(m)
        .on_press_maybe(can_send.then_some(Msg::Send));
    column![
        card(
            container(row![input, at, send].spacing(SPACE_XS).align_y(Alignment::Center))
                .padding(5)
                .width(Length::Fill),
        ),
        text(lang.t(Key::ChatHint)).size(TEXT_SMALL).color(color::MUTED),
    ]
    .spacing(SPACE_SM)
    .into()
}

/// Messages of one person, under their name and the time of the first.
fn group_view<'a>(
    ctx: &Ctx<'_>,
    group: &[&'a ChatMessage],
    my_id: Option<u32>,
    now: u64,
) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let first = group[0];
    let mine = my_id == Some(first.from);
    let name = if mine {
        lang.t(Key::ChatYou).to_owned()
    } else {
        first.from_name.clone()
    };
    let when = format::ago(lang, now, first.at / 1000);
    let mut lines = column![
        row![
            truncate(name).size(m.body).font(font::SEMIBOLD).color(if mine {
                color::ACCENT_TEXT
            } else {
                color::TEXT
            }),
            text(when)
                .size(TEXT_SMALL)
                .color(color::MUTED)
                .wrapping(Wrapping::None),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center)
    ]
    .spacing(1)
    .width(Length::Fill);
    for message in group {
        let line = container(wrapped(say::plain(m, message.text.as_str()))).width(Length::Fill);
        let copied = message.text.clone();
        lines = lines.push(right_click(line, move |_| Msg::Copy(copied.clone())));
    }
    row![avatar(&first.from_name, 28.0, Presence::Plain), lines]
        .spacing(SPACE_MD)
        .align_y(Alignment::Start)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sending_clears_the_draft_and_trims() {
        let mut state = State::default();
        state.update(Msg::Draft("  hello  ".into()));
        let action = state.update(Msg::Send);
        assert_eq!(
            action,
            Some(Action::Send(
                RequestKind::Chat { text: "hello".into() },
                Purpose::Chat
            ))
        );
        assert_eq!(state.draft, "");
    }

    #[test]
    fn blank_drafts_are_not_sent() {
        let mut state = State::default();
        state.update(Msg::Draft("   ".into()));
        assert_eq!(state.update(Msg::Send), None);
        assert_eq!(state.draft, "   ");
    }

    #[test]
    fn mentioning_starts_the_draft_once_and_opens_the_chat() {
        let mut state = State::default();
        state.update(Msg::Draft("hi".into()));
        assert_eq!(
            state.update(Msg::Mention("Ana".into())),
            Some(Action::Navigate(Tab::Chat))
        );
        state.update(Msg::Mention("Ana".into()));
        assert_eq!(state.draft, "@Ana hi");
    }

    #[test]
    fn the_at_button_starts_a_mention_after_the_text() {
        let mut state = State::default();
        state.update(Msg::At);
        assert_eq!(state.draft, "@");
        state.update(Msg::Draft("hi".into()));
        state.update(Msg::At);
        assert_eq!(state.draft, "hi @");
    }

    #[test]
    fn drafts_are_limited_to_the_chat_maximum() {
        let mut state = State::default();
        state.update(Msg::Draft("x".repeat(validate::MAX_CHAT_CHARS + 50)));
        assert_eq!(state.draft.chars().count(), validate::MAX_CHAT_CHARS);
    }
}
