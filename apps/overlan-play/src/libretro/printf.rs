//! Just enough `printf` to read the cores' log messages.
//!
//! The libretro log callback is variadic, which stable Rust cannot define.
//! On the 64-bit ABIs Overlan runs on (Windows x64 and System V x86-64),
//! the first variadic integer and pointer arguments travel exactly like
//! ordinary ones, so the callback declares four plain `usize` arguments and
//! this module formats with them. Floating-point arguments travel elsewhere
//! on System V, so a format that has any is left unformatted.

#![allow(unsafe_code)]

use std::ffi::{CStr, c_char};
use std::fmt::Write as _;

/// Variadic arguments the callback can see.
pub(crate) const ARGS: usize = 4;

/// Formats `format` with `args`, or returns it unchanged when it asks for
/// something this formatter does not read safely.
///
/// # Safety
/// Every `%s` the format consumes from `args` must be a valid C string (or
/// null), as the core promised when it wrote the format.
pub(crate) unsafe fn format(format: &str, args: [usize; ARGS]) -> String {
    let Some(specs) = parse(format) else {
        return format.to_owned();
    };
    let mut out = String::with_capacity(format.len() + 16);
    let mut rest = format;
    let mut next = args.iter();
    for spec in specs {
        out.push_str(&rest[..spec.start]);
        rest = &rest[spec.end..];
        if spec.conversion == '%' {
            out.push('%');
            continue;
        }
        let Some(&value) = next.next() else {
            out.push('?');
            continue;
        };
        // SAFETY: guaranteed by the caller for `%s`.
        unsafe { spec.write(&mut out, value) };
    }
    out.push_str(rest);
    out
}

/// One `%...` in a format, with byte offsets relative to the text that
/// follows the previous one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spec {
    start: usize,
    end: usize,
    conversion: char,
    wide: bool,
    hex_prefix: bool,
}

impl Spec {
    /// # Safety
    /// For `%s`, `value` must be null or a valid C string.
    unsafe fn write(self, out: &mut String, value: usize) {
        // Narrow arguments leave garbage in the upper half of the register.
        #[allow(clippy::cast_possible_truncation)] // keeps the low 32 bits on purpose
        let narrow = value as u32;
        let unsigned = if self.wide {
            value as u64
        } else {
            u64::from(narrow)
        };
        let _ = match self.conversion {
            'd' | 'i' => {
                #[allow(clippy::cast_possible_wrap)] // reinterprets the bits, as C does
                let signed = if self.wide {
                    value as i64
                } else {
                    i64::from(narrow as i32)
                };
                write!(out, "{signed}")
            }
            'u' => write!(out, "{unsigned}"),
            'x' if self.hex_prefix => write!(out, "{unsigned:#x}"),
            'x' => write!(out, "{unsigned:x}"),
            'X' => write!(out, "{unsigned:X}"),
            'p' => write!(out, "{value:#x}"),
            'c' => {
                out.push(char::from(narrow.to_le_bytes()[0]));
                Ok(())
            }
            's' if value == 0 => write!(out, "(null)"),
            's' => {
                // SAFETY: guaranteed by the caller.
                let text = unsafe { CStr::from_ptr(value as *const c_char) };
                write!(out, "{}", text.to_string_lossy())
            }
            _ => Ok(()),
        };
    }
}

/// The conversions in `format`, or `None` if one cannot be read safely
/// (floating point, `*` widths, `%n`) or there are too many.
fn parse(format: &str) -> Option<Vec<Spec>> {
    let bytes = format.as_bytes();
    let mut specs = Vec::new();
    let mut consumed = 0;
    let mut used = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        let mut hex_prefix = false;
        while i < bytes.len() && b"-+ #0".contains(&bytes[i]) {
            hex_prefix |= bytes[i] == b'#';
            i += 1;
        }
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
            i += 1;
        }
        let mut wide = false;
        while i < bytes.len() && b"hlLqjzt".contains(&bytes[i]) {
            // `long` is 32 bits on Windows and 64 elsewhere; the rest of
            // these (ll, z, j, t) are 64 bits on both.
            wide |= match bytes[i] {
                b'h' => false,
                b'l' => cfg!(not(windows)) || bytes.get(i + 1) == Some(&b'l'),
                _ => true,
            };
            i += 1;
        }
        let conversion = char::from(*bytes.get(i)?);
        i += 1;
        if !"diuxXpcs%".contains(conversion) {
            return None;
        }
        if conversion != '%' {
            used += 1;
            if used > ARGS {
                return None;
            }
        }
        specs.push(Spec {
            start: start - consumed,
            end: i - consumed,
            conversion,
            wide,
            hex_prefix,
        });
        consumed = i;
    }
    Some(specs)
}

#[cfg(test)]
#[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)] // building raw arguments
mod tests {
    use super::*;

    #[test]
    fn integers_and_strings_are_filled_in() {
        let name = c"scph39001.bin";
        let text = unsafe {
            format(
                "Bios Found: %s (%d, %u, 0x%08X)",
                [name.as_ptr() as usize, (-5i32) as u32 as usize, 7, 0xBEEF],
            )
        };
        assert_eq!(text, "Bios Found: scph39001.bin (-5, 7, 0xBEEF)");
        let text = unsafe { format("%llu MB, %#x", [u64::MAX as usize, 255, 0, 0]) };
        assert_eq!(text, format!("{} MB, 0xff", u64::MAX));
    }

    #[test]
    fn narrow_arguments_ignore_the_upper_half() {
        let text = unsafe { format("%d %u", [0xFFFF_FFFF_0000_0003, 0xAAAA_AAAA_0000_0009, 0, 0]) };
        assert_eq!(text, "3 9");
    }

    #[test]
    fn unsafe_formats_stay_as_they_are() {
        let raw = "fps %f";
        assert_eq!(unsafe { format(raw, [0; ARGS]) }, raw);
        let many = "%d %d %d %d %d";
        assert_eq!(unsafe { format(many, [0; ARGS]) }, many);
        assert_eq!(unsafe { format("100%% done", [0; ARGS]) }, "100% done");
        assert_eq!(unsafe { format("null %s", [0; ARGS]) }, "null (null)");
    }
}
