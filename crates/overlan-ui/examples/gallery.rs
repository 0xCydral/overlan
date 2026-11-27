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
use overlan_ui::theme::{self, color, font};
use overlan_ui::widget::badge::badge;
use overlan_ui::widget::button::{Size as ButtonSize, Variant, button, icon_button, link};
use overlan_ui::widget::copy::{code_box, copy_chip};
use overlan_ui::widget::input;
use overlan_ui::widget::member::member_row;
use overlan_ui::widget::modal::{confirm, dialog, modal};
use overlan_ui::widget::notice::{self, notice};
use overlan_ui::widget::power::{self, power_button};
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::section::{key_value, key_value_mono, list_title, section_header};
use overlan_ui::widget::segmented::segmented;
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::spinner::spinner;
use overlan_ui::widget::status::{Dot, status_dot};
use overlan_ui::widget::tag::{Tone, tag};
use overlan_ui::widget::text::{body, caption, muted, secondary};
use overlan_ui::widget::toast::{self, toast, toast_layer};
use overlan_ui::widget::toggle::{toggle, toggle_disabled};
use overlan_ui::widget::toolbar::toolbar_button;
use overlan_ui::widget::tooltip::{Position, tip};

/// How long a toast stays on screen, in seconds.
const TOAST_SECONDS: f32 = 2.5;

fn main() -> iced::Result {
    iced::application(Gallery::new, Gallery::update, Gallery::view)
        .title("Overlan UI gallery")
        .theme(Gallery::theme)
        .subscription(Gallery::subscription)
        .window_size(Size::new(420.0, 900.0))
        .run()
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
    CyclePower,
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
    power: power::State,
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
            selected: 1,
            power: power::State::Off,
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
            Message::CyclePower => {
                self.power = match self.power {
                    power::State::Off => power::State::Connecting,
                    power::State::Connecting => power::State::On,
                    power::State::On => power::State::Off,
                };
            }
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
            self.status(t),
            self.members(),
            self.sections(),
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
            ("surface", color::SURFACE),
            ("raised", color::RAISED),
            ("hover", color::HOVER),
            ("active", color::ACTIVE),
            ("select", color::SELECT),
            ("border", color::BORDER),
            ("border-strong", color::BORDER_STRONG),
            ("text", color::TEXT),
            ("text-2", color::TEXT_2),
            ("muted", color::MUTED),
            ("accent", color::ACCENT),
            ("accent-hover", color::ACCENT_HOVER),
            ("accent-soft", color::ACCENT_SOFT),
            ("success", color::SUCCESS),
            ("warn", color::WARN),
            ("danger", color::DANGER),
            ("danger-text", color::DANGER_TEXT),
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
                body("Body text, 13px regular").into(),
                overlan_ui::widget::text::strong("Strong text, 13px semibold").into(),
                secondary("Secondary text, 13px").into(),
                muted("Muted small text, 12px").into(),
                caption("Caption, 11.5px").into(),
                overlan_ui::widget::text::mono("10.8.0.2   fd00::2a:1", 12.0, color::TEXT).into(),
            ],
        )
    }

    fn buttons(&self, t: f32) -> Element<'_, Message> {
        let variants = [
            ("Primary", Variant::Primary),
            ("Secondary", Variant::Secondary),
            ("Ghost", Variant::Ghost),
            ("Danger", Variant::Danger),
            ("Solid", Variant::DangerSolid),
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
            button("Removing").variant(Variant::DangerSolid).loading(t),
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

    fn status(&self, t: f32) -> Element<'_, Message> {
        let dots = row![
            status_dot(Dot::Good),
            caption("good"),
            status_dot(Dot::Mid),
            caption("mid"),
            status_dot(Dot::Bad),
            caption("bad"),
            status_dot(Dot::Connecting),
            caption("connecting"),
            status_dot(Dot::Offline),
            caption("offline"),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let power = row![
            labelled_power("off", power::State::Off, t),
            labelled_power("connecting", power::State::Connecting, t),
            labelled_power("on (hover)", power::State::On, t),
            column![
                power_button(self.power, t, Message::CyclePower),
                caption("click to cycle"),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        ]
        .spacing(18)
        .align_y(Alignment::Start);

        let tags = row![
            tag("Neutral", Tone::Neutral),
            tag("Accent", Tone::Accent),
            tag("Success", Tone::Success),
            tag("Warn", Tone::Warn),
            tag("Danger", Tone::Danger),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let copy = column![
            copy_chip("10.88.0.2", "Copy address", Message::Noop),
            code_box("OVL1-7QJ3M0X9VBKD2T8WZR4HC6NPEFYGA51S-7QJ3M0X9VBKD2T8WZR4HC6NPEFYGA51S"),
        ]
        .spacing(8);

        section(
            "Status dot, tags and power button",
            [dots.into(), tags.into(), power.into(), copy.into()],
        )
    }

    fn members(&self) -> Element<'_, Message> {
        let rows: [Element<'_, Message>; 6] = [
            member_row("Jean")
                .you("you")
                .ip("10.8.0.1")
                .ping(0)
                .selected(self.selected == 0)
                .on_press(Message::SelectMember(0))
                .into(),
            member_row("Alice")
                .ip("10.8.0.2")
                .ping(34)
                .path("Direct", "Connected peer to peer", Tone::Accent)
                .game("Minecraft")
                .port(25565)
                .selected(self.selected == 1)
                .on_press(Message::SelectMember(1))
                .into(),
            member_row("Bob")
                .ip("10.8.0.3")
                .ping(112)
                .path("Relay", "Routed through the server", Tone::Neutral)
                .selected(self.selected == 2)
                .on_press(Message::SelectMember(2))
                .into(),
            member_row("Carla with a very long display name that cannot possibly fit")
                .ip("10.8.0.4")
                .ping(210)
                .game("Counter-Strike 2 Global Offensive")
                .selected(self.selected == 3)
                .on_press(Message::SelectMember(3))
                .into(),
            member_row("Dani")
                .ip("10.8.0.5")
                .status(Dot::Connecting)
                .selected(self.selected == 4)
                .on_press(Message::SelectMember(4))
                .into(),
            member_row("Eli")
                .ip("10.8.0.6")
                .note("seen 2 h ago")
                .selected(self.selected == 5)
                .on_press(Message::SelectMember(5))
                .into(),
        ];

        section(
            "Member rows",
            [list_title("Online", 4), column(rows).spacing(2).into()],
        )
    }

    fn sections(&self) -> Element<'_, Message> {
        section(
            "Section header, list title, key-value",
            [
                section_header("Network", None),
                section_header(
                    "Members",
                    Some(
                        button("Invite")
                            .size(ButtonSize::Small)
                            .icon(Icon::Users)
                            .on_press(Message::Noop)
                            .into(),
                    ),
                ),
                section_header("Details", Some(link("Copy all", Message::Noop))),
                key_value("Network", "Friday night"),
                key_value_mono("Virtual IP", "10.8.0.1/24"),
                key_value("Latency", "34 ms"),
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
        ]
        .spacing(8);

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
            spinner(18.0, color::ACCENT, t),
            spinner(24.0, color::WARN, t),
        ]
        .spacing(14)
        .align_y(Alignment::Center);

        let badges = row![badge(1), badge(12), badge(99), badge(240)]
            .spacing(10)
            .align_y(Alignment::Center);

        let toolbar = row![
            toolbar_button(Icon::Users, "Members", true, None, Message::Noop),
            toolbar_button(Icon::Chat, "Chat", false, Some(3), Message::Noop),
            toolbar_button(Icon::Shield, "Security", false, None, Message::Noop),
            toolbar_button(Icon::Gear, "Settings", false, Some(120), Message::Noop),
        ]
        .spacing(4);

        section(
            "Tooltip, skeleton, spinner, badge, toolbar",
            [
                tips.into(),
                skeletons.into(),
                spinners.into(),
                badges.into(),
                container(toolbar)
                    .padding(6)
                    .width(Length::Fill)
                    .style(shapes::panel)
                    .into(),
            ],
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

fn labelled_power(label: &str, state: power::State, t: f32) -> Element<'_, Message> {
    column![power_button(state, t, Message::Noop), caption(label)]
        .spacing(6)
        .align_x(Alignment::Center)
        .into()
}

/// A titled gallery section.
fn section<'a>(
    title: &'a str,
    content: impl IntoIterator<Item = Element<'a, Message>>,
) -> Element<'a, Message> {
    column![section_header(title, None), column(content).spacing(10)]
        .spacing(10)
        .into()
}
