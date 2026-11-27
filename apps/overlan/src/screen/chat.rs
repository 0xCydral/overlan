//! Group chat: history and a message box.

use iced::widget::text::Wrapping;
use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length};
use overlan_ipc::{ChatMessage, RequestKind, Snapshot, Status};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::input::field;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::text::{body, caption, strong};

use super::{Ctx, empty_state};
use crate::action::{Action, Purpose};
use crate::format;
use crate::i18n::Key;
use crate::validate;

/// The message being typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    draft: String,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Draft(String),
    Send,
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
                Some(Action::Send(RequestKind::Chat { text }, Purpose::Chat))
            }
        }
    }
}

pub(crate) fn view<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let my_id = snapshot.me.as_ref().map(|me| me.node_id);
    let now = format::unix_now();

    let history: Element<'a, Msg> = if snapshot.chat.is_empty() {
        empty_state(lang.t(Key::ChatEmptyTitle), lang.t(Key::ChatEmptyText))
    } else {
        let messages = snapshot
            .chat
            .iter()
            .map(|message| message_item(message, my_id, ctx, now));
        container(column(messages).spacing(SPACE_MD))
            .padding([SPACE_MD, SPACE_LG])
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
        .on_input_maybe(connected.then_some(Msg::Draft))
        .on_submit_maybe(connected.then_some(Msg::Send));
    let can_send = connected && validate::chat_text(&state.draft).is_some();
    let send = button(lang.t(Key::ChatSend))
        .icon(Icon::Send)
        .variant(Variant::Primary)
        .on_press_maybe(can_send.then_some(Msg::Send));

    let composer = container(row![input, send].spacing(SPACE_SM).align_y(Alignment::Center))
        .padding([SPACE_MD, SPACE_LG])
        .width(Length::Fill);

    column![
        scroll(history).anchor_bottom().height(Length::Fill),
        overlan_ui::widget::section::divider(),
        composer,
    ]
    .into()
}

fn message_item<'a>(
    message: &'a ChatMessage,
    my_id: Option<u32>,
    ctx: &Ctx<'_>,
    now: u64,
) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let mine = my_id == Some(message.from);
    let author = if mine {
        strong(lang.t(Key::ChatYou)).color(color::ACCENT)
    } else {
        strong(message.from_name.as_str())
    };
    let when = format::ago(lang, now, message.at / 1000);

    column![
        row![author, caption(when)]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
        body(message.text.as_str())
            .wrapping(Wrapping::WordOrGlyph)
            .width(Length::Fill),
    ]
    .spacing(2)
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
    fn drafts_are_limited_to_the_chat_maximum() {
        let mut state = State::default();
        state.update(Msg::Draft("x".repeat(validate::MAX_CHAT_CHARS + 50)));
        assert_eq!(state.draft.chars().count(), validate::MAX_CHAT_CHARS);
    }
}
