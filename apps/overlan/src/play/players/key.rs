//! The name a game is looked up by.
//!
//! Dump names follow the No-Intro and Redump habits: "Contra (USA)",
//! "Legend of Zelda, The - A Link to the Past (USA) (Rev 1)". The same game
//! also shows up as "The Legend of Zelda - A Link to the Past.sfc". Both
//! reduce to the same key: tags dropped, accents folded, only lowercase
//! letters and digits kept, and the article "the" left out wherever it sits.
//!
//! This file has no dependencies on purpose: the table generator
//! (`tools/overlan-players`) includes it, so the table and the app can never
//! disagree about a key.

/// The key of a game's name, or `None` when nothing is left of it.
pub(crate) fn key(name: &str) -> Option<String> {
    let mut key = String::with_capacity(name.len());
    let mut word = String::new();
    let mut depth = 0usize;
    let finish = |word: &mut String, key: &mut String| {
        if word != "the" {
            key.push_str(word);
        }
        word.clear();
    };
    for c in name.chars() {
        match c {
            '(' | '[' => {
                depth += 1;
                finish(&mut word, &mut key);
            }
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            '&' => {
                finish(&mut word, &mut key);
                key.push_str("and");
            }
            _ if c.is_alphanumeric() => fold(c, &mut word),
            // Apostrophes join: "Mario's" and "Marios" are the same word.
            '\'' | '\u{2019}' => {}
            _ => finish(&mut word, &mut key),
        }
    }
    finish(&mut word, &mut key);
    (!key.is_empty()).then_some(key)
}

/// Appends `c` in lowercase, with the accents of Western European
/// languages removed.
fn fold(c: char, out: &mut String) {
    for lower in c.to_lowercase() {
        match lower {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => out.push('a'),
            'ç' => out.push('c'),
            'è' | 'é' | 'ê' | 'ë' => out.push('e'),
            'ì' | 'í' | 'î' | 'ï' => out.push('i'),
            'ñ' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => out.push('o'),
            'ù' | 'ú' | 'û' | 'ü' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            other => out.push(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::key;

    #[test]
    fn tags_regions_and_revisions_do_not_matter() {
        assert_eq!(key("Contra (USA)"), key("Contra (Japan) (Rev 1)"));
        assert_eq!(key("Contra (USA)").as_deref(), Some("contra"));
        assert_eq!(key("Super Bomberman 3 [!]").as_deref(), Some("superbomberman3"));
    }

    #[test]
    fn articles_and_punctuation_do_not_matter() {
        assert_eq!(
            key("Legend of Zelda, The - A Link to the Past (USA)"),
            key("The Legend of Zelda - A Link to the Past")
        );
        assert_eq!(key("Mario's Picross"), key("Marios Picross"));
        assert_eq!(key("Ren & Stimpy"), key("Ren and Stimpy"));
        assert_eq!(key("Pokémon Emerald"), key("Pokemon_Emerald"));
    }

    #[test]
    fn numbers_stay_apart() {
        assert_ne!(key("Gauntlet II"), key("Gauntlet 2"));
        assert_ne!(key("Bomberman 2"), key("Bomberman 3"));
    }

    #[test]
    fn a_name_of_only_tags_has_no_key() {
        assert_eq!(key("(Unl)"), None);
        assert_eq!(key(""), None);
    }
}
