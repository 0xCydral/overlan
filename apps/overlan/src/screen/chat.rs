//! Group chat: the conversation and a message box.
//!
//! Messages from the same person within a few minutes are grouped under
//! one name, as in any chat. A right click on a message copies it.

use std::collections::VecDeque;

use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, space, text};
use iced::{Alignment, Element, Length};
use overlan_ipc::{ChatMessage, RequestKind, Snapshot, Status};
use overlan_ui::icon::Icon;
use overlan_ui::theme::metrics::{
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, TEXT_BASE, TEXT_CAPTION, TEXT_SMALL,
};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::{Presence, avatar};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::input::field;
use overlan_ui::widget::kit::{bordered, page_header};
use overlan_ui::widget::menu::right_click;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::section::divider;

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
    let my_id = snapshot.me.as_ref().map(|me| me.node_id);
    let now = format::unix_now();
    let online = snapshot.members.iter().filter(|m| m.online).count();
    let header = page_header(
        lang.t(Key::NavChat),
        lang.tf(Key::ChatWhoReads, &[("n", &online.to_string())]),
        Vec::new(),
    );

    let history: Element<'a, Msg> = if snapshot.chat.is_empty() {
        empty_state(
            Icon::Chat,
            lang.t(Key::ChatEmptyTitle),
            lang.t(Key::ChatEmptyText),
            None,
        )
    } else {
        let mut list = column![].spacing(SPACE_LG);
        let mut group: Vec<&ChatMessage> = Vec::new();
        for message in &snapshot.chat {
            let joins = group.last().is_some_and(|last| {
                last.from == message.from && message.at.saturating_sub(last.at) < GROUP_WITHIN_MS
            });
            if !joins && !group.is_empty() {
                list = list.push(group_view(lang, &group, my_id, now));
                group.clear();
            }
            group.push(message);
        }
        if !group.is_empty() {
            list = list.push(group_view(lang, &group, my_id, now));
        }
        container(list)
            .padding([SPACE_XL, SPACE_XL])
            .width(Length::Fill)
            .into()
    };

    let connected = snapshot.status == Status::Connected;
    let placeholder = if connected {
        Key::ChatPlaceholder
    } else {
        Key::ChatOfflinePlaceholder
    };
    let input = field(lang.t(placeholder), &state.draft)
        .id(INPUT)
        .on_input_maybe(connected.then_some(Msg::Draft))
        .on_submit_maybe(connected.then_some(Msg::Send))
        .padding([8.0, 12.0]);
    let can_send = connected && validate::chat_text(&state.draft).is_some();
    let send = button(lang.t(Key::ChatSend))
        .icon(Icon::Send)
        .variant(Variant::Primary)
        .on_press_maybe(can_send.then_some(Msg::Send));
    let composer = container(
        column![
            row![input, send].spacing(SPACE_SM).align_y(Alignment::Center),
            text(lang.t(Key::ChatHint)).size(TEXT_CAPTION).color(color::MUTED),
        ]
        .spacing(6),
    )
    .padding([SPACE_MD, SPACE_XL])
    .width(Length::Fill);

    let conversation = bordered(
        column![
            scroll(history).anchor_bottom().height(Length::Fill),
            divider(),
            composer,
        ]
        .height(Length::Fill),
    )
    .height(Length::Fill);
    super::shell::centered_fill(column![header, conversation].spacing(24).height(Length::Fill))
}

/// Messages of one person, under their name and the time of the first.
fn group_view<'a>(lang: Lang, group: &[&'a ChatMessage], my_id: Option<u32>, now: u64) -> Element<'a, Msg> {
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
            text(name.clone())
                .size(TEXT_BASE)
                .font(font::MEDIUM)
                .color(if mine { color::ACCENT_TEXT } else { color::TEXT }),
            text(when).size(TEXT_SMALL).color(color::MUTED),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center)
    ]
    .spacing(3)
    .width(Length::Fill);
    for message in group {
        let line = container(
            text(message.text.as_str())
                .size(TEXT_BASE)
                .color(color::TEXT_2)
                .line_height(1.45)
                .wrapping(Wrapping::WordOrGlyph)
                .width(Length::Fill),
        )
        .width(Length::Fill);
        let copied = message.text.clone();
        lines = lines.push(right_click(line, move |_| Msg::Copy(copied.clone())));
    }
    row![
        container(avatar(&first.from_name, 28.0, Presence::Plain)).padding(iced::Padding::ZERO.top(1.0)),
        lines,
        space().width(0),
    ]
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
    fn drafts_are_limited_to_the_chat_maximum() {
        let mut state = State::default();
        state.update(Msg::Draft("x".repeat(validate::MAX_CHAT_CHARS + 50)));
        assert_eq!(state.draft.chars().count(), validate::MAX_CHAT_CHARS);
    }
}
