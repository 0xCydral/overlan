//! The community mapping database (`SDL_GameControllerDB`), compiled into the
//! program. When a controller shows up, the database's mappings for its model
//! are handed to SDL before the pad is opened. It is never fetched at run
//! time.
//!
//! Only the models that are really plugged in are looked up (a few hundred
//! microseconds each) instead of teaching SDL all ~600 lines of the platform
//! at start-up, which cost about 6 ms of every launch.

use std::ffi::c_int;
use std::time::Instant;

use sdl3_sys::gamepad::SDL_AddGamepadMappingsFromIO;
use sdl3_sys::iostream::SDL_IOFromConstMem;

/// `third_party/sdl_gamecontrollerdb/gamecontrollerdb.txt`.
const DATABASE: &str = include_str!("../../../../third_party/sdl_gamecontrollerdb/gamecontrollerdb.txt");

/// The platform field the database uses for this build.
const PLATFORM: &str = if cfg!(windows) {
    "platform:Windows"
} else if cfg!(target_os = "linux") {
    "platform:Linux"
} else {
    "platform:Mac OS X"
};

/// What identifies a model in a GUID string: the bus (4 hex digits), the
/// vendor and the product (8 + 8, with their padding). The checksum and the
/// version between them differ between the database and a real device.
fn model_key(guid: &str) -> Option<(&str, &str)> {
    let (bus, ids) = (guid.get(0..4)?, guid.get(8..24)?);
    // A GUID with no vendor and product (generic name-based ones) says
    // nothing about the model.
    (ids != "0000000000000000").then_some((bus, ids))
}

/// The database's lines for `guid`'s model on `platform`, one per line.
pub(super) fn lines_for_model(database: &str, platform: &str, guid: &str) -> String {
    let mut out = String::new();
    let Some((bus, ids)) = model_key(guid) else {
        return out;
    };
    for line in database.lines() {
        if line.len() > 32
            && !line.starts_with('#')
            && line.get(0..4).is_some_and(|b| b.eq_ignore_ascii_case(bus))
            && line.get(8..24).is_some_and(|i| i.eq_ignore_ascii_case(ids))
            && line.contains(platform)
        {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Gives SDL the database's mappings for a model (by its GUID string);
/// returns how many it took in. Mappings of the player's own (added through
/// the API) win over these.
pub(super) fn load_for(guid: &str) -> c_int {
    let started = Instant::now();
    let text = lines_for_model(DATABASE, PLATFORM, guid);
    if text.is_empty() {
        return 0;
    }
    // SAFETY: `text` outlives the stream, which SDL closes itself
    // (`closeio`) before this returns; SDL only reads from it.
    let added = unsafe {
        let io = SDL_IOFromConstMem(text.as_ptr().cast(), text.len());
        if io.is_null() {
            return 0;
        }
        SDL_AddGamepadMappingsFromIO(io, true)
    };
    tracing::debug!(%guid, added, took = ?started.elapsed(), "the controller database was consulted");
    added.max(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamepad::mapping::Mapping;

    /// An Xbox 360 pad as Windows reports it (a different version and checksum than the database's).
    const XBOX: &str = "030000005e0400008e02000014010000";

    #[test]
    fn the_database_is_there_and_every_line_reads() {
        assert!(DATABASE.lines().count() > 1000);
        let mine: Vec<&str> = DATABASE
            .lines()
            .filter(|l| !l.starts_with('#') && l.contains(PLATFORM))
            .collect();
        assert!(mine.len() > 300, "{} lines for {PLATFORM}", mine.len());
        // Every line is `guid,name,…` (SDL's own "xinput" entry has no GUID).
        assert!(
            mine.iter()
                .filter(|l| !l.starts_with("xinput,"))
                .all(|l| Mapping::parse(l).is_some()),
            "a line does not parse"
        );
    }

    #[test]
    fn a_model_finds_its_lines_whatever_the_version() {
        let text = "# c\n\
            030000005e0400008e02000000000000,Xbox 360 Controller,a:b0,platform:Windows,\n\
            030000005e0400008e02000072000000,Xbox 360 Wireless,a:b0,platform:Windows,\n\
            030000005e0400008e02000072000000,Xbox 360 Wireless,a:b0,platform:Linux,\n\
            030000005e040000a102000000000000,Another model,a:b0,platform:Windows,\n";
        let found = lines_for_model(text, "platform:Windows", XBOX);
        assert_eq!(found.lines().count(), 2, "{found}");
        assert!(found.contains("Xbox 360 Wireless"));
        assert!(!found.contains("Another model") && !found.contains("Linux"));
        assert_eq!(
            lines_for_model(text, "platform:Windows", "00000000000000000000000000000000"),
            ""
        );
        assert_eq!(lines_for_model(text, "platform:Windows", "short"), "");
    }

    #[test]
    fn the_real_database_knows_a_famous_pad() {
        let found = lines_for_model(DATABASE, "platform:Windows", XBOX);
        assert!(found.lines().count() >= 1, "no Xbox 360 pad in the database");
    }

    #[test]
    fn sdl_takes_the_lines_in() {
        use sdl3_sys::gamepad::SDL_GetGamepadMappingForGUID;
        use sdl3_sys::guid::SDL_StringToGUID;
        use sdl3_sys::init::{SDL_INIT_GAMEPAD, SDL_InitSubSystem, SDL_QuitSubSystem};
        use sdl3_sys::stdinc::SDL_free;

        // SAFETY: plain calls with valid strings; SDL's answer is freed.
        unsafe {
            if !SDL_InitSubSystem(SDL_INIT_GAMEPAD) {
                return; // no SDL here (a bare CI machine): nothing to check
            }
            assert!(load_for(XBOX) >= 1);
            let guid = std::ffi::CString::new(XBOX).unwrap_or_default();
            let mapping = SDL_GetGamepadMappingForGUID(SDL_StringToGUID(guid.as_ptr()));
            assert!(
                !mapping.is_null(),
                "SDL has no mapping after loading the database lines"
            );
            SDL_free(mapping.cast());
            SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        }
    }

    #[test]
    #[ignore = "a measurement: run with --ignored --nocapture"]
    #[allow(clippy::print_stdout)] // the measurement is the output
    fn looking_a_model_up_is_quick() {
        let started = Instant::now();
        let runs = 200;
        let mut total = 0;
        for _ in 0..runs {
            total += lines_for_model(DATABASE, PLATFORM, XBOX).len();
        }
        println!(
            "{} bytes found; {:?} per lookup",
            total / runs,
            started.elapsed() / 200
        );
    }
}
