//! First-run screen: join a network with an invite code.

use iced::widget::{column, container, row, space, text};
use iced::{Alignment, Element, Length};
use overlan_ipc::{FailureCode, RequestKind};
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_SM, SPACE_XS};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::button::{Size, Variant, button};
use overlan_ui::widget::input::field;
use overlan_ui::widget::notice::{Kind, notice};
use overlan_ui::widget::segmented::segmented;
use overlan_ui::widget::text::{body, caption, muted, secondary};
use overlan_ui::widget::toggle::toggle;

use super::{Ctx, centered};
use crate::action::{Action, Purpose};
use crate::i18n::{Key, Lang};
use crate::validate;

/// What the user typed on the join form.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    code: String,
    name: String,
    as_owner: bool,
    /// Why the last attempt failed, as reported by the service.
    failure: Option<FailureCode>,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Code(String),
    Name(String),
    Owner(bool),
    Submit,
    Language(Lang),
}

impl State {
    /// A fresh form, with the name pre-filled from the operating system user.
    pub(crate) fn new() -> Self {
        let user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_default();
        Self {
            name: validate::limit(user.trim(), validate::MAX_NAME_CHARS),
            ..Self::default()
        }
    }

    /// Records the service's reason for refusing to join.
    pub(crate) fn join_failed(&mut self, code: FailureCode) {
        self.failure = Some(code);
    }

    /// Forgets the pasted code (it is single-use) after a successful join.
    pub(crate) fn joined(&mut self) {
        self.code.clear();
        self.as_owner = false;
        self.failure = None;
    }

    pub(crate) fn update(&mut self, msg: Msg) -> Option<Action> {
        match msg {
            Msg::Code(code) => {
                // Codes are pasted; keep them as typed but cap the length.
                self.code = code.chars().take(2048).collect();
                self.failure = None;
                None
            }
            Msg::Name(name) => {
                self.name = validate::limit(&name, validate::MAX_NAME_CHARS);
                None
            }
            Msg::Owner(on) => {
                self.as_owner = on;
                None
            }
            Msg::Language(lang) => Some(Action::SetLanguage(lang)),
            Msg::Submit => self.request().map(|command| Action::Send(command, Purpose::Join)),
        }
    }

    /// The join request, when the form is valid.
    fn request(&self) -> Option<RequestKind> {
        Some(RequestKind::Join {
            code: validate::invite_code(&self.code).ok()?,
            name: validate::display_name(&self.name).ok()?,
            as_owner: self.as_owner,
        })
    }
}

/// The join form. `joining` is true while the service works on the request.
pub(crate) fn view<'a>(state: &'a State, ctx: &Ctx<'_>, joining: bool) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let can_edit = !joining;

    let code_error = (!state.code.trim().is_empty())
        .then(|| validate::invite_code(&state.code).err())
        .flatten();
    let name_error =
        (!state.code.trim().is_empty() && state.name.trim().is_empty()).then_some(Key::ErrNameEmpty);

    let code = field(lang.t(Key::OnboardCodePlaceholder), &state.code)
        .on_input_maybe(can_edit.then_some(Msg::Code))
        .on_submit_maybe(can_edit.then_some(Msg::Submit))
        .font(font::MONO);
    let name = field(lang.t(Key::OnboardNamePlaceholder), &state.name)
        .on_input_maybe(can_edit.then_some(Msg::Name))
        .on_submit_maybe(can_edit.then_some(Msg::Submit));

    let owner = row![
        toggle(state.as_owner, Msg::Owner),
        body(lang.t(Key::OnboardOwnerToggle)).size(overlan_ui::theme::metrics::TEXT_SMALL),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);

    let mut owner_block = column![owner].spacing(SPACE_XS);
    if state.as_owner {
        owner_block = owner_block.push(caption(lang.t(Key::OnboardOwnerHint)));
    }

    let mut form = column![
        column![
            body(lang.t(Key::OnboardTitle)).size(20).font(font::SEMIBOLD),
            secondary(lang.t(Key::OnboardLead)),
        ]
        .spacing(SPACE_SM),
        labelled(
            lang.t(Key::OnboardCodeLabel),
            code.into(),
            lang.t(Key::OnboardCodeHint),
            code_error.map(|key| lang.t(key)),
        ),
        labelled(
            lang.t(Key::OnboardNameLabel),
            name.into(),
            lang.t(Key::OnboardNameHint),
            name_error.map(|key| lang.t(key)),
        ),
        owner_block,
    ]
    .spacing(SPACE_LG);

    if let Some(code) = state.failure {
        form = form.push(notice(
            Kind::Danger,
            lang.t(Key::ProblemTitle),
            lang.failure(code),
        ));
    }

    let join_label = if joining {
        Key::OnboardJoining
    } else {
        Key::OnboardJoin
    };
    let submit = button(lang.t(join_label))
        .variant(Variant::Primary)
        .size(Size::Block)
        .loading_maybe(joining.then_some(ctx.seconds))
        .on_press_maybe((state.request().is_some() && can_edit).then_some(Msg::Submit));
    form = form.push(submit);

    let language = segmented(
        Lang::ALL.map(|lang| (lang.native_name(), lang)),
        &lang,
        Msg::Language,
    );
    let footer = row![muted(lang.t(Key::LanguageLabel)), space::horizontal(), language]
        .align_y(Alignment::Center)
        .width(Length::Fill);

    let mark = container(text("O").size(15).font(font::SEMIBOLD).color(color::TEXT))
        .width(32)
        .height(32)
        .center(32)
        .style(|_theme| overlan_ui::style::container::filled(color::ACTIVE, 8.0));
    centered(
        column![
            mark,
            container(form)
                .padding(28)
                .width(Length::Fill)
                .style(overlan_ui::style::container::main_panel),
            container(footer).padding([0.0, 4.0]),
        ]
        .spacing(SPACE_LG)
        .align_x(Alignment::Center),
    )
}

/// A labelled field with its help text, replaced by `error` when there is one.
fn labelled<'a>(label: &str, input: Element<'a, Msg>, info: &str, error: Option<&str>) -> Element<'a, Msg> {
    let hint = match error {
        Some(text) => caption(text.to_owned()).color(color::DANGER_TEXT),
        None => caption(info.to_owned()),
    };
    column![
        body(label.to_owned()).font(font::SEMIBOLD).size(12.5),
        input,
        hint
    ]
    .spacing(SPACE_XS + 1.0)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(code: &str, name: &str) -> State {
        State {
            code: code.into(),
            name: name.into(),
            ..State::default()
        }
    }

    #[test]
    fn submit_needs_a_valid_code_and_name() {
        assert_eq!(filled("", "Ana").request(), None);
        assert_eq!(filled("OVL1-ABC", "").request(), None);
        assert_eq!(filled("nonsense", "Ana").request(), None);
        assert_eq!(
            filled("OVL1-ABC", " Ana ").request(),
            Some(RequestKind::Join {
                code: "OVL1-ABC".into(),
                name: "Ana".into(),
                as_owner: false,
            })
        );
    }

    #[test]
    fn owner_toggle_is_sent_as_ownership_claim() {
        let mut state = filled("OVL1-ABC", "Ana");
        state.update(Msg::Owner(true));
        assert!(matches!(
            state.request(),
            Some(RequestKind::Join { as_owner: true, .. })
        ));
    }

    #[test]
    fn submit_emits_a_join_action_only_when_valid() {
        let mut state = filled("OVL1-ABC", "Ana");
        assert!(matches!(
            state.update(Msg::Submit),
            Some(Action::Send(RequestKind::Join { .. }, Purpose::Join))
        ));
        let mut empty = State::default();
        assert_eq!(empty.update(Msg::Submit), None);
    }

    #[test]
    fn typing_clears_the_previous_failure_and_limits_the_name() {
        let mut state = State::default();
        state.join_failed(FailureCode::CodeRejected);
        state.update(Msg::Code("OVL1-X".into()));
        assert_eq!(state.failure, None);

        state.update(Msg::Name("n".repeat(100)));
        assert_eq!(state.name.chars().count(), validate::MAX_NAME_CHARS);
    }

    #[test]
    fn joining_forgets_the_single_use_code() {
        let mut state = filled("OVL1-ABC", "Ana");
        state.as_owner = true;
        state.joined();
        assert_eq!(state.code, "");
        assert!(!state.as_owner);
        assert_eq!(state.name, "Ana");
    }
}
