//! What every hardware encoder of the shared screen offers the encoder
//! front end, whoever made it (Media Foundation or a graphics card maker's
//! own runtime), and what the native ones have in common.

#![cfg_attr(not(windows), allow(dead_code))] // only the tests use it off Windows

use anyhow::{Result, bail};

use super::backend::Kind;
use super::slots::Step;
use super::{Codec, h264, hevc};

/// Pictures a second the encoders are told to expect (their rate control
/// spreads the bits over them).
pub(super) const RATE: u32 = 60;
/// How long the first pictures may take (the GPU wakes up and the driver
/// sets up its session).
pub(super) const FIRST_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);
/// How long a picture may take once running: anything near this is far
/// too slow anyway, and the next encoder takes over.
pub(super) const WAIT: std::time::Duration = std::time::Duration::from_millis(250);
/// Pictures that get the longer wait (the test pictures and the first real
/// ones).
pub(super) const FIRST_PICTURES: u64 = 3;

/// How long to wait for picture `number` (from 0).
pub(super) fn wait_for(number: u64) -> std::time::Duration {
    if number < FIRST_PICTURES { FIRST_WAIT } else { WAIT }
}

/// A hardware encoder at one picture size.
pub(super) trait HardwareEncoder {
    fn kind(&self) -> Kind;
    /// The encoder's name (vendor and model, as the driver tells).
    fn name(&self) -> &str;
    /// The picture size.
    fn size(&self) -> (u32, u32);
    /// Whether the encoder keeps long-term references.
    fn has_ltr(&self) -> bool;
    /// Changes the bitrate in place.
    fn set_bitrate(&mut self, bps: u32) -> bool;
    /// Encodes `pixels` (`0x00RRGGBB`, exactly the encoder's size); returns
    /// the bitstream and whether it is a key picture.
    fn encode_with(&mut self, pixels: &[u32], key: bool, step: Step) -> Result<(Vec<u8>, bool)>;
}

/// The bits per frame the encoder's rate control buffer holds: a key picture
/// can be this much bigger than the average picture, which delays the
/// picture after it, so it is small.
pub(super) const VBV_FRAMES: f64 = 1.5;

/// The part of H.264's bits HEVC gets for the same quality setting. The cards'
/// HEVC encoders need 25 to 45 % fewer bits for the same picture, so with a
/// quarter fewer the picture is still a little better, and every picture
/// takes a quarter less time on the way to the viewers: lower latency is
/// what HEVC is here for.
const HEVC_BITS: f64 = 0.75;

/// The bits per second an encoder of `codec` gets where H.264 gets `h264`.
pub(super) fn bits_for(codec: Codec, h264: u32) -> u32 {
    match codec {
        Codec::H264 => h264,
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // less than it was
        Codec::Hevc => (f64::from(h264) * HEVC_BITS).round() as u32,
    }
}

/// The lowest quantizer (H.264's or HEVC's QP, whose steps are the same size,
/// 0 to 51: lower is finer) the hardware
/// encoders may use. Under a constant bit rate they spend the whole budget on
/// easy pictures too, at a finer quality than a screen needs, and the
/// bigger pictures arrive and decode later (measured: 5 Mbit/s against
/// 1.1 Mbit/s for the same still scene, and 6 ms more latency at 720p). The
/// floor stops that and costs nothing where the budget is the limit.
/// `OVERLAN_PLAY_MIN_QP=0` removes it.
pub(super) const MIN_QP: u32 = 20;

/// The floor in use, if any.
pub(super) fn min_qp() -> Option<u32> {
    static QP: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *QP.get_or_init(|| {
        let qp = std::env::var("OVERLAN_PLAY_MIN_QP")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(MIN_QP);
        (1..=51).contains(&qp).then_some(qp)
    })
}

/// The video buffer size (in bits) for `bps` bits per second.
pub(super) fn vbv_bits(bps: u32) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few kilobits
    let bits = (f64::from(bps) / f64::from(RATE) * VBV_FRAMES) as u32;
    bits.max(8_000)
}

/// The most bytes one encoded picture may have: a driver that claims more
/// (or hands over a null pointer) is not to be believed.
pub(super) const MAX_PICTURE_BYTES: u64 = 16 << 20;

/// The length of an encoded picture the driver reports, if it can be read:
/// a pointer that is not null, `0 < size <= 16 MiB`, and inside the buffer
/// the encoder has (`capacity`, when known).
pub(super) fn output_len(null: bool, size: u64, capacity: Option<u64>) -> Option<usize> {
    if null || size == 0 || size > MAX_PICTURE_BYTES || capacity.is_some_and(|capacity| size > capacity) {
        return None;
    }
    usize::try_from(size).ok()
}

/// What a native encoder gave for a picture, ready to send, and whether it is
/// a key picture (`said_key`: the encoder says so): without filler, a key
/// picture if one was `asked` for, and with its parameter sets, which come
/// from `header` when the encoder left them out.
pub(super) fn ready(
    codec: Codec,
    bytes: Vec<u8>,
    asked: bool,
    said_key: bool,
    header: &[u8],
) -> Result<(Vec<u8>, bool)> {
    let (mut stream, found_key) = match codec {
        Codec::H264 => {
            let stream = h264::without_filler(bytes);
            let key = h264::is_key(&stream);
            (stream, key)
        }
        Codec::Hevc => {
            let stream = hevc::without_filler(bytes);
            let key = hevc::is_key(&stream);
            (stream, key)
        }
    };
    let key = found_key || said_key;
    if asked && !key {
        bail!("the encoder ignores key picture requests");
    }
    if !key {
        return Ok((stream, false));
    }
    let has_header = match codec {
        Codec::H264 => h264::kinds(&stream).any(|kind| kind == h264::SPS),
        Codec::Hevc => hevc::kinds(&stream).any(|kind| kind == hevc::SPS),
    };
    if !has_header {
        if header.is_empty() {
            bail!("a key picture comes without its sequence header");
        }
        stream.splice(0..0, header.iter().copied());
    }
    if codec == Codec::H264 {
        stream = h264::allow_frame_num_gaps(stream);
    }
    Ok((stream, true))
}

/// A runtime of the graphics driver, loaded from the system folder only
/// (never from the program's folder or the current one, where a planted
/// DLL of the same name would be found first).
#[cfg(windows)]
pub(super) fn load_system_library(name: &str) -> Result<libloading::Library, libloading::Error> {
    use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
    // SAFETY: loading a driver runtime from System32.
    #[allow(unsafe_code)]
    unsafe { Library::load_with_flags(name, LOAD_LIBRARY_SEARCH_SYSTEM32) }.map(Into::into)
}

#[cfg(windows)]
pub(super) use windows_only::{deferred, picture_time};

#[cfg(windows)]
mod windows_only {
    use super::RATE;

    /// A time stamp (100 ns units) for picture `number`.
    pub(in crate::share::encoder) fn picture_time(number: u64) -> i64 {
        i64::try_from(number).unwrap_or(i64::MAX / 10_000_000) * (10_000_000 / i64::from(RATE))
    }

    /// An object moved to another thread to be dropped there.
    struct Free<T>(T);

    // SAFETY: only used for encoder sessions and graphics objects (and
    // groups of them), which are free-threaded and only touched by the
    // thread that takes them.
    #[allow(unsafe_code)]
    unsafe impl<T> Send for Free<T> {}

    /// Runs `work` on `object` on a thread of its own: shutting an encoder
    /// down waits for the driver, which may be stuck or starved (often why
    /// the encoder is being dropped), and must not hold up the game.
    pub(in crate::share::encoder) fn deferred<T: 'static>(object: T, work: impl FnOnce(T) + 'static) {
        let object = Free((object, work));
        let spawned = std::thread::Builder::new()
            .name("encoder teardown".to_owned())
            .spawn(move || {
                let object = object;
                let (object, work) = object.0;
                work(object);
            });
        if let Err(error) = spawned {
            tracing::debug!(%error, "cannot start the encoder teardown thread");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_video_buffer_holds_a_picture_or_two() {
        // 2.5 Mbit/s at 60 pictures a second: ~42 kbit a picture.
        let bits = vbv_bits(2_500_000);
        assert!((55_000..70_000).contains(&bits), "{bits}");
        // Never so small that a key picture of a still screen cannot fit.
        assert_eq!(vbv_bits(100_000), 8_000);
    }

    #[test]
    fn hevc_gets_three_quarters_of_the_bits() {
        assert_eq!(bits_for(Codec::H264, 8_000_000), 8_000_000);
        assert_eq!(bits_for(Codec::Hevc, 8_000_000), 6_000_000);
    }

    #[test]
    fn a_key_picture_gets_its_header_and_a_refused_one_is_an_error() -> Result<()> {
        let sps = [0, 0, 0, 1, 0x42, 1, 1, 1, 0x60];
        let idr = vec![0, 0, 0, 1, 0x26, 1, 0xaf];
        let predicted = vec![0, 0, 0, 1, 0x02, 1, 0xd0];
        let (stream, key) = ready(Codec::Hevc, idr.clone(), true, false, &sps)?;
        assert!(key);
        assert_eq!(stream, [&sps[..], &idr[..]].concat());
        // Once is enough.
        assert_eq!(ready(Codec::Hevc, stream.clone(), true, false, &sps)?.0, stream);
        assert!(ready(Codec::Hevc, idr, true, false, &[]).is_err());
        assert!(ready(Codec::Hevc, predicted.clone(), true, false, &sps).is_err());
        assert_eq!(
            ready(Codec::Hevc, predicted.clone(), false, false, &sps)?,
            (predicted, false)
        );
        Ok(())
    }

    #[test]
    fn driver_output_is_only_believed_when_sane() {
        assert_eq!(output_len(false, 1000, None), Some(1000));
        assert_eq!(output_len(false, 1000, Some(1000)), Some(1000));
        assert_eq!(output_len(true, 1000, None), None, "null pointer");
        assert_eq!(output_len(false, 0, None), None, "empty");
        assert_eq!(output_len(false, MAX_PICTURE_BYTES + 1, None), None, "absurd");
        assert_eq!(output_len(false, MAX_PICTURE_BYTES, None), Some(16 << 20));
        assert_eq!(output_len(false, 1001, Some(1000)), None, "past the buffer");
    }

    #[test]
    fn only_the_first_pictures_may_take_long() {
        assert_eq!(wait_for(0), FIRST_WAIT);
        assert_eq!(wait_for(FIRST_PICTURES - 1), FIRST_WAIT);
        assert_eq!(wait_for(FIRST_PICTURES), WAIT);
        assert_eq!(wait_for(100_000), WAIT);
    }
}
