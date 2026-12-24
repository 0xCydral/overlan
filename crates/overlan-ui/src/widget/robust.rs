//! The custom widgets in rooms they should never be given: none at all,
//! one pixel, an unbounded one. They may look odd there, but must not panic
//! or report a size that is not a number.
#![allow(clippy::expect_used)]

use std::borrow::Cow;
use std::path::Path;

use iced::advanced::layout::{Layout, Limits, Node};
use iced::advanced::renderer::{Headless, Style};
use iced::advanced::widget::Tree;
use iced::advanced::{Shell, clipboard, mouse};
use iced::{Element, Event, Pixels, Point, Rectangle, Size, Theme};

use super::kit::{Tone, chip, count_badge};
use super::list::{columns, fitted_row, list_row, rows};
use super::menu::{Entry, menu};
use super::path_map::{Reached, Way, path_map};
use super::plane::{card, plane, vacant, well};
use super::radio::{Choice, radios};
use super::route::{End, Middle, RouteMap, Standby, ping_scale, route_map};
use super::segmented::{choices, segmented};
use super::truncate::truncate;
use super::{dropdown::dropdown, hug, say, stacked};
use crate::icon::Icon;
use crate::theme::metrics::Metrics;
use crate::theme::{self, font};

type Ui<'a> = Element<'a, u8>;

const ROOMS: [(f32, f32); 7] = [
    (0.0, 0.0),
    (1.0, 1.0),
    (30.0, 12.0),
    (200.0, 90.0),
    (900.0, 620.0),
    (2560.0, 1440.0),
    (f32::INFINITY, 620.0),
];

fn reached(count: u32) -> Vec<Reached> {
    (0..count)
        .map(|n| Reached {
            name: format!("Member {n}"),
            way: [Way::Direct, Way::Shortcut, Way::Server][n as usize % 3],
            route: "Direct".to_owned(),
            ping: (n % 4 != 0).then_some(n * 7),
        })
        .collect()
}

fn route(standby: bool, waiting: bool) -> RouteMap {
    let end = |name: &str| End {
        name: name.to_owned(),
        caption: "10.77.0.2".to_owned(),
    };
    RouteMap {
        me: end("Jean Maximiliano Alejandro de la Fuente"),
        them: end("\u{c9}lite"),
        middle: if waiting {
            Middle::Waiting("Waiting".to_owned())
        } else {
            Middle::Tag(Icon::Route, "Direct".to_owned())
        },
        standby: standby.then(|| Standby {
            icon: Icon::Server,
            title: "Server".to_owned(),
            caption: "Standby, 38 ms".to_owned(),
            legs: [Some("12 ms".to_owned()), None],
        }),
        ping: Some(18),
    }
}

/// Every custom widget, in a few states.
fn widgets<'a>() -> Vec<(&'static str, Ui<'a>)> {
    let mut all = text_and_lists();
    all.extend(planes_and_drawings());
    all.extend(controls());
    all
}

const LONG: &str = "Maximiliano Alejandro de la Fuente y Etcheverry";

fn text_and_lists<'a>() -> Vec<(&'static str, Ui<'a>)> {
    let (m, long) = (Metrics::REGULAR, LONG);
    vec![
        (
            "hug over",
            hug::hug(say::plain(&m, "above"), say::plain(&m, "below"), 6.0, 300.0),
        ),
        (
            "hug beside",
            hug::beside(truncate(long), say::plain(&m, "mark"), 6.0),
        ),
        (
            "stacked",
            stacked::stacked(say::plain(&m, "above"), say::plain(&m, "below"), 6.0, 220.0),
        ),
        ("truncate", truncate(long).font(font::SEMIBOLD).into()),
        ("truncate fill", truncate(long).width(iced::Length::Fill).into()),
        ("truncate empty", truncate("").into()),
        (
            "dropdown",
            dropdown(
                &m,
                Some("Order"),
                vec!["Most players", "A to Z"],
                Some("A to Z"),
                |_| 0,
            ),
        ),
        (
            "dropdown none",
            dropdown::<&str, u8>(&m, None, Vec::new(), None, |_| 0),
        ),
        (
            "rows",
            rows(vec![
                list_row(say::plain(&m, "one"))
                    .selected(true)
                    .on_press(1)
                    .actions(say::plain(&m, "x")),
                list_row(say::plain(&m, long)).on_press(2),
                fitted_row(say::plain(&m, long), 12.0, 40.0).on_press(3),
            ]),
        ),
        ("rows none", rows(Vec::<super::list::Row<'_, u8>>::new())),
        (
            "columns",
            columns(
                &m,
                8.0,
                vec![("Name".to_owned(), iced::Length::Fill, iced::Alignment::Start)],
            ),
        ),
    ]
}

fn planes_and_drawings<'a>() -> Vec<(&'static str, Ui<'a>)> {
    let (m, long) = (Metrics::REGULAR, LONG);
    vec![
        ("card", card(say::plain(&m, long)).into()),
        ("well", well(say::plain(&m, long)).into()),
        ("vacant", vacant(say::plain(&m, long)).into()),
        (
            "ambient",
            plane(super::plane::Material::Panel, say::plain(&m, long))
                .ambient(theme::color::AMBIENT)
                .into(),
        ),
        ("route", route_map(&m, route(false, false), false)),
        ("route standby", route_map(&m, route(true, false), false)),
        ("route compact", route_map(&m, route(true, true), true)),
        ("path none", path_map(&m, ("Jean", "This PC"), Vec::new(), 700.0)),
        ("path one", path_map(&m, ("Jean", "This PC"), reached(1), 0.0)),
        (
            "path many",
            path_map(&m, ("Jean", "This PC"), reached(300), 700.0),
        ),
        (
            "path compact",
            path_map(&m, ("Jean", "This PC"), reached(5), 300.0),
        ),
        (
            "ping scale",
            ping_scale(
                &m,
                u32::MAX,
                vec![0, 90, u32::MAX],
                [
                    ("a".to_owned(), "b".to_owned()),
                    ("c".to_owned(), "d".to_owned()),
                    ("e".to_owned(), "f".to_owned()),
                ],
                false,
            ),
        ),
    ]
}

fn controls<'a>() -> Vec<(&'static str, Ui<'a>)> {
    let (m, long) = (Metrics::REGULAR, LONG);
    let entries = vec![
        Entry::item(Icon::Copy, "Copy", 1),
        Entry::Separator,
        Entry::switch(Icon::Route, "Effects", true, 2).shortcut("Ctrl+E"),
        Entry::Item {
            icon: Icon::Trash,
            label: "Gone".to_owned(),
            shortcut: None,
            on_press: None,
            danger: true,
            switch: None,
        },
    ];
    vec![
        (
            "radios",
            radios(
                &m,
                [
                    Choice {
                        label: "One".to_owned(),
                        note: long.to_owned(),
                        value: 1_u8,
                    },
                    Choice {
                        label: "Two".to_owned(),
                        note: String::new(),
                        value: 2,
                    },
                ],
                &1,
                |value| value,
            ),
        ),
        (
            "segmented",
            segmented([("Espa\u{f1}ol", 1_u8), ("English", 2)], &1, |value| value),
        ),
        (
            "choices",
            choices(
                &m,
                [("Uno".to_owned(), 1_u8), ("Dos".to_owned(), 2)],
                &1,
                true,
                |value| value,
            ),
        ),
        ("menu", menu(entries)),
        ("chip", chip(&m, Tone::Accent, long, true)),
        ("badge", count_badge(120).expect("a badge")),
    ]
}

fn finite(node: &Node, name: &str, room: (f32, f32)) {
    let Size { width, height } = node.size();
    let unbounded = room.0.is_infinite();
    assert!(
        !width.is_nan() && !height.is_nan() && (unbounded || width.is_finite()) && height.is_finite(),
        "{name} in {room:?}: {width} x {height}"
    );
    for child in node.children() {
        finite(child, name, room);
    }
}

#[test]
fn no_widget_panics_or_loses_its_size_in_a_strange_room() {
    let mut renderer = futures::executor::block_on(<iced::Renderer as Headless>::new(
        font::BODY,
        Pixels(16.0),
        Some("tiny-skia"),
    ))
    .expect("the software renderer is always there");
    let mut fonts = iced::advanced::graphics::text::font_system()
        .write()
        .expect("the font system is not poisoned");
    for file in font::FILES {
        fonts.load_font(Cow::Borrowed(file));
    }
    drop(fonts);
    let theme = theme::overlan();
    let style = Style {
        text_color: theme::color::TEXT,
    };
    for (name, mut element) in widgets() {
        // A canvas cannot draw without a width, and none is ever given one.
        let canvas = name.starts_with("route") || name.starts_with("path") || name.starts_with("ping");
        for room in ROOMS.into_iter().filter(|room| !(canvas && room.0.is_infinite())) {
            let mut tree = Tree::new(&element);
            let limits = Limits::new(Size::ZERO, Size::new(room.0, room.1));
            let node = element.as_widget_mut().layout(&mut tree, &renderer, &limits);
            finite(&node, name, room);

            let viewport = Rectangle::with_size(if room.0.is_infinite() {
                Size::new(900.0, room.1)
            } else {
                Size::new(room.0, room.1)
            });
            let place = Layout::new(&node);
            let at = Point::new(1.0, 1.0);
            let mut sent = Vec::new();
            let mut shell = Shell::new(&mut sent);
            for event in [
                Event::Mouse(mouse::Event::CursorMoved { position: at }),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
                Event::Window(iced::window::Event::RedrawRequested(std::time::Instant::now())),
            ] {
                element.as_widget_mut().update(
                    &mut tree,
                    &event,
                    place,
                    mouse::Cursor::Available(at),
                    &renderer,
                    &mut clipboard::Null,
                    &mut shell,
                    &viewport,
                );
            }
            element.as_widget().draw(
                &tree,
                &mut renderer,
                &theme,
                &style,
                place,
                mouse::Cursor::Available(at),
                &viewport,
            );
            let _ = element.as_widget().mouse_interaction(
                &tree,
                place,
                mouse::Cursor::Available(at),
                &viewport,
                &renderer,
            );
        }
    }
    let _: Option<&Path> = None;
    let _: Theme = theme;
}
