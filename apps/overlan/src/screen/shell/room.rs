//! The bar along the bottom of the sheet while a game of this app runs: the
//! game, who is in it, the seats taken and how to close it.

use std::path::Path;

use iced::widget::{button as iced_button, column, container, row};
use iced::{Alignment, Color, Element, Length, Padding};
use overlan_ui::icon::Icon;
use overlan_ui::style::button as button_style;
use overlan_ui::theme::metrics::{RADIUS, SPACE_MD};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::button::button;
use overlan_ui::widget::cover::cover;
use overlan_ui::widget::plane::{Material, plane};
use overlan_ui::widget::route::pips;
use overlan_ui::widget::say;
use overlan_ui::widget::truncate::truncate;

use crate::app::Message;
use crate::i18n::{Key, Lang};
use crate::screen::Ctx;

/// Height of the bar.
const HEIGHT: f32 = 60.0;

/// The game running from this app.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Room<'a> {
    /// Its title.
    pub(crate) title: &'a str,
    /// Its cover, when there is one.
    pub(crate) art: Option<&'a Path>,
    /// The color of the cover.
    pub(crate) tint: Option<Color>,
    /// Friends can join it.
    pub(crate) hosting: bool,
    /// Who is in it, the host included.
    pub(crate) players: &'a [overlan_lobby::Member],
    /// The most players it takes, when known.
    pub(crate) seats: Option<u8>,
}

impl Room<'_> {
    /// `member` plays in it.
    pub(crate) fn has(&self, member: &overlan_ipc::Member) -> bool {
        self.hosting && member.online && self.players.iter().any(|player| player.name == member.name)
    }

    /// "4 of 8", or how many there are when the seats are not known.
    pub(crate) fn count(&self, lang: Lang) -> String {
        let n = self.players.len().to_string();
        match self.seats {
            Some(seats) => lang.tf(Key::SeatsTaken, &[("n", &n), ("max", &seats.to_string())]),
            None if self.players.len() == 1 => lang.t(Key::PlayersOne).to_owned(),
            None => lang.tf(Key::PlayersExact, &[("n", &n)]),
        }
    }
}

/// The name of someone in a room, or their number when they gave none.
pub(crate) fn player_name(lang: Lang, player: &overlan_lobby::Member) -> String {
    let name = player.name.trim();
    if name.is_empty() {
        lang.tf(Key::PlayerNumber, &[("n", &player.player.to_string())])
    } else {
        name.to_owned()
    }
}

/// Who is in the room, in one line. The host uses the desktop app, so this
/// is where they see their guests (Overlan Play's own list is not on
/// screen).
fn who(lang: Lang, room: &Room<'_>) -> String {
    if !room.hosting {
        return lang.t(Key::PlayChoiceSoloText).to_owned();
    }
    if room.players.is_empty() {
        return lang.t(Key::RoomOpening).to_owned();
    }
    let names: Vec<String> = room
        .players
        .iter()
        .map(|player| {
            let name = player_name(lang, player);
            // A friend watching the host's screen: a helper on this PC plays.
            if player.screen {
                lang.tf(Key::PlayerOnScreen, &[("name", &name)])
            } else {
                name
            }
        })
        .collect();
    lang.tf(Key::HostingPlayers, &[("players", &names.join(", "))])
}

/// The bar. Pressing the game shows its room in the inspector.
pub(crate) fn bar<'a>(ctx: &Ctx<'_>, room: Room<'a>) -> Element<'a, Message> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let texts = column![
        truncate(lang.tf(Key::PlayingNow, &[("game", room.title)]))
            .size(m.body)
            .font(font::BOLD),
        truncate(who(lang, &room))
            .size(m.small)
            .line(18.0)
            .color(color::TEXT_2),
    ];
    let game = container(
        row![cover(room.art, 40.0, 38.0), texts.width(Length::Fill)]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
    )
    .height(Length::Fill)
    .align_y(Alignment::Center);
    let open = iced_button(game)
        .width(Length::Fill)
        .height(48)
        .padding(Padding::from([0.0, SPACE_MD]).left(6.0))
        .style(|_theme, status| button_style::row(false, RADIUS, status))
        .on_press_maybe(room.hosting.then_some(Message::ShowRoom));

    let mut line = row![open].spacing(14).align_y(Alignment::Center);
    if room.hosting && !room.players.is_empty() {
        if let Some(seats) = room.seats.filter(|_| !ctx.frame.narrow) {
            line = line.push(pips(room.players.len(), usize::from(seats)));
        }
        line = line.push(say::plain(m, room.count(lang)));
    }
    line = line.push(
        button(lang.t(Key::PlayClose))
            .icon(Icon::Close)
            .metrics(m)
            .on_press(Message::StopGame),
    );
    plane(
        Material::Bar,
        container(line)
            .height(HEIGHT)
            .width(Length::Fill)
            .padding(Padding::from([0.0, 14.0]).left(8.0))
            .align_y(Alignment::Center),
    )
    .tint(room.tint)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(number: u8, name: &str, screen: bool) -> overlan_lobby::Member {
        overlan_lobby::Member {
            player: number,
            name: name.into(),
            screen,
        }
    }

    #[test]
    fn the_bar_names_everyone_and_who_watches_the_screen() {
        let players = [
            player(1, "Jean", false),
            player(2, " ", false),
            player(3, "Ana", true),
        ];
        let mut room = Room {
            title: "Mario Kart 64",
            tint: None,
            art: None,
            hosting: true,
            players: &players,
            seats: Some(4),
        };
        assert_eq!(who(Lang::En, &room), "In this game: Jean, Player 2, Ana (screen)");
        assert_eq!(room.count(Lang::En), "3 of 4");
        room.seats = None;
        assert_eq!(room.count(Lang::En), "3 players");
    }
}
