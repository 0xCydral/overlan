//! Member list row.
//!
//! ```
//! use overlan_ui::widget::member::member_row;
//!
//! #[derive(Clone)]
//! enum Message {
//!     Select(u32),
//! }
//!
//! # fn view<'a>() -> iced::Element<'a, Message> {
//! member_row("Alice")
//!     .ip("10.8.0.2")
//!     .ping(34)
//!     .path("Direct", "Connected peer to peer", overlan_ui::widget::tag::Tone::Accent)
//!     .game("Minecraft")
//!     .port(25565)
//!     .selected(true)
//!     .on_press(Message::Select(1))
//!     .into()
//! # }
//! ```

use iced::widget::{button, column, container, row};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::icon::Icon;
use crate::style::container as shapes;
use crate::theme::metrics::{RADIUS, ROW_HEIGHT, TEXT_BASE, TEXT_CAPTION, TEXT_SMALL};
use crate::theme::{color, font};
use crate::widget::status::{Dot, Quality, status_dot};
use crate::widget::tag::{Tone, tag};
use crate::widget::text::ellipsize;
use crate::widget::tooltip::{Position, tip};

/// Maximum number of characters of the game name shown in the tag.
pub const GAME_TAG_MAX_CHARS: usize = 14;

/// Builder for a member row. Convert it with `.into()` or [`Member::view`].
#[derive(Debug, Clone)]
pub struct Member<Message> {
    name: String,
    you_label: Option<String>,
    ip: Option<String>,
    ping_ms: Option<u32>,
    status: Dot,
    game: Option<String>,
    port: Option<u16>,
    note: Option<String>,
    path: Option<PathTag>,
    selected: bool,
    disclosure: Option<bool>,
    on_press: Option<Message>,
}

/// A small pill describing how the member is reached, with an explanation
/// shown in a tooltip.
#[derive(Debug, Clone)]
struct PathTag {
    label: String,
    tooltip: String,
    tone: Tone,
}

/// Creates a member row for `name`, offline and without details.
#[must_use]
pub fn member_row<Message>(name: impl Into<String>) -> Member<Message> {
    Member {
        name: name.into(),
        you_label: None,
        ip: None,
        ping_ms: None,
        status: Dot::Offline,
        game: None,
        port: None,
        note: None,
        path: None,
        selected: false,
        disclosure: None,
        on_press: None,
    }
}

impl<Message> Member<Message> {
    /// Marks the row as the local user, adding a small muted `label` (a
    /// translated "you") after the name.
    #[must_use]
    pub fn you(mut self, label: impl Into<String>) -> Self {
        self.you_label = Some(label.into());
        self
    }

    /// Sets the virtual IP address, shown in monospace.
    #[must_use]
    pub fn ip(mut self, ip: impl Into<String>) -> Self {
        self.ip = Some(ip.into());
        self
    }

    /// Sets the round-trip time. Also sets the status dot to the matching
    /// [`Quality`]; call [`status`](Self::status) afterwards to override it.
    #[must_use]
    pub fn ping(mut self, ms: u32) -> Self {
        self.ping_ms = Some(ms);
        self.status = Quality::from_ping_ms(ms).into();
        self
    }

    /// Sets the status dot explicitly.
    #[must_use]
    pub fn status(mut self, status: Dot) -> Self {
        self.status = status;
        self
    }

    /// Shows a green tag with the game being played. Long names are
    /// ellipsized.
    #[must_use]
    pub fn game(mut self, game: impl Into<String>) -> Self {
        self.game = Some(game.into());
        self
    }

    /// Sets the port shown after the game name in the game tag.
    #[must_use]
    pub fn port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    /// Shows muted `note` text in the detail line, after the IP and ping.
    /// Typically "seen 2 h ago" for an offline member.
    #[must_use]
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Shows a small pill after the IP and ping that tells how the member
    /// is reached (for example "Direct" or "Relay"), with `tooltip`
    /// explaining it.
    #[must_use]
    pub fn path(mut self, label: impl Into<String>, tooltip: impl Into<String>, tone: Tone) -> Self {
        self.path = Some(PathTag {
            label: label.into(),
            tooltip: tooltip.into(),
            tone,
        });
        self
    }

    /// Draws the row with the selected background.
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Shows a chevron at the end of the row: pointing down when `open`,
    /// right otherwise. Use it when pressing the row reveals details.
    #[must_use]
    pub fn disclosure(mut self, open: bool) -> Self {
        self.disclosure = Some(open);
        self
    }

    /// Sets the message emitted when the row is pressed. Without it the row
    /// is still drawn normally but does not react to the pointer.
    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Builds the widget.
    #[must_use]
    pub fn view<'a>(self) -> Element<'a, Message>
    where
        Message: Clone + 'a,
    {
        let name_color = if self.status == Dot::Offline {
            color::TEXT_2
        } else {
            color::TEXT
        };
        let mut name_line = row![
            iced::widget::text(self.name)
                .size(TEXT_BASE)
                .color(name_color)
                .wrapping(iced::widget::text::Wrapping::None)
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Some(label) = self.you_label {
            name_line = name_line.push(iced::widget::text(label).size(TEXT_CAPTION).color(color::MUTED));
        }

        let mut has_detail = false;
        let mut detail_line = row![].spacing(6).align_y(Alignment::Center);
        if let Some(ip) = self.ip {
            has_detail = true;
            detail_line = detail_line.push(
                iced::widget::text(ip)
                    .size(TEXT_CAPTION)
                    .font(font::MONO)
                    .color(color::MUTED),
            );
        }
        if let Some(ms) = self.ping_ms {
            if has_detail {
                detail_line =
                    detail_line.push(iced::widget::text("\u{b7}").size(TEXT_SMALL).color(color::MUTED));
            }
            detail_line = detail_line.push(
                iced::widget::text(format!("{ms} ms"))
                    .size(TEXT_CAPTION)
                    .color(Quality::from_ping_ms(ms).color()),
            );
            has_detail = true;
        }
        if let Some(note) = self.note {
            if has_detail {
                detail_line =
                    detail_line.push(iced::widget::text("\u{b7}").size(TEXT_SMALL).color(color::MUTED));
            }
            detail_line = detail_line.push(
                iced::widget::text(note)
                    .size(TEXT_CAPTION)
                    .color(color::MUTED)
                    .wrapping(iced::widget::text::Wrapping::None),
            );
            has_detail = true;
        }
        if let Some(path) = self.path {
            has_detail = true;
            detail_line = detail_line.push(tip(tag(path.label, path.tone), path.tooltip, Position::Top));
        }

        // Long names are clipped at the tag instead of overlapping it.
        let name_line = container(name_line).width(Length::Fill).clip(true);

        let mut texts = column![name_line].spacing(2).width(Length::Fill);
        if has_detail {
            texts = texts.push(detail_line);
        }

        let mut line = row![status_dot(self.status), texts]
            .spacing(10)
            .align_y(Alignment::Center);
        if let Some(game) = self.game {
            line = line.push(game_tag(&game, self.port));
        }
        if let Some(open) = self.disclosure {
            let icon = if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let chevron: Element<'a, Message> = icon.view(14.0, color::MUTED).into();
            line = line.push(chevron);
        }

        let selected = self.selected;
        button(container(line).width(Length::Fill).center_y(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fixed(ROW_HEIGHT))
            .padding(Padding::from([0.0, 12.0]))
            .on_press_maybe(self.on_press)
            .style(move |_theme, status| row_style(selected, status))
            .into()
    }
}

impl<'a, Message: Clone + 'a> From<Member<Message>> for Element<'a, Message> {
    fn from(member: Member<Message>) -> Self {
        member.view()
    }
}

/// Green pill with a play glyph, the (ellipsized) game name and the port.
fn game_tag<'a, Message: 'a>(game: &str, port: Option<u16>) -> Element<'a, Message> {
    let mut label = ellipsize(game, GAME_TAG_MAX_CHARS);
    if let Some(port) = port {
        label = format!("{label} :{port}");
    }
    let label = iced::widget::text(label)
        .size(TEXT_CAPTION)
        .wrapping(iced::widget::text::Wrapping::None);

    container(
        row![Icon::Play.view(9.0, color::SUCCESS), label]
            .spacing(4)
            .align_y(Alignment::Center),
    )
    .padding(Padding::from([2.0, 8.0]))
    .clip(true)
    .style(|_theme| shapes::tinted(color::SUCCESS, 10.0))
    .into()
}

pub(crate) fn row_style(selected: bool, status: button::Status) -> button::Style {
    let background = match (selected, status) {
        (true, _) => Some(color::SELECT),
        (false, button::Status::Hovered) => Some(color::HOVER),
        (false, button::Status::Pressed) => Some(color::ACTIVE),
        (false, _) => None,
    };

    button::Style {
        background: background.map(Background::Color),
        text_color: color::TEXT,
        border: Border {
            radius: RADIUS.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}
