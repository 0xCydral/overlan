//! The language of the app.

use iced::Element;
use overlan_ui::icon::Icon;
use overlan_ui::widget::field::select;
use overlan_ui::widget::radio::{Choice, radios};

use super::parts::{Detail, Line, Page, group};
use super::{Item, Msg};
use crate::i18n::{Key, Lang};

/// A labelled language, for the drop-down.
#[derive(Debug, Clone, PartialEq)]
struct LangChoice(Lang);

impl std::fmt::Display for LangChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.native_name())
    }
}

pub(super) fn groups<'a>(page: &Page<'a, '_>) -> Vec<Element<'a, Msg>> {
    let lang = page.lang();
    let languages: Vec<LangChoice> = Lang::ALL.into_iter().map(LangChoice).collect();
    let choose = select(languages, Some(LangChoice(lang)), |choice: LangChoice| {
        Msg::Language(choice.0)
    });
    vec![group(
        page,
        None,
        None,
        vec![
            Line::new(Item::Language, lang.t(Key::LanguageLabel))
                .note(page.m(), lang.t(Key::LanguageHelp))
                .control(choose)
                .keep(),
        ],
    )]
}

pub(super) fn detail<'a>(page: &Page<'a, '_>) -> Detail<'a> {
    let lang = page.lang();
    let languages = Lang::ALL.map(|value| Choice {
        label: value.native_name().to_owned(),
        note: String::new(),
        value,
    });
    Detail::new(
        Icon::Globe,
        lang.t(Key::LanguageLabel),
        lang.native_name(),
        vec![radios(page.m(), languages, &lang, Msg::Language)],
    )
}
