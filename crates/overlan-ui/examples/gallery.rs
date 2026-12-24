//! Visual reference of every `overlan-ui` component in all of its states.
//!
//! Run with `cargo run -p overlan-ui --example gallery`.

// Section builders are methods for symmetry with the stateful ones.
#![allow(clippy::unused_self)]

use std::time::Instant;

use iced::widget::text_editor::{Action, Content};
use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length, Size, Subscription, Theme};

use overlan_ui::anim::{self, Clock};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::Metrics;
use overlan_ui::theme::{self, color, font};
use overlan_ui::widget::avatar::{Presence, avatar};
use overlan_ui::widget::button::{Size as ButtonSize, Variant, button, icon_button, link};
use overlan_ui::widget::cover::{cover, icon_tile, letter_tile};
use overlan_ui::widget::input;
use overlan_ui::widget::keycap::kbd;
use overlan_ui::widget::kit::{Tone, chip, chip_dot, count_badge};
use overlan_ui::widget::list::{blank, columns, list_row, rows};
use overlan_ui::widget::menu::{Entry, menu};
use overlan_ui::widget::modal::{confirm, dialog, modal};
use overlan_ui::widget::notice::{self, notice};
use overlan_ui::widget::ping::{ping, quantity};
use overlan_ui::widget::plane::{Material, card, plane, vacant, well};
use overlan_ui::widget::property::{fact, facts};
use overlan_ui::widget::route::{End, Middle, RouteMap, Standby, ping_scale, pips, route_map, route_mark};
use overlan_ui::widget::say;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::section::{empty, heading as section_heading, rule};
use overlan_ui::widget::segmented::segmented;
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::spinner::spinner;
use overlan_ui::widget::text::{body, caption, muted, secondary};
use overlan_ui::widget::toast::{self, toast, toast_layer};
use overlan_ui::widget::toggle::{toggle, toggle_disabled};
use overlan_ui::widget::tooltip::{Position, explain, tip};
use overlan_ui::widget::truncate::truncate;

/// The sizes the gallery is drawn with.
const M: Metrics = Metrics::REGULAR;

/// How long a toast stays on screen, in seconds.
const TOAST_SECONDS: f32 = 2.5;

fn main() -> iced::Result {
    let mut gallery = iced::application(Gallery::new, Gallery::update, Gallery::view)
        .default_font(font::BODY)
        .antialiasing(true)
        .title("Overlan UI gallery")
        .theme(Gallery::theme)
        .subscription(Gallery::subscription)
        .window_size(Size::new(760.0, 1000.0));
    for file in font::FILES {
        gallery = gallery.font(file);
    }
    gallery.run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Language {
    Spanish,
    English,
}

#[derive(Debug, Clone)]
enum Message {
    Frame(Instant),
    Noop,
    ToggleA(bool),
    ToggleB(bool),
    Language(Language),
    Name(String),
    Edit(Action),
    SelectMember(usize),
    OpenDialog(bool),
    ShowToast(toast::Kind),
}

struct Gallery {
    clock: Clock,
    toggle_a: bool,
    toggle_b: bool,
    language: Language,
    name: String,
    notes: Content,
    selected: usize,
    dialog_open: bool,
    toast: Option<(toast::Kind, f32)>,
}

impl Gallery {
    fn new() -> Self {
        Self {
            clock: Clock::new(),
            toggle_a: true,
            toggle_b: false,
            language: Language::English,
            name: String::new(),
            notes: Content::new(),
            selected: 0,
            dialog_open: false,
            toast: None,
        }
    }

    fn theme(&self) -> Theme {
        theme::overlan()
    }

    fn subscription(&self) -> Subscription<Message> {
        anim::frames().map(Message::Frame)
    }

    fn update(&mut self, message: Message) {
        match message {
            Message::Frame(now) => self.clock.tick(now),
            Message::Noop => {}
            Message::ToggleA(on) => self.toggle_a = on,
            Message::ToggleB(on) => self.toggle_b = on,
            Message::Language(language) => self.language = language,
            Message::Name(name) => self.name = name,
            Message::Edit(action) => self.notes.perform(action),
            Message::SelectMember(index) => self.selected = index,
            Message::OpenDialog(open) => self.dialog_open = open,
            Message::ShowToast(kind) => self.toast = Some((kind, self.clock.seconds() + TOAST_SECONDS)),
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let t = self.clock.seconds();

        let page = column![
            heading("Overlan UI", "Design system gallery"),
            self.colors(),
            self.typography(),
            self.buttons(t),
            self.inputs(),
            self.controls(),
            self.planes(),
            self.people(),
            self.table(),
            self.numbers(),
            self.routes(),
            self.facts(),
            self.notices(),
            self.overlays(),
            self.misc(t),
            self.icons(),
        ]
        .spacing(28)
        .padding(16)
        .width(Length::Fill);

        let base = container(scroll(page).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(shapes::window);

        let toast = self
            .toast
            .filter(|(_, expires)| t < *expires)
            .map(|(kind, _)| toast(kind, "Address copied to clipboard"));
        let base = toast_layer(base, toast);

        let dialog = self.dialog_open.then(|| {
            confirm(
                "Leave network?",
                "You will be disconnected from every member and your friends will stop seeing you online.",
                "Cancel",
                "Leave",
                true,
                Message::OpenDialog(false),
                Message::OpenDialog(false),
            )
        });

        modal(base, dialog, Some(Message::OpenDialog(false)))
    }

    fn colors(&self) -> Element<'_, Message> {
        let swatches = [
            ("bg", color::BG),
            ("panel", color::PANEL),
            ("surface", color::SURFACE),
            ("raised", color::RAISED),
            ("hover", color::HOVER),
            ("active", color::ACTIVE),
            ("select", color::SELECT),
            ("border", color::BORDER),
            ("border-strong", color::BORDER_STRONG),
            ("text", color::TEXT),
            ("text-soft", color::TEXT_SOFT),
            ("text-2", color::TEXT_2),
            ("muted", color::MUTED),
            ("primary", color::PRIMARY),
            ("accent", color::ACCENT),
            ("accent-text", color::ACCENT_TEXT),
            ("success", color::SUCCESS),
            ("warn", color::WARN),
            ("danger", color::DANGER),
        ];

        let tiles = swatches.map(|(name, fill)| {
            column![
                container("")
                    .width(Length::Fixed(56.0))
                    .height(Length::Fixed(32.0))
                    .style(move |_| container::Style {
                        background: Some(fill.into()),
                        border: iced::Border {
                            color: color::BORDER_STRONG,
                            width: 1.0,
                            radius: 5.0.into(),
                        },
                        ..container::Style::default()
                    }),
                caption(name),
            ]
            .spacing(4)
            .into()
        });

        section(
            "Colors",
            [row(tiles).spacing(10).wrap().vertical_spacing(10).into()],
        )
    }

    fn typography(&self) -> Element<'_, Message> {
        section(
            "Typography",
            [
                say::title(&M, "Title of a page").into(),
                say::lead(&M, "Lead: the title of a section").into(),
                say::strong(&M, "Strong: a name, a value").into(),
                say::plain(&M, "Plain: something to read").into(),
                say::quiet(&M, "Quiet: an explanation").into(),
                say::small(&M, "Small: a second line").into(),
                row![
                    secondary("body.rs roles for fixed sizes:"),
                    body("body"),
                    caption("caption")
                ]
                .spacing(8)
                .into(),
                container(truncate(
                    "One line that ends in an ellipsis where its room ends, measured and not guessed",
                ))
                .max_width(300)
                .into(),
            ],
        )
    }

    #[allow(clippy::too_many_lines)]
    fn buttons(&self, t: f32) -> Element<'_, Message> {
        let variants = [
            ("Primary", Variant::Primary),
            ("Secondary", Variant::Secondary),
            ("Ghost", Variant::Ghost),
            ("Danger", Variant::Danger),
        ];

        let enabled =
            row(variants
                .map(|(label, variant)| button(label).variant(variant).on_press(Message::Noop).into()))
            .spacing(8)
            .wrap()
            .vertical_spacing(8);

        let disabled = row(variants.map(|(label, variant)| button(label).variant(variant).into()))
            .spacing(8)
            .wrap()
            .vertical_spacing(8);

        let loading = row![
            button("Connecting").variant(Variant::Primary).loading(t),
            button("Saving").loading(t),
            button("Removing").variant(Variant::Danger).loading(t),
        ]
        .spacing(8);

        let sizes = row![
            button("Normal").on_press(Message::Noop),
            button("Small").size(ButtonSize::Small).on_press(Message::Noop),
            button("Small primary")
                .size(ButtonSize::Small)
                .variant(Variant::Primary)
                .icon(Icon::Copy)
                .on_press(Message::Noop),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let folded = row![
            button("Announce a game")
                .icon(Icon::Megaphone)
                .on_press(Message::Noop),
            button("Announce a game")
                .icon(Icon::Megaphone)
                .folded(true)
                .on_press(Message::Noop),
            button("On a large screen")
                .metrics(&Metrics::LARGE)
                .on_press(Message::Noop),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let icons = row![
            icon_button(Icon::Gear).on_press(Message::Noop),
            icon_button(Icon::Copy).on_press(Message::Noop),
            icon_button(Icon::Refresh).on_press(Message::Noop),
            icon_button(Icon::Close).on_press(Message::Noop),
            icon_button(Icon::Help),
            icon_button(Icon::Send)
                .variant(Variant::Secondary)
                .on_press(Message::Noop),
            icon_button(Icon::Power)
                .variant(Variant::Primary)
                .on_press(Message::Noop),
        ]
        .spacing(8);

        let with_icons = row![
            button("Create network")
                .variant(Variant::Primary)
                .icon(Icon::Server)
                .on_press(Message::Noop),
            button("Download").icon(Icon::Download).on_press(Message::Noop),
            button("Leave")
                .variant(Variant::Danger)
                .icon(Icon::Back)
                .on_press(Message::Noop),
        ]
        .spacing(8)
        .wrap()
        .vertical_spacing(8);

        section(
            "Buttons",
            [
                caption("Enabled").into(),
                enabled.into(),
                caption("Disabled (neutral grey)").into(),
                disabled.into(),
                caption("Loading").into(),
                loading.into(),
                caption("Sizes").into(),
                sizes.into(),
                caption("With icon").into(),
                with_icons.into(),
                caption("Folded where there is no room, larger on a large screen").into(),
                folded.into(),
                caption("Icon only").into(),
                icons.into(),
                caption("Block").into(),
                button("Connect")
                    .variant(Variant::Primary)
                    .size(ButtonSize::Block)
                    .icon(Icon::Power)
                    .on_press(Message::Noop)
                    .into(),
                button("Disconnect")
                    .variant(Variant::Danger)
                    .size(ButtonSize::Block)
                    .on_press(Message::Noop)
                    .into(),
                button("Unavailable").size(ButtonSize::Block).into(),
            ],
        )
    }

    fn inputs(&self) -> Element<'_, Message> {
        section(
            "Inputs",
            [
                input::field("Display name", &self.name)
                    .on_input(Message::Name)
                    .into(),
                input::field("Disabled", "Read only value").into(),
                input::area(&self.notes, "Describe the problem...")
                    .on_action(Message::Edit)
                    .into(),
            ],
        )
    }

    fn controls(&self) -> Element<'_, Message> {
        let toggles = row![
            toggle(self.toggle_a, Message::ToggleA),
            toggle(self.toggle_b, Message::ToggleB),
            toggle_disabled(true),
            toggle_disabled(false),
        ]
        .spacing(14)
        .align_y(Alignment::Center);

        let labelled = row![
            body("Start with the system"),
            space::horizontal(),
            toggle(self.toggle_a, Message::ToggleA)
        ]
        .align_y(Alignment::Center);

        section(
            "Toggle and segmented control",
            [
                toggles.into(),
                labelled.into(),
                segmented(
                    [
                        ("Espa\u{f1}ol", Language::Spanish),
                        ("English", Language::English),
                    ],
                    &self.language,
                    Message::Language,
                ),
            ],
        )
    }

    fn planes(&self) -> Element<'_, Message> {
        let on = |label: &'static str| container(caption(label)).padding(14).width(Length::Fill);
        let inside = column![
            row![
                card(on("card")),
                well(on("well")),
                vacant(on("vacant")),
                plane(Material::Block, on("block")),
            ]
            .spacing(10),
            plane(Material::Tinted(color::ACCENT), on("tinted")),
            plane(Material::Bar, on("bar")),
        ]
        .spacing(10);
        section(
            "Planes: a sheet, a raised panel on it, and what lies on both",
            [plane(
                Material::Sheet,
                container(
                    column![
                        caption("sheet"),
                        plane(Material::Panel, container(inside).padding(14)),
                        rule(),
                    ]
                    .spacing(12),
                )
                .padding(14),
            )
            .into()],
        )
    }

    fn people(&self) -> Element<'_, Message> {
        let faces = row![
            avatar("Ana", 52.0, Presence::Online),
            avatar("Bruno", 36.0, true),
            avatar("Carla", 32.0, Presence::Plain),
            avatar("Diego", 32.0, false),
            avatar("Elena", 28.0, true),
            avatar("\u{1f3ae}", 28.0, true),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        let tiles = row![
            letter_tile("VD", 32.0),
            icon_tile(Icon::Power, 44.0),
            cover(None, 36.0, 28.0),
            kbd("Ctrl K"),
        ]
        .push(count_badge(3))
        .push(count_badge(240))
        .spacing(12)
        .align_y(Alignment::Center);
        let chips = row![
            chip(&M, Tone::Neutral, "Standby", false),
            chip(&M, Tone::Success, "Open", true),
            chip(&M, Tone::Accent, "In use", true),
            chip(&M, Tone::Warn, "Connecting", true),
            chip(&M, Tone::Danger, "Not responding", true),
            chip_dot(Tone::Success),
        ]
        .spacing(8);
        section(
            "Faces, tiles, keycaps, counts and chips",
            [faces.into(), tiles.into(), chips.into()],
        )
    }

    fn table(&self) -> Element<'_, Message> {
        const PING: f32 = 104.0;
        let names = columns(
            &M,
            16.0,
            vec![
                ("Name".to_owned(), Length::Fill, Alignment::Start),
                ("Ping".to_owned(), Length::Fixed(PING), Alignment::End),
                (String::new(), Length::Fixed(80.0), Alignment::Start),
            ],
        );
        let people = [
            ("Ana", Some(12)),
            (
                "Bruno with a name far too long for the room it has in this table",
                Some(47),
            ),
            ("Carla", None),
        ];
        let list = people
            .into_iter()
            .enumerate()
            .map(|(index, (name, ms))| {
                let quick = row![
                    tip(
                        icon_button(Icon::AtSign)
                            .size(ButtonSize::Small)
                            .on_press(Message::Noop),
                        "Mention",
                        Position::Top
                    ),
                    icon_button(Icon::Copy)
                        .size(ButtonSize::Small)
                        .on_press(Message::Noop),
                ]
                .spacing(2);
                list_row(
                    row![
                        avatar(name, 32.0, ms.is_some()),
                        truncate(name).font(font::SEMIBOLD).width(Length::Fill),
                        container(ms.map_or_else(|| blank(0), |ms| ping(&M, ms, 44.0))).align_right(PING),
                        blank(80),
                    ]
                    .spacing(16)
                    .align_y(Alignment::Center),
                )
                .selected(self.selected == index)
                .actions(quick)
                .room_for_actions(true)
                .on_press(Message::SelectMember(index))
            })
            .collect();
        section(
            "Table: columns, rows to choose, quick actions on hover",
            [names, rows(list)],
        )
    }

    fn numbers(&self) -> Element<'_, Message> {
        let figures = row![
            quantity("12", "ms", M.figure, color::TEXT),
            quantity("18", "ms", M.lead, color::TEXT),
            quantity("24", "ms", M.body, color::TEXT),
            ping(&M, 40, 52.0),
            pips(4, 8),
        ]
        .spacing(20)
        .align_y(Alignment::End);
        section("Numbers with a unit, the ping meter and seats", [figures.into()])
    }

    fn routes(&self) -> Element<'_, Message> {
        let end = |name: &str, caption: &str| End {
            name: name.to_owned(),
            caption: caption.to_owned(),
        };
        let map = |middle: Middle, standby: Option<Standby>| RouteMap {
            ping: Some(18),
            me: end("Jean", "This PC"),
            them: end("Ana", "10.77.0.10"),
            middle,
            standby,
        };
        let server = Standby {
            icon: Icon::Server,
            title: "Through the server".to_owned(),
            caption: "Standby, 42 ms".to_owned(),
            legs: [Some("18 ms".to_owned()), Some("24 ms".to_owned())],
        };
        let bands = [
            ("Great for playing", "Under 70 ms"),
            ("Playable, some delay", "70 to 150 ms"),
            ("Noticeable lag", "Over 150 ms"),
        ]
        .map(|(name, range)| (name.to_owned(), range.to_owned()));
        section(
            "How two PCs connect, and the scale of pings",
            [
                route_map(
                    &M,
                    map(Middle::Tag(Icon::Route, "Direct".to_owned()), Some(server)),
                    false,
                ),
                route_map(
                    &M,
                    map(Middle::Stop(Icon::Server, "Server".to_owned()), None),
                    false,
                ),
                route_map(
                    &M,
                    map(Middle::Waiting("Measuring\u{2026}".to_owned()), None),
                    true,
                ),
                ping_scale(&M, 12, vec![19, 26, 40, 47, 54], bands, false),
                row![route_mark(Icon::Route, true), route_mark(Icon::Server, false)]
                    .spacing(8)
                    .into(),
            ],
        )
    }

    fn facts(&self) -> Element<'_, Message> {
        let list = vec![
            fact(&M, "Direct route", "Open", ""),
            fact(&M, "Their router", "Normal", ""),
            fact(&M, "Their version", "0.23.3", ""),
        ];
        section(
            "Section title, facts and the empty state",
            [
                section_heading(
                    &M,
                    "Technical details",
                    Some("2 routes".to_owned()),
                    Some(link("Copy all", Message::Noop)),
                ),
                card(facts(&M, list, 2, 16.0)).into(),
                card(empty(
                    &M,
                    Icon::Power,
                    "You are offline",
                    "Press Connect to join the network.",
                    Some(
                        button("Connect")
                            .variant(Variant::Primary)
                            .on_press(Message::Noop)
                            .into(),
                    ),
                ))
                .into(),
            ],
        )
    }

    fn notices(&self) -> Element<'_, Message> {
        section(
            "Notices",
            [
                notice(
                    notice::Kind::Info,
                    "Service not running",
                    "The Overlan background service is stopped, so the virtual network cannot start. \
                     It needs administrator rights to create the network adapter.",
                )
                .action(link("Install service", Message::Noop))
                .into(),
                notice(
                    notice::Kind::Success,
                    "Connected",
                    "You are online in Friday night with 3 other members.",
                )
                .into(),
                notice(
                    notice::Kind::Warn,
                    "Relay in use",
                    "A direct connection could not be established, so traffic goes through the relay.",
                )
                .action(
                    button("Retry")
                        .size(ButtonSize::Small)
                        .icon(Icon::Refresh)
                        .on_press(Message::Noop),
                )
                .into(),
                notice(
                    notice::Kind::Danger,
                    "Connection lost",
                    "supercalifragilisticexpialidocious_unbroken_error_identifier_that_must_wrap_instead_of_overflowing",
                )
                .into(),
            ],
        )
    }

    fn overlays(&self) -> Element<'_, Message> {
        let toasts = column![
            toast(toast::Kind::Ok, "Network created"),
            toast(
                toast::Kind::Err,
                "Could not reach the server, check your connection"
            ),
            toast(toast::Kind::Info, "New version available"),
        ]
        .spacing(8);

        let triggers = row![
            button("Show toast").on_press(Message::ShowToast(toast::Kind::Ok)),
            button("Open dialog").on_press(Message::OpenDialog(true)),
        ]
        .spacing(8);

        let static_dialog = dialog(
            "Rename network",
            input::field("Network name", "Friday night").on_input(Message::Name),
            vec![
                button("Cancel").on_press(Message::Noop).into(),
                button("Save")
                    .variant(Variant::Primary)
                    .on_press(Message::Noop)
                    .into(),
            ],
        );

        section(
            "Toast and dialog",
            [
                toasts.into(),
                triggers.into(),
                caption("Dialog (inline preview)").into(),
                static_dialog,
            ],
        )
    }

    fn misc(&self, t: f32) -> Element<'_, Message> {
        let tips = row![
            tip(
                icon_button(Icon::Copy).on_press(Message::Noop),
                "Copy address",
                Position::Bottom
            ),
            tip(
                icon_button(Icon::Gear).on_press(Message::Noop),
                "Settings",
                Position::Bottom
            ),
            tip(
                icon_button(Icon::Help).on_press(Message::Noop),
                "Help",
                Position::Bottom
            ),
            explain(
                icon_button(Icon::Info).on_press(Message::Noop),
                "Route",
                "How your data reaches this person.\n+ **Direct**: from PC to PC, the fastest.",
                Position::Bottom
            ),
        ]
        .spacing(8);

        let entries = menu(vec![
            Entry::item(Icon::Copy, "Copy IP", Message::Noop),
            Entry::item(Icon::Info, "View details", Message::Noop),
            Entry::Separator,
            Entry::danger(Icon::UserMinus, "Remove from the network", Message::Noop),
        ]);

        let skeletons = column![
            row![
                skeleton(Length::Fixed(8.0), Length::Fixed(8.0), t),
                column![
                    skeleton(Length::Fixed(120.0), Length::Fixed(12.0), t),
                    skeleton(Length::Fixed(80.0), Length::Fixed(10.0), t),
                ]
                .spacing(6),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            skeleton(Length::Fill, Length::Fixed(40.0), t),
        ]
        .spacing(10);

        let spinners = row![
            spinner(14.0, color::TEXT_2, t),
            spinner(18.0, color::ACCENT_TEXT, t),
            spinner(24.0, color::WARN, t),
        ]
        .spacing(14)
        .align_y(Alignment::Center);

        section(
            "Tooltips, a menu, skeleton and spinner",
            [tips.into(), skeletons.into(), spinners.into(), entries],
        )
    }

    fn icons(&self) -> Element<'_, Message> {
        let tiles = Icon::ALL.map(|icon| {
            column![icon.view(20.0, color::TEXT), caption(icon.name())]
                .spacing(6)
                .width(Length::Fixed(88.0))
                .align_x(Alignment::Center)
                .into()
        });

        section(
            "Icons",
            [row(tiles).spacing(4).wrap().vertical_spacing(12).into()],
        )
    }
}

fn heading<'a>(title: &'a str, subtitle: &'a str) -> Element<'a, Message> {
    column![
        iced::widget::text(title)
            .size(20)
            .font(font::SEMIBOLD)
            .color(color::TEXT),
        muted(subtitle),
    ]
    .spacing(2)
    .into()
}

/// A titled gallery section.
fn section<'a>(
    title: &'a str,
    content: impl IntoIterator<Item = Element<'a, Message>>,
) -> Element<'a, Message> {
    column![
        section_heading(&M, title, None, None),
        column(content).spacing(10)
    ]
    .spacing(10)
    .into()
}
