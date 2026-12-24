//! A program's metadata (`main.npdm`): enough of it to tell a Switch 2
//! program from a Switch one.
//!
//! It holds a signed block of access rights that starts with a signature and
//! a public key. On the Switch those take 0x200 bytes before the block's
//! name (`ACID`); on the Switch 2 they take 0x300. That is also how Lichii
//! tells them apart (`ProgramMetadata::Load`).

/// The most of the file worth reading: real ones are a few kilobytes, and no
/// console loads one bigger than this.
pub(super) const MAX_LEN: u64 = 0x8000;
/// Where the header says the block of access rights starts.
const RIGHTS_AT: usize = 0x78;
/// Where the block's name is, from its start.
const SWITCH_NAME: usize = 0x200;
const SWITCH_2_NAME: usize = 0x300;

/// Whether `npdm` is a Switch 2 program's; `None` when it does not say.
pub(super) fn is_switch2(npdm: &[u8]) -> Option<bool> {
    if npdm.get(..4)? != b"META" {
        return None;
    }
    let rights = u32::from_le_bytes(npdm.get(RIGHTS_AT..RIGHTS_AT + 4)?.try_into().ok()?);
    let rights = usize::try_from(rights).ok()?;
    let named = |at: usize| {
        let at = rights.checked_add(at)?;
        Some(npdm.get(at..at.checked_add(4)?)? == b"ACID")
    };
    if named(SWITCH_NAME)? {
        Some(false)
    } else {
        named(SWITCH_2_NAME)?.then_some(true)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The metadata of a made-up program.
    pub(in crate::play::switch) fn npdm(switch2: bool) -> Vec<u8> {
        let mut npdm = vec![0u8; 0x80 + SWITCH_2_NAME + 0x40];
        npdm[..4].copy_from_slice(b"META");
        npdm[RIGHTS_AT..RIGHTS_AT + 4].copy_from_slice(&0x80u32.to_le_bytes());
        let name = 0x80 + if switch2 { SWITCH_2_NAME } else { SWITCH_NAME };
        npdm[name..name + 4].copy_from_slice(b"ACID");
        npdm
    }

    #[test]
    fn the_signed_block_tells_the_console() {
        assert_eq!(is_switch2(&npdm(true)), Some(true));
        assert_eq!(is_switch2(&npdm(false)), Some(false));
        // Neither place has the name, or there is no such place: unknown.
        let mut neither = npdm(true);
        neither[0x380..0x384].fill(0);
        assert_eq!(is_switch2(&neither), None);
        let mut outside = npdm(true);
        outside[RIGHTS_AT..RIGHTS_AT + 4].fill(0xFF);
        assert_eq!(is_switch2(&outside), None);
        assert_eq!(is_switch2(b"META"), None);
        assert_eq!(is_switch2(&[]), None);
    }
}
