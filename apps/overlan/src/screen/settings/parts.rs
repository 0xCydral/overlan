//! What every section of the settings is made of: groups of lines at the
//! left, and what the inspector says about the chosen one.

use std::path::Path;

use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length};
use overlan_ipc::Snapshot;
use overlan_ui::icon::Icon;
use overlan_ui::theme::metrics::{Metrics, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL};
use overlan_ui::widget::button::{Button, button};
use overlan_ui::widget::cover::icon_tile;
use overlan_ui::widget::list::{Row, fitted_row, rows};
use overlan_ui::widget::plane::card;
use overlan_ui::widget::say;
use overlan_ui::widget::segmented::choices;

use super::{Item, Msg, State};
use crate::i18n::{Key, Lang};
use crate::play::catalog::Console;
use crate::play::settings::PlaySettings;
use crate::prefs::Prefs;
use crate::screen::{Ctx, play};

/// Lists narrower than this put the control of a line under its text.
const BESIDE_FROM: f32 = 920.0;
/// Size of the tile at the head of the inspector.
const TILE: f32 = 44.0;

/// Everything a section reads.
#[derive(Clone, Copy)]
pub(super) struct Page<'a, 'c> {
    pub(super) state: &'a State,
    pub(super) ctx: &'c Ctx<'c>,
    pub(super) snapshot: &'a Snapshot,
    pub(super) play: &'a play::State,
    pub(super) game: &'a PlaySettings,
    pub(super) prefs: &'a Prefs,
}

impl<'c> Page<'_, 'c> {
    pub(super) fn lang(&self) -> Lang {
        self.ctx.lang
    }

    pub(super) fn m(&self) -> &'c Metrics {
        &self.ctx.frame.m
    }

    /// The controls sit under the texts and take their whole width.
    pub(super) fn stacked(&self) -> bool {
        self.ctx.frame.list < BESIDE_FROM
    }

    /// Width of the list of sections.
    pub(super) fn nav_width(&self) -> f32 {
        if self.stacked() { 148.0 } else { 196.0 }
    }

    /// Space between the list of sections and the open one.
    pub(super) fn nav_gap(&self) -> f32 {
        if self.stacked() { SPACE_LG } else { SPACE_XL }
    }

    /// Width of the cards of the section.
    pub(super) fn width(&self) -> f32 {
        self.ctx.frame.list - self.m().pad * 2.0 - self.nav_width() - self.nav_gap()
    }

    /// A button at the size of this window.
    pub(super) fn button(&self, label: Key) -> Button<Msg> {
        button(self.lang().t(label)).metrics(self.m())
    }

    /// The cover of a game of `console`, or of any game.
    pub(super) fn art(&self, console: Option<Console>) -> Option<&Path> {
        self.play
            .games
            .iter()
            .filter(|game| console.is_none_or(|console| game.console == console))
            .find_map(|game| self.play.covers.get(&game.path))
            .map(|cover| cover.art.as_path())
    }
}

/// A line of a group: what it is, what it does and its control.
pub(super) struct Line<'a> {
    item: Item,
    title: String,
    mark: Option<Element<'a, Msg>>,
    note: Option<Element<'a, Msg>>,
    control: Option<Element<'a, Msg>>,
    keep: bool,
    slim: bool,
    under: bool,
}

impl<'a> Line<'a> {
    pub(super) fn new(item: Item, title: impl Into<String>) -> Self {
        Self {
            item,
            title: title.into(),
            mark: None,
            note: None,
            control: None,
            keep: false,
            slim: false,
            under: false,
        }
    }

    /// The second line, in plain words.
    pub(super) fn note(self, m: &Metrics, note: impl Into<String>) -> Self {
        self.detail(
            say::small(m, note.into())
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
        )
    }

    /// The second line, as any element.
    pub(super) fn detail(mut self, detail: impl Into<Element<'a, Msg>>) -> Self {
        self.note = Some(detail.into());
        self
    }

    /// Something before the title.
    pub(super) fn mark(mut self, mark: impl Into<Element<'a, Msg>>) -> Self {
        self.mark = Some(mark.into());
        self
    }

    pub(super) fn control(mut self, control: impl Into<Element<'a, Msg>>) -> Self {
        self.control = Some(control.into());
        self
    }

    /// Keeps the control beside the text in a narrow list too.
    pub(super) fn keep(mut self) -> Self {
        self.keep = true;
        self
    }

    /// A lower line, for long lists.
    pub(super) fn slim(mut self) -> Self {
        self.slim = true;
        self.keep()
    }

    /// Puts the control under the text, at the right end, when `under`.
    pub(super) fn under(mut self, under: bool) -> Self {
        self.under = under;
        self
    }

    fn view(self, page: &Page<'a, '_>) -> Row<'a, Msg> {
        let m = page.m();
        let texts = column![
            say::strong(m, self.title)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .width(Length::Fill)
        ]
        .push(self.note)
        .width(Length::Fill);
        let head = row![]
            .push(self.mark)
            .push(texts)
            .spacing(SPACE_LG)
            .align_y(Alignment::Center);
        let content: Element<'a, Msg> = match self.control {
            None => head.into(),
            Some(control) if self.under => column![head, container(control).align_right(Length::Fill)]
                .spacing(6)
                .into(),
            Some(control) if page.stacked() && !self.keep => column![head, control].spacing(10).into(),
            Some(control) => head.push(control).into(),
        };
        let (padding, least) = match (self.slim, *m == Metrics::LARGE) {
            (true, true) => (9.0, 60.0),
            (true, false) => (9.0, 52.0),
            (false, _) => (14.0, 68.0),
        };
        fitted_row(content, [padding, SPACE_LG], least)
            .selected(page.state.item() == self.item)
            .on_press(Msg::Choose(self.item))
    }
}

/// A card of lines under an optional title and explanation.
pub(super) fn group<'a>(
    page: &Page<'a, '_>,
    title: Option<Key>,
    text: Option<Key>,
    lines: Vec<Line<'a>>,
) -> Element<'a, Msg> {
    let list = rows(lines.into_iter().map(|line| line.view(page)).collect());
    column![]
        .push(title.map(|title| heading(page, title, text)))
        .push(card(list))
        .spacing(SPACE_MD)
        .into()
}

/// A title with what it is about under it.
pub(super) fn heading<'a>(page: &Page<'a, '_>, title: Key, text: Option<Key>) -> Element<'a, Msg> {
    column![say::lead(page.m(), page.lang().t(title))]
        .push(text.map(|text| {
            say::quiet(page.m(), page.lang().t(text)).wrapping(iced::widget::text::Wrapping::WordOrGlyph)
        }))
        .spacing(2)
        .into()
}

/// A few choices side by side, across the whole line in a narrow list.
pub(super) fn segments<'a, Value: PartialEq>(
    page: &Page<'a, '_>,
    options: impl IntoIterator<Item = (String, Value)>,
    current: &Value,
    on_select: impl Fn(Value) -> Msg,
) -> Element<'a, Msg> {
    choices(page.m(), options, current, page.stacked(), on_select)
}

/// A field with its button.
pub(super) fn with_button<'a>(
    page: &Page<'a, '_>,
    field: iced::widget::TextInput<'a, Msg>,
    button: Button<Msg>,
) -> Element<'a, Msg> {
    let width = if page.stacked() {
        Length::Fill
    } else {
        Length::Fixed(200.0)
    };
    row![field.width(width), button.view()]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center)
        .into()
}

/// What the inspector shows about an [`Item`].
pub(super) struct Detail<'a> {
    pub(super) mark: Element<'a, Msg>,
    pub(super) title: String,
    /// The line under the title.
    pub(super) line: String,
    pub(super) body: Vec<Element<'a, Msg>>,
}

impl<'a> Detail<'a> {
    pub(super) fn new(
        icon: Icon,
        title: impl Into<String>,
        line: impl Into<String>,
        body: Vec<Element<'a, Msg>>,
    ) -> Self {
        Self {
            mark: icon_tile(icon, TILE),
            title: title.into(),
            line: line.into(),
            body,
        }
    }
}

/// A card that says something and offers what to do about it.
pub(super) fn action_card<'a>(
    page: &Page<'a, '_>,
    title: impl Into<String>,
    text: impl Into<String>,
    action: Option<Button<Msg>>,
) -> Element<'a, Msg> {
    let m = page.m();
    let texts = column![
        say::lead(m, title.into()),
        say::quiet(m, text.into()).wrapping(iced::widget::text::Wrapping::WordOrGlyph),
    ]
    .spacing(4);
    card(
        container(column![texts].push(action.map(Button::view)).spacing(SPACE_MD))
            .padding(m.pad.min(20.0))
            .width(Length::Fill),
    )
    .into()
}
