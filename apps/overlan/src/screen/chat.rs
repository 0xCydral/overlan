//! Group chat: the conversation and a message box.
//!
//! Messages from the same person within a few minutes are grouped under
//! one name, as in any chat. A right click on a message copies it.

use std::collections::VecDeque;
use std::net::IpAddr;

use iced::widget::text::Wrapping;
use iced::widget::{button as iced_button, column, container, hover, row, space, stack, text, text_input};
use iced::{Alignment, Color, Element, Length, Padding, Pixels};
use overlan_ipc::{ChatMessage, Member, RequestKind, Snapshot, Status};
use overlan_ui::icon::Icon;
use overlan_ui::style::input as input_style;
use overlan_ui::style::light::fall;
use overlan_ui::theme::metrics::{
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XM, SPACE_XS, SPACE_XXL, TEXT_SMALL,
};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::{Presence, avatar};
use overlan_ui::widget::button::{Size, button, icon_button};
use overlan_ui::widget::cover::{cover, letter_tile};
use overlan_ui::widget::kit::dot_of;
use overlan_ui::widget::menu::right_click;
use overlan_ui::widget::plane::card;
use overlan_ui::widget::say;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::section::{calm, heading, rule};
use overlan_ui::widget::tooltip::{Position, tip};
use overlan_ui::widget::truncate::truncate;

use super::shell::{head, initials, split, wrapped};
use super::{Ctx, members, play, tint_of};
use crate::action::{Action, MenuTarget, Purpose, Tab};
use crate::app::Message;
use crate::format;
use crate::i18n::{Key, Lang};
use crate::roster;
use crate::validate;

/// Messages closer than this to the previous one of the same person join
/// its group, in milliseconds.
const GROUP_WITHIN_MS: u64 = 5 * 60 * 1000;
/// The id of the message box, to focus it.
pub(crate) const INPUT: &str = "chat-input";
/// Height over which the messages of the [`dock`] fade out at the top.
const FADE: f32 = 28.0;
/// Widest the conversation gets on the page.
const LOG_WIDTH: f32 = 920.0;
/// Widest a line of a message gets on the page.
const TEXT_WIDTH: f32 = 680.0;
/// Room of a face and the space after it on the page.
const FACE_PAGE: f32 = 54.0;
/// What the card of a room holds besides the name of its host: the cover,
/// "Open", the button and the space between them.
const ROOM_FIXED: f32 = 330.0;
/// Size of a face in the head of the page, the ring around it, and how much
/// two of them overlap.
const FACE: f32 = 28.0;
const FACE_RING: f32 = 2.0;
const FACE_OVERLAP: f32 = 6.0;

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

/// What the page shows around the conversation.
pub(crate) struct Around<'a> {
    /// The library, for the covers of the rooms friends open.
    pub(crate) library: &'a play::State,
    /// The member the inspector is about.
    pub(crate) chosen: Option<u32>,
    /// The inspector beside the conversation. Without one the conversation
    /// has the whole sheet, and a face opens the page of that member.
    pub(crate) inspector: Option<Element<'a, Message>>,
}

/// The page: who is here, the conversation and the box to write.
pub(crate) fn view<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    around: Around<'a>,
) -> Element<'a, Message> {
    let m = &ctx.frame.m;
    let beside = around.inspector.is_some() && !ctx.frame.narrow;
    let width = if beside { ctx.frame.list } else { ctx.frame.sheet() };
    let faces = faces(ctx, snapshot, width, around.chosen.filter(|_| beside), beside);
    let head = head(
        &ctx.frame,
        ctx.lang.t(Key::NavChat),
        who_reads(ctx.lang, snapshot),
        faces.into_iter().collect(),
    );
    let log: Element<'a, Message> = if snapshot.chat.is_empty() {
        container(history(ctx, snapshot).map(Message::Chat))
            .center(Length::Fill)
            .into()
    } else {
        let list = container(conversation(ctx, snapshot, around.library))
            .max_width(LOG_WIDTH)
            .width(Length::Fill);
        let log = scroll(
            container(list)
                .padding(Padding::from([SPACE_XM, m.pad]).bottom(if ctx.frame.large() {
                    SPACE_XL
                } else {
                    SPACE_LG
                }))
                .width(Length::Fill),
        )
        .anchor_bottom();
        // The last message stays next to the box to write, however few
        // there are.
        stack![
            container(log).height(Length::Fill).align_y(Alignment::End),
            fade(color::SHEET_TOP)
        ]
        .into()
    };
    let write = container(composer(state, ctx, snapshot).map(Message::Chat))
        .padding(Padding::from([SPACE_SM, m.pad]).bottom(SPACE_LG));
    let page = column![
        head,
        container(rule()).padding([0.0, SPACE_SM]),
        container(log).height(Length::Fill),
        write,
    ];
    split(&ctx.frame, page, around.inspector, false)
}

/// The faces of who is online, overlapping, as many as fit in `width`.
/// Pressing one shows that member: `beside` the chat, or on their page.
fn faces<'a>(
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    width: f32,
    chosen: Option<u32>,
    beside: bool,
) -> Option<Element<'a, Message>> {
    if snapshot.status == Status::Disconnected {
        return None;
    }
    let people: Vec<&Member> = roster::sorted(&snapshot.members)
        .into_iter()
        .filter(|member| member.online)
        .collect();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit = ((width * 0.45) / (FACE + 2.0 * FACE_RING - FACE_OVERLAP)).max(1.0) as usize;
    let more = people.len().saturating_sub(fit);
    let shown = people.into_iter().take(fit).map(|member| {
        let node = member.node_id;
        let ring = if chosen == Some(node) {
            color::ACCENT
        } else {
            color::PANEL
        };
        let face = iced_button(avatar(&member.name, FACE, Presence::Plain))
            .padding(FACE_RING)
            .on_press(if beside {
                Message::Members(members::Msg::Select(node))
            } else {
                Message::ShowMember(node)
            })
            .style(move |_theme, status| {
                let over = matches!(
                    status,
                    iced_button::Status::Hovered | iced_button::Status::Pressed
                );
                iced_button::Style {
                    background: Some(if over { color::BORDER_STRONGER } else { ring }.into()),
                    border: iced::border::rounded(FACE / 2.0 + FACE_RING),
                    ..iced_button::Style::default()
                }
            });
        tip(
            right_click(face, move |at| Message::OpenMenu(at, MenuTarget::Member(node))),
            member.name.clone(),
            Position::Bottom,
        )
    });
    let row = row(shown).spacing(-FACE_OVERLAP).align_y(Alignment::Center);
    let more = (more > 0).then(|| say::small(&ctx.frame.m, format!("+{more}")).wrapping(Wrapping::None));
    Some(
        row![row]
            .push(more)
            .spacing(SPACE_SM)
            .align_y(Alignment::Center)
            .into(),
    )
}

/// What everyone wrote, after a word on whose chat this is.
fn conversation<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot, library: &'a play::State) -> Element<'a, Message> {
    let m = &ctx.frame.m;
    let large = ctx.frame.large();
    let network = snapshot.network_name.as_deref().unwrap_or("Overlan");
    let start = column![
        letter_tile(initials(network), if large { 56.0 } else { 44.0 }),
        container(
            truncate(network.to_owned())
                .size(m.title)
                .line(28.0)
                .font(font::BOLD)
        )
        .padding(Padding::ZERO.top(SPACE_SM)),
        say::quiet(m, ctx.lang.t(Key::ChatEveryone)),
    ]
    .spacing(if large { SPACE_MD } else { SPACE_SM });

    let rooms = rooms(snapshot);
    let connected = snapshot.status == Status::Connected;
    let my_id = snapshot.me.as_ref().map(|me| me.node_id);
    let now = format::unix_now();
    let groups = grouped(&snapshot.chat)
        .into_iter()
        .map(|group| page_group(ctx, &group, my_id, now, (&rooms, connected), library));
    column![start]
        .extend(groups)
        .spacing(if large { 40.0 } else { SPACE_XM })
        .width(Length::Fill)
        .into()
}

/// The open rooms friends wrote about, each with the last message of its
/// host that names the game: the room is offered under it.
fn rooms(snapshot: &Snapshot) -> Vec<(&ChatMessage, &Member)> {
    snapshot
        .members
        .iter()
        .filter(|member| play::has_room(member))
        .filter_map(|member| {
            let game = member.hosting.as_ref()?.game.to_lowercase();
            let said = snapshot.chat.iter().rev().find(|message| {
                message.from == member.node_id && message.text.to_lowercase().contains(&game)
            })?;
            Some((said, member))
        })
        .collect()
}

/// Messages of one person in the page: larger than in the [`dock`], each
/// with a button to copy it.
fn page_group<'a>(
    ctx: &Ctx<'_>,
    group: &[&'a ChatMessage],
    my_id: Option<u32>,
    now: u64,
    (rooms, connected): (&[(&ChatMessage, &'a Member)], bool),
    library: &'a play::State,
) -> Element<'a, Message> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let large = ctx.frame.large();
    let first = group[0];
    let mut lines = column![byline(ctx, first, my_id, now)]
        .spacing(2)
        .width(Length::Fill);
    for message in group {
        let line = container(wrapped(
            say::plain(m, message.text.as_str())
                .size(m.lead)
                .line_height(Pixels(if large { 26.0 } else { 24.0 })),
        ))
        .padding(Padding::ZERO.right(SPACE_XXL))
        .max_width(TEXT_WIDTH)
        .width(Length::Fill);
        let copy = |text: &str| Message::Chat(Msg::Copy(text.to_owned()));
        let button = tip(
            icon_button(Icon::Copy)
                .size(Size::Small)
                .on_press(copy(&message.text)),
            lang.t(Key::InviteCopyMessage),
            Position::Top,
        );
        let line = hover(
            line,
            container(button)
                .width(Length::Fill)
                .max_width(TEXT_WIDTH)
                .align_x(Alignment::End),
        );
        let text = message.text.clone();
        lines = lines.push(right_click(line, move |_| Message::Chat(Msg::Copy(text.clone()))));
        for (_, host) in rooms.iter().filter(|(said, _)| said.id == message.id) {
            lines = lines.push(room_card(ctx, host, library, connected));
        }
    }
    row![
        avatar(&first.from_name, if large { 40.0 } else { 36.0 }, Presence::Plain),
        lines
    ]
    .spacing(14)
    .align_y(Alignment::Start)
    .into()
}

/// The room `host` has open, to join it from the conversation.
fn room_card<'a>(
    ctx: &Ctx<'_>,
    host: &'a Member,
    library: &'a play::State,
    connected: bool,
) -> Element<'a, Message> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let large = ctx.frame.large();
    let game = host.hosting.as_ref().map_or("", |hosting| hosting.game.as_str());
    let widest: f32 = if large { 600.0 } else { 520.0 };
    let width = widest.min(ctx.frame.list - m.pad * 2.0 - FACE_PAGE);
    let whose = row![
        container(
            truncate(lang.tf(Key::PlayRoomBy, &[("name", &host.name)]))
                .size(m.lead)
                .color(color::TEXT_2)
        )
        .max_width((width - ROOM_FIXED).max(0.0)),
        dot_of(color::SUCCESS),
        say::plain(m, lang.t(Key::RoomOpen))
            .size(m.lead)
            .color(color::SUCCESS)
            .wrapping(Wrapping::None),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let texts = column![
        truncate(game.to_owned()).size(m.lead).line(22.0).font(font::BOLD),
        whose
    ]
    .spacing(2)
    .width(Length::Fill);
    let join = button(lang.t(Key::PlayJoin))
        .icon(Icon::Play)
        .metrics(m)
        .on_press_maybe(connected.then(|| Message::Play(play::Msg::Join(IpAddr::V4(host.address)))));
    let line = row![cover(library.art_of(game), 84.0, 60.0), texts, join]
        .spacing(SPACE_LG)
        .align_y(Alignment::Center);
    container(
        card(
            container(line)
                .padding(if large {
                    Padding::new(SPACE_LG)
                } else {
                    Padding::new(SPACE_MD).right(SPACE_LG)
                })
                .width(Length::Fill),
        )
        .tint(tint_of(library, game)),
    )
    .padding(Padding::ZERO.top(SPACE_SM))
    .max_width(width)
    .into()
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
    column![
        container(title).padding(Padding::from([SPACE_LG, m.pad]).bottom(SPACE_XS)),
        stack![log, fade(ground)].height(Length::Fill),
        container(composer(state, ctx, snapshot)).padding(Padding::from([0.0, m.pad]).bottom(SPACE_LG)),
    ]
    .into()
}

/// The top of the messages, where they fade into `ground`.
fn fade<'a, M: 'a>(ground: Color) -> Element<'a, M> {
    container(space())
        .width(Length::Fill)
        .height(FADE)
        .style(move |_theme| container::Style {
            background: Some(fall(ground, color::with_alpha(ground, 0.0), None, FADE)),
            ..container::Style::default()
        })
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
        return calm(
            &ctx.frame.m,
            Icon::Chat,
            lang.t(Key::ChatEmptyTitle),
            lang.t(Key::ChatEmptyText),
            None,
        );
    }
    let groups = grouped(&snapshot.chat)
        .into_iter()
        .map(|group| group_view(ctx, &group, my_id, now));
    column(groups)
        .spacing(ctx.frame.m.gap - SPACE_SM)
        .width(Length::Fill)
        .into()
}

/// The messages in groups of one person each, written close together.
fn grouped(chat: &[ChatMessage]) -> Vec<Vec<&ChatMessage>> {
    let mut groups: Vec<Vec<&ChatMessage>> = Vec::new();
    for message in chat {
        match groups.last_mut() {
            Some(group)
                if group.last().is_some_and(|last| {
                    last.from == message.from && message.at.saturating_sub(last.at) < GROUP_WITHIN_MS
                }) =>
            {
                group.push(message);
            }
            _ => groups.push(vec![message]),
        }
    }
    groups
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

/// Who wrote `first`, and when.
fn byline<'a, M: 'a>(ctx: &Ctx<'_>, first: &ChatMessage, my_id: Option<u32>, now: u64) -> Element<'a, M> {
    let lang = ctx.lang;
    let mine = my_id == Some(first.from);
    let (name, tone) = if mine {
        (lang.t(Key::ChatYou).to_owned(), color::ACCENT_TEXT)
    } else {
        (first.from_name.clone(), color::TEXT)
    };
    row![
        truncate(name)
            .size(ctx.frame.m.body)
            .font(font::SEMIBOLD)
            .color(tone),
        text(format::ago(lang, now, first.at / 1000))
            .size(TEXT_SMALL)
            .color(color::MUTED)
            .wrapping(Wrapping::None),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center)
    .into()
}

/// Messages of one person, under their name and the time of the first.
fn group_view<'a>(
    ctx: &Ctx<'_>,
    group: &[&'a ChatMessage],
    my_id: Option<u32>,
    now: u64,
) -> Element<'a, Msg> {
    let first = group[0];
    let mut lines = column![byline(ctx, first, my_id, now)]
        .spacing(1)
        .width(Length::Fill);
    for message in group {
        let line = container(wrapped(say::plain(&ctx.frame.m, message.text.as_str()))).width(Length::Fill);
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

    fn message(id: u64, from: u32, minute: u64, text: &str) -> ChatMessage {
        ChatMessage {
            id,
            from,
            from_name: String::new(),
            text: text.into(),
            at: minute * 60 * 1000,
        }
    }

    #[test]
    fn messages_group_by_person_while_they_are_close_in_time() {
        let chat = [
            message(1, 10, 0, "a"),
            message(2, 10, 4, "b"),
            message(3, 11, 4, "c"),
            message(4, 11, 9, "d"),
        ];
        let ids: Vec<Vec<u64>> = grouped(&chat)
            .iter()
            .map(|group| group.iter().map(|message| message.id).collect())
            .collect();
        assert_eq!(ids, [vec![1, 2], vec![3], vec![4]]);
    }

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
