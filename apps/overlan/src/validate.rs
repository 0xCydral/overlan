//! Input validation. Pure functions, no I/O.
//!
//! The service validates everything again; these checks only give instant
//! feedback and keep obviously wrong input from being sent.

use overlan_ipc::Hosting;

use crate::i18n::Key;

/// Longest display name, in characters.
pub(crate) const MAX_NAME_CHARS: usize = 32;
/// Longest hosted game name, in characters.
pub(crate) const MAX_GAME_CHARS: usize = 40;
/// Longest chat message, in characters.
pub(crate) const MAX_CHAT_CHARS: usize = 1000;
/// Prefix of every invite code.
const CODE_PREFIX: &str = "OVL1-";

/// Cuts `input` to at most `max` characters and drops control characters.
/// Applied while typing, so over-long input can never be entered.
pub(crate) fn limit(input: &str, max: usize) -> String {
    input.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// A trimmed, non-empty display name or label of at most
/// [`MAX_NAME_CHARS`] characters.
pub(crate) fn display_name(input: &str) -> Result<String, Key> {
    let name = input.trim();
    if name.is_empty() {
        Err(Key::ErrNameEmpty)
    } else if name.chars().count() > MAX_NAME_CHARS {
        Err(Key::ErrNameTooLong)
    } else {
        Ok(name.to_owned())
    }
}

/// Longest network name, in bytes (the protocol limit).
const MAX_NETWORK_NAME_BYTES: usize = 32;

/// [`limit`] for a network name, whose limit is in bytes: whole characters
/// only.
pub(crate) fn limit_network_name(input: &str) -> String {
    let mut name = limit(input, MAX_NETWORK_NAME_BYTES);
    while name.len() > MAX_NETWORK_NAME_BYTES {
        name.pop();
    }
    name
}

/// A trimmed network name: not blank, at most 32 bytes, no control
/// characters.
pub(crate) fn network_name(input: &str) -> Result<String, Key> {
    let name = input.trim();
    if name.is_empty() || name.len() > MAX_NETWORK_NAME_BYTES || name.chars().any(char::is_control) {
        return Err(Key::NetworkNameRule);
    }
    Ok(name.to_owned())
}

/// A normalized invite code: surrounding and embedded whitespace (chat apps
/// love to wrap long codes) removed, and the `OVL1-` prefix present.
pub(crate) fn invite_code(input: &str) -> Result<String, Key> {
    let code: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if code.is_empty() {
        return Err(Key::ErrCodeEmpty);
    }
    let has_prefix = code
        .get(..CODE_PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(CODE_PREFIX));
    let well_formed =
        code.len() > CODE_PREFIX.len() && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if has_prefix && well_formed {
        Ok(code)
    } else {
        Err(Key::ErrCodeFormat)
    }
}

/// The game and optional port typed in the hosting form.
pub(crate) fn hosting(game: &str, port: &str) -> Result<Hosting, Key> {
    let game = game.trim();
    if game.is_empty() {
        return Err(Key::ErrGameEmpty);
    }
    if game.chars().count() > MAX_GAME_CHARS {
        return Err(Key::ErrGameTooLong);
    }
    let port = port.trim();
    let port = if port.is_empty() {
        None
    } else {
        match port.parse::<u16>() {
            Ok(value) if value > 0 => Some(value),
            _ => return Err(Key::ErrPortInvalid),
        }
    };
    Ok(Hosting {
        game: game.to_owned(),
        port,
    })
}

/// Keeps only ASCII digits, at most five of them, while typing a port.
pub(crate) fn port_digits(input: &str) -> String {
    input.chars().filter(char::is_ascii_digit).take(5).collect()
}

/// The text to send for a chat draft, or `None` when there is nothing to send.
pub(crate) fn chat_text(input: &str) -> Option<String> {
    let text = input.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_cuts_and_strips_control_characters() {
        assert_eq!(limit("abcdef", 3), "abc");
        assert_eq!(limit("a\tb\nc", 10), "abc");
        assert_eq!(limit("\u{e1}\u{e9}\u{ed}", 2), "\u{e1}\u{e9}");
    }

    #[test]
    fn display_name_is_trimmed_and_bounded() {
        assert_eq!(display_name("  Ana  "), Ok("Ana".to_owned()));
        assert_eq!(display_name("   "), Err(Key::ErrNameEmpty));
        assert_eq!(
            display_name(&"x".repeat(MAX_NAME_CHARS)),
            Ok("x".repeat(MAX_NAME_CHARS))
        );
        assert_eq!(
            display_name(&"x".repeat(MAX_NAME_CHARS + 1)),
            Err(Key::ErrNameTooLong)
        );
        // Counted in characters, not bytes.
        assert!(display_name(&"\u{f1}".repeat(MAX_NAME_CHARS)).is_ok());
    }

    #[test]
    fn invite_code_is_normalized() {
        assert_eq!(invite_code("OVL1-ABC123"), Ok("OVL1-ABC123".to_owned()));
        assert_eq!(invite_code("  ovl1-abc\n123 "), Ok("ovl1-abc123".to_owned()));
    }

    #[test]
    fn invite_code_rejects_foreign_input() {
        assert_eq!(invite_code(""), Err(Key::ErrCodeEmpty));
        assert_eq!(invite_code(" \n "), Err(Key::ErrCodeEmpty));
        assert_eq!(invite_code("OVL1-"), Err(Key::ErrCodeFormat));
        assert_eq!(invite_code("LJ1-ABCDEF"), Err(Key::ErrCodeFormat));
        assert_eq!(invite_code("OVL1-AB$CD"), Err(Key::ErrCodeFormat));
        assert_eq!(
            invite_code("\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}"),
            Err(Key::ErrCodeFormat)
        );
    }

    #[test]
    fn hosting_parses_game_and_port() {
        assert_eq!(
            hosting(" Hytale ", "5520"),
            Ok(Hosting {
                game: "Hytale".into(),
                port: Some(5520)
            })
        );
        assert_eq!(
            hosting("Minecraft", ""),
            Ok(Hosting {
                game: "Minecraft".into(),
                port: None
            })
        );
        assert_eq!(hosting("", "25565"), Err(Key::ErrGameEmpty));
        assert_eq!(hosting(&"g".repeat(41), ""), Err(Key::ErrGameTooLong));
        assert_eq!(hosting("Game", "0"), Err(Key::ErrPortInvalid));
        assert_eq!(hosting("Game", "65536"), Err(Key::ErrPortInvalid));
        assert_eq!(hosting("Game", "65535").map(|h| h.port), Ok(Some(65535)));
    }

    #[test]
    fn port_input_keeps_digits_only() {
        assert_eq!(port_digits("55a2-0"), "5520");
        assert_eq!(port_digits("1234567"), "12345");
    }

    #[test]
    fn chat_text_ignores_blank_drafts() {
        assert_eq!(chat_text("  hi  "), Some("hi".to_owned()));
        assert_eq!(chat_text(" \n "), None);
    }
}
