//! Offline exact codec checks. No emulator, network, or H.264 dependency.

#[path = "../src/share/exact.rs"]
mod exact;

mod libretro {
    pub(crate) mod host {
        #[derive(Debug, Default)]
        pub(crate) struct Frame {
            pub width: u32,
            pub height: u32,
            pub pixels: Vec<u32>,
        }
    }
}
use libretro::host::Frame;
use std::time::{Duration, Instant};

#[test]
fn odd_rgb_and_repeated_rows_survive_but_malformed_runs_do_not() {
    let frame = Frame {
        width: 13,
        height: 3,
        pixels: [vec![0x00fe_dcba; 12], vec![0x0012_3456]].concat().repeat(3),
    };
    let encoded = exact::encode_within(&frame, 100, Duration::MAX).unwrap_or_default();
    let mut target = Frame::default();
    assert!(exact::decode(&encoded, 13, 3, &mut target));
    assert_eq!(frame.pixels, target.pixels);
    for end in 0..encoded.len() {
        assert!(!exact::decode(&encoded[..end], 13, 3, &mut target));
    }
    for (w, h) in [(0, 3), (13, 0), (12, 3), (13, 2), (65535, 65535)] {
        assert!(!exact::decode(&encoded, w, h, &mut target));
    }
    let mut extra = encoded.clone();
    extra.push(0);
    assert!(!exact::decode(&extra, 13, 3, &mut target));
    assert!(exact::encode_within(&frame, encoded.len() - 1, Duration::MAX).is_none());
}

#[test]
fn probe_budget_is_injectable_without_a_wall_clock_race() {
    let frame = Frame {
        width: 13,
        height: 3,
        pixels: [vec![0x00fe_dcba; 12], vec![0x0012_3456]].concat().repeat(3),
    };
    assert!(exact::PROBE_LIMIT > Duration::ZERO);
    assert!(exact::encode_within(&frame, 100, Duration::ZERO).is_none());
    assert!(exact::encode_within(&frame, 100, Duration::MAX).is_some());
}

#[test]
fn decoder_rejects_unbounded_or_ambiguous_commands() {
    let mut frame = Frame::default();
    for data in [
        &[0][..],
        &[32],
        &[1, 0, 0, 0, 31, 1],
        &[1, 0, 0, 0, 1],
        &[1, 0, 0, 0, 224, 0, 0],
        &[1, 0, 0, 0, 224, 255, 255],
        &[1, 0, 0, 0, 0, 31, 0],
        &[1, 0, 0, 0, 0, 31, 2],
        &[1, 0, 0, 0, 0, 63, 0, 0],
        &[1, 0, 0, 0, 0, 63, 2, 0],
        &[1, 0, 0, 0, 32],
    ] {
        assert!(!exact::decode(data, 1, 2, &mut frame), "{data:?}");
    }
    assert!(!exact::decode(&vec![0; 8193], 640, 480, &mut frame));
    assert!(exact::decode(&[1, 0x33, 0x22, 0x11, 0, 31, 1], 1, 2, &mut frame));
    assert_eq!(frame.pixels, [0x0011_2233, 0x0011_2233]);
}

const WIDTH: u32 = 640;
const HEIGHT: u32 = 480;
const BPS: u32 = 2_500_000;

fn scene(kind: &str, tick: u32) -> Frame {
    // A moving, hard-edged sprite on a scrolling tile map.
    let tiles = [0x0007_1225, 0x0033_9933, 0x00d6_e777, 0x0011_4499];
    // Five-column bitmap glyphs for "PLAY".
    let glyphs = [
        [127, 9, 9, 9, 6],
        [127, 64, 64, 64, 64],
        [126, 9, 9, 9, 126],
        [3, 4, 120, 4, 3],
    ];
    let mut pixels = Vec::with_capacity((WIDTH * HEIGHT) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let p = match kind {
                "tiles" if x.abs_diff(60 + tick * 4) < 16 && y.abs_diff(160 + tick) < 16 => {
                    if (x / 4 + y / 4) % 2 == 0 {
                        0x00ff_0000
                    } else {
                        0x00ff_ffff
                    }
                }
                "tiles" => tiles[(((x + 3 * tick) / 32 + y / 32) % 4) as usize],
                "text" => {
                    let col = ((x + tick) / 3) as usize;
                    let row = y % 160;
                    let lit = row < 21 && col % 7 < 5 && glyphs[col / 7 % 4][col % 7] & (1 << (row / 3)) != 0;
                    if lit {
                        0x00ff_ffff
                    } else if x == tick + 9 || row == 25 {
                        0x00ff_0000
                    } else {
                        0x0008_0818
                    }
                }
                "motion" => {
                    let u = x + 5 * tick;
                    let v = y + 3 * tick;
                    let noise = (u + 997 * v).wrapping_mul(2_654_435_761) & 0x003f_3f3f;
                    (((u & 255) << 16) | ((v & 255) << 8) | ((u ^ v) & 255)) ^ noise
                }
                _ => panic!("unknown fixture"),
            };
            pixels.push(p);
        }
    }
    Frame {
        width: WIDTH,
        height: HEIGHT,
        pixels,
    }
}

fn percentiles(samples: &mut [u128]) -> [u128; 3] {
    samples.sort_unstable();
    [50, 95, 99].map(|p| samples[(samples.len() * p).div_ceil(100) - 1])
}

#[test]
fn characterize_rgb_probes() {
    let limit = exact::budget(BPS);
    for kind in ["tiles", "text", "motion"] {
        let mut encode = Vec::new();
        let mut decode = Vec::new();
        let mut bytes = Vec::new();
        let mut mismatches = 0;
        let mut shown = Frame::default();
        for tick in 0..120 {
            let frame = scene(kind, tick);
            let start = Instant::now();
            let result = exact::encode_within(&frame, limit, Duration::MAX);
            encode.push(start.elapsed().as_nanos());
            if let Some(stream) = result {
                bytes.push(stream.len());
                assert!(stream.len() <= limit);
                let start = Instant::now();
                assert!(exact::decode(&stream, 640, 480, &mut shown));
                decode.push(start.elapsed().as_nanos());
                assert_eq!(shown.pixels.len(), frame.pixels.len());
                mismatches += frame
                    .pixels
                    .iter()
                    .zip(&shown.pixels)
                    .filter(|(a, b)| a != b)
                    .count();
            }
        }
        let selected = bytes.len();
        let fallback = encode.len() - selected;
        let timings = (!decode.is_empty()).then(|| percentiles(&mut decode));
        eprintln!(
            "{kind} 640x480, {selected} exact/{fallback} rejected, pixels wrong={mismatches}, max={:?}/{limit} B, p50/95/99 ns encode={:?} decode={timings:?}",
            bytes.iter().max(),
            percentiles(&mut encode)
        );
        assert_eq!(mismatches, 0);
        if kind == "motion" {
            assert_eq!(selected, 0);
        } else if !cfg!(debug_assertions) {
            assert!(selected > 0, "{kind} never fit");
        }
        if std::env::var_os("OVERLAN_FFMPEG_REFERENCE").is_some() {
            reference(kind);
        }
    }
}

// Optional local libx264 comparison, NOT the production OpenH264 or
// Media Foundation encoder. No media files or network access.
fn reference(kind: &str) {
    use std::io::Write as _;
    use std::process::{Command, Stdio};
    fn ffmpeg(input: &[u8], args: &[&str]) -> std::io::Result<Vec<u8>> {
        let mut process = Command::new("ffmpeg")
            .args(["-v", "error", "-threads", "1", "-filter_threads", "1"])
            .args(args)
            .arg("pipe:1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut stdin = process
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("stdin"))?;
        let output = std::thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(input));
            let output = process.wait_with_output()?;
            writer
                .join()
                .map_err(|_| std::io::Error::other("writer failed"))??;
            Ok::<_, std::io::Error>(output)
        })?;
        assert!(output.status.success());
        Ok(output.stdout)
    }
    let raw: Vec<u8> = (0..60)
        .flat_map(|t| scene(kind, t).pixels)
        .flat_map(|p| {
            let [b, g, r, _] = p.to_le_bytes();
            [b, g, r]
        })
        .collect();
    let encoded = ffmpeg(
        &raw,
        &[
            "-f",
            "rawvideo",
            "-pix_fmt",
            "bgr24",
            "-s",
            "640x480",
            "-r",
            "60",
            "-i",
            "pipe:0",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-tune",
            "zerolatency",
            "-threads",
            "1",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            "2500k",
            "-maxrate",
            "2500k",
            "-bufsize",
            "250k",
            "-f",
            "h264",
        ],
    )
    .unwrap_or_else(|error| panic!("encode: {error}"));
    let decoded = ffmpeg(
        &encoded,
        &[
            "-f", "h264", "-i", "pipe:0", "-f", "rawvideo", "-pix_fmt", "bgr24",
        ],
    )
    .unwrap_or_else(|error| panic!("decode: {error}"));
    assert_eq!(decoded.len(), raw.len());
    let mut wrong = 0;
    let mut error = 0u64;
    for (a, b) in raw.as_chunks::<3>().0.iter().zip(decoded.as_chunks::<3>().0) {
        wrong += usize::from(a != b);
        for (x, y) in a.iter().zip(b) {
            error += u64::from(x.abs_diff(*y));
        }
    }
    eprintln!(
        "libx264 {kind}: 60 frames, {} B, {wrong}/{} pixels differ, absolute RGB error sum={error}/{} channels",
        encoded.len(),
        raw.len() / 3,
        raw.len()
    );
}
