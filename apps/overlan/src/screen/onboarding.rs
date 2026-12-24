//! First-run screen: join a network with an invite code.

use iced::widget::{TextInput, column, container, row, space};
use iced::{Alignment, Element, Length, Padding};
use overlan_ipc::{FailureCode, RequestKind};
use overlan_ui::style::input as input_style;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{
    Metrics, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XM, SPACE_XS, TEXT_DISPLAY,
};
use overlan_ui::widget::button::{Size, Variant, button};
use overlan_ui::widget::input::field;
use overlan_ui::widget::notice::{Kind, notice};
use overlan_ui::widget::plane::{Material, plane};
use overlan_ui::widget::say;
use overlan_ui::widget::segmented::segmented;
use overlan_ui::widget::toggle::toggle;

use super::Ctx;
use super::shell::{SOLO_WIDTH, solo, wrapped};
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
    let m = &ctx.frame.m;
    let short = ctx.frame.short();
    let can_edit = !joining;

    let typed = !state.code.trim().is_empty();
    let code_error = typed.then(|| validate::invite_code(&state.code).err()).flatten();
    let name_error = (typed && state.name.trim().is_empty()).then_some(Key::ErrNameEmpty);

    // 38 px high, 34 in a short window.
    let padding = [if short { 8.0 } else { 10.0 }, SPACE_MD];
    let code = field(lang.t(Key::OnboardCodePlaceholder), &state.code)
        .on_input_maybe(can_edit.then_some(Msg::Code))
        .on_submit_maybe(can_edit.then_some(Msg::Submit))
        .size(m.body)
        .padding(padding);
    let name = field(lang.t(Key::OnboardNamePlaceholder), &state.name)
        .on_input_maybe(can_edit.then_some(Msg::Name))
        .on_submit_maybe(can_edit.then_some(Msg::Submit))
        .size(m.body)
        .padding(padding);

    let owner = column![wrapped(say::plain(m, lang.t(Key::OnboardOwnerToggle)))].push(
        state
            .as_owner
            .then(|| wrapped(say::small(m, lang.t(Key::OnboardOwnerHint)))),
    );
    let title = column![
        say::title(m, lang.t(Key::OnboardTitle)).size(TEXT_DISPLAY),
        wrapped(say::quiet(m, lang.t(Key::OnboardLead))),
    ]
    .spacing(if short { 2.0 } else { SPACE_SM });

    let mut form = column![
        title,
        labelled(
            m,
            lang.t(Key::OnboardCodeLabel),
            code,
            lang.t(Key::OnboardCodeHint),
            code_error.map(|key| lang.t(key)),
        ),
        labelled(
            m,
            lang.t(Key::OnboardNameLabel),
            name,
            lang.t(Key::OnboardNameHint),
            name_error.map(|key| lang.t(key)),
        ),
        row![toggle(state.as_owner, Msg::Owner), owner].spacing(SPACE_MD),
    ]
    .spacing(if short { 13.0 } else { SPACE_XM });

    if let Some(code) = state.failure {
        form = form.push(notice(
            Kind::Danger,
            lang.t(Key::ProblemTitle),
            lang.failure(code),
        ));
    }

    let (join_label, variant) = if joining {
        (Key::OnboardJoining, Variant::Secondary)
    } else {
        (Key::OnboardJoin, Variant::Primary)
    };
    let submit = button(lang.t(join_label))
        .variant(variant)
        .size(Size::Block)
        .metrics(m)
        .loading_maybe(joining.then_some(ctx.seconds))
        .on_press_maybe((state.request().is_some() && can_edit).then_some(Msg::Submit));
    form = form.push(submit);

    let (logo, inside, outside, gap) = if short {
        (
            32.0,
            Padding::from([18.0, SPACE_XL]).bottom(SPACE_XM),
            Padding::from([SPACE_SM, SPACE_LG]).bottom(SPACE_MD),
            SPACE_MD,
        )
    } else {
        (
            44.0,
            Padding::new(28.0),
            Padding::from([SPACE_XM, SPACE_LG]),
            SPACE_XM,
        )
    };
    let panel = plane(
        Material::Panel,
        container(form).padding(inside).width(Length::Fill),
    );
    let page = column![
        overlan_ui::brand::logo(logo),
        panel,
        container(languages(ctx)).padding([0.0, SPACE_XS]),
    ]
    .spacing(gap)
    .align_x(Alignment::Center);
    solo(ctx, SOLO_WIDTH, container(page).padding(outside))
}

/// The choice of language, under the form.
fn languages<'a>(ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let language = segmented(
        Lang::ALL.map(|lang| (lang.native_name(), lang)),
        &lang,
        Msg::Language,
    );
    row![
        say::quiet(m, lang.t(Key::LanguageLabel)),
        space::horizontal(),
        language
    ]
    .align_y(Alignment::Center)
    .into()
}

/// A labelled field with its help text, replaced by `error` when there is one.
fn labelled<'a>(
    m: &Metrics,
    label: &'static str,
    input: TextInput<'a, Msg>,
    info: &'static str,
    error: Option<&'static str>,
) -> Element<'a, Msg> {
    let (input, hint) = match error {
        Some(error) => (
            input.style(input_style::invalid),
            say::small(m, error).color(color::DANGER_TEXT),
        ),
        None => (input, say::small(m, info)),
    };
    column![say::strong(m, label), input, wrapped(hint)]
        .spacing(6)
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
