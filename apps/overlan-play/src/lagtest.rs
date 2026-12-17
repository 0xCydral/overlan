//! A test of input lag without a window (`--lag-test <script>`): presses a
//! button at a known frame and counts how many frames pass before the
//! picture changes, with and without run-ahead (see `runahead.rs`).
//!
//! It is deterministic: the game runs up to the probe frame following the
//! script, its state is saved, and from that state two runs are made, one
//! holding the buttons as they were (the control) and one that also presses
//! the probe button. The first frame whose picture differs between the two
//! is the latency in frames (0 = the very frame that read the button). The
//! same is done for the console's memory, which shows when the game itself
//! reacted.
//!
//! A soak of random buttons from the same state, run in every mode, checks
//! that run-ahead leaves the game and its sound untouched (same memory and
//! same sound at the end) and tells what it costs.
//!
//! Script lines (`#` starts a comment; button names are `up down left right
//! a b x y l r l2 r2 start select`, comma separated, or `none`):
//!
//! ```text
//! <frame> keys <buttons>   hold these buttons from this frame on
//! <frame> probe <buttons>  stop here and press these on top
//! ```

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result, bail};

use crate::libretro::shadow::Shadow;
use crate::libretro::{Core, button, host};
use crate::pad::Pad;
use crate::runahead;

/// Frames compared after the probe.
const WINDOW: usize = 40;
/// Frames of the soak.
const SOAK: usize = 900;

/// What one frame showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shot {
    picture: u64,
    ram: u128,
}

/// Buttons by name.
fn buttons(names: &str) -> Result<u16> {
    let mut mask = 0u16;
    for name in names
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty() && *n != "none")
    {
        let id = match name {
            "up" => button::UP,
            "down" => button::DOWN,
            "left" => button::LEFT,
            "right" => button::RIGHT,
            "a" => button::A,
            "b" => button::B,
            "x" => button::X,
            "y" => button::Y,
            "l" => button::L,
            "r" => button::R,
            "l2" => button::L2,
            "r2" => button::R2,
            "start" => button::START,
            "select" => button::SELECT,
            other => bail!("unknown button {other}"),
        };
        mask |= 1 << id;
    }
    Ok(mask)
}

/// A script: holds by frame, and the probe.
struct Script {
    holds: BTreeMap<u64, u16>,
    probe: (u64, u16),
}

fn parse(text: &str) -> Result<Script> {
    let mut holds = BTreeMap::new();
    let mut probe = None;
    for line in text
        .lines()
        .map(|l| l.split('#').next().unwrap_or_default().trim())
    {
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts.as_slice() {
            [frame, "keys", names] => {
                holds.insert(frame.parse()?, buttons(names)?);
            }
            [frame, "probe", names] => probe = Some((frame.parse()?, buttons(names)?)),
            _ => bail!("cannot read the script line: {line}"),
        }
    }
    Ok(Script {
        holds,
        probe: probe.context("the script needs a probe line")?,
    })
}

/// The second core of run-ahead, and how right its predictions were.
struct Look {
    shadow: Option<Shadow>,
    state: Vec<u8>,
    predicted: Option<(u64, [Pad; host::MAX_PORTS])>,
    serial: u64,
    right: u32,
    total: u32,
}

/// Runs one frame the way the player does (`ahead` frames of run-ahead) and
/// returns what it showed; the real frame's sound goes to `audio`.
fn frame(core: &mut Core, pad: Pad, ahead: u32, look: &mut Look, audio: &mut Vec<i16>) -> Shot {
    let inputs = {
        let mut inputs = [Pad::default(); host::MAX_PORTS];
        inputs[0] = pad;
        inputs
    };
    host::with(|h| h.inputs = inputs);
    core.run();
    let heard = host::with(|h| std::mem::take(&mut h.audio));
    audio.extend_from_slice(&heard);
    if ahead == 9 {
        // Only the save the player does each frame, nothing looks ahead.
        core.save_state_into(&mut look.state);
    } else if ahead > 0 {
        let (serial, real) = host::with(|h| (h.serial, runahead::picture_hash(&h.frame)));
        let fresh = serial != look.serial;
        look.serial = serial;
        if let Some((hash, before)) = look.predicted.take()
            && fresh
            && before == inputs
        {
            look.total += 1;
            look.right += u32::from(hash == real);
        }
        if let Some(shadow) = &mut look.shadow
            && core.save_state_into(&mut look.state)
            && let Some(mut shown) = shadow.look_ahead(&look.state, inputs, ahead, core.plugs())
        {
            look.predicted = (ahead == 1).then(|| (runahead::picture_hash(&shown), inputs));
            host::with(|h| std::mem::swap(&mut h.frame, &mut shown));
            shadow.recycle(shown.pixels);
        }
    }
    let picture = host::with(|h| runahead::picture_hash(&h.frame));
    let ram = core.system_ram().map_or(0, crate::session::checksum);
    Shot { picture, ram }
}

fn random_pad(seed: &mut u64) -> Pad {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    let bytes = seed.to_le_bytes();
    let mask = u16::from_le_bytes([bytes[3], bytes[4]])
        & !(1 << button::START)
        & !(1 << button::SELECT)
        & !(1 << button::L3)
        & !(1 << button::R3);
    // Hold each combination a few frames, like a person does.
    Pad {
        buttons: if bytes[0].trailing_zeros() >= 2 { mask } else { 0 },
        sticks: [0; 4],
    }
}

#[allow(clippy::too_many_lines)]
pub(crate) fn run(core: &mut Core, script: &Path, label: &str) -> Result<()> {
    let script = parse(&std::fs::read_to_string(script).context("cannot read the script")?)?;
    let mut out = std::io::stdout().lock();
    let mut look = Look {
        shadow: None,
        state: Vec::new(),
        predicted: None,
        serial: 0,
        right: 0,
        total: 0,
    };
    let mut audio = Vec::new();
    let mut pad = Pad::default();
    for index in 0..script.probe.0 {
        if let Some(&mask) = script.holds.get(&index) {
            pad.buttons = mask;
        }
        frame(core, pad, 0, &mut look, &mut audio);
    }
    let mut start = Vec::new();
    let mut reference: Option<Vec<i16>> = None;
    if !core.save_state_into(&mut start) {
        bail!("the core cannot save its state");
    }
    writeln!(
        out,
        "# {label}: probe at frame {} with buttons {:#06x}",
        script.probe.0, script.probe.1
    )?;
    let config = core.shadow_config().context("this core cannot run ahead")?;
    let mut shadow = Shadow::start(&config)?;
    while shadow.ready().is_none() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    look.shadow = Some(shadow);
    for (round, ahead) in [0u32, 0, 9, 1, 2].into_iter().enumerate() {
        let mut run_window = |pressed: u16| -> Result<Vec<Shot>> {
            if !core.load_state(&start) {
                bail!("cannot go back to the probe frame");
            }
            let mut shots = Vec::new();
            let mut sink = Vec::new();
            for _ in 0..WINDOW {
                let held = Pad {
                    buttons: pad.buttons | pressed,
                    sticks: [0; 4],
                };
                shots.push(frame(core, held, ahead, &mut look, &mut sink));
            }
            Ok(shots)
        };
        let control = run_window(0)?;
        let test = run_window(script.probe.1)?;
        let first =
            |same: &dyn Fn(&Shot, &Shot) -> bool| control.iter().zip(&test).position(|(a, b)| !same(a, b));
        let picture = first(&|a, b| a.picture == b.picture);
        let ram = first(&|a, b| a.ram == b.ram);
        // The soak: random buttons from the same state.
        if !core.load_state(&start) {
            bail!("cannot go back to the probe frame");
        }
        look.predicted = None;
        (look.right, look.total) = (0, 0);
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut heard = Vec::new();
        let began = Instant::now();
        let mut last = Shot { picture: 0, ram: 0 };
        let mut held = Pad::default();
        for index in 0..SOAK {
            if index % 6 == 0 {
                held = random_pad(&mut seed);
            }
            last = frame(core, held, ahead, &mut look, &mut heard);
        }
        #[allow(clippy::cast_precision_loss)] // a few hundred frames
        let ms = began.elapsed().as_secs_f64() * 1000.0 / SOAK as f64;
        let (differing, worst) = reference.as_ref().map_or((0, 0), |r| {
            let n = r.len().min(heard.len());
            let differing =
                r.iter().zip(&heard).filter(|(a, b)| a != b).count() + r.len().abs_diff(heard.len());
            let worst = r
                .iter()
                .zip(&heard)
                .map(|(a, b)| (i32::from(*a) - i32::from(*b)).unsigned_abs())
                .max()
                .unwrap_or(0);
            let _ = n;
            let (mut signal, mut noise) = (0f64, 0f64);
            for (a, b) in r.iter().zip(&heard) {
                signal += f64::from(*a) * f64::from(*a);
                noise += (f64::from(*a) - f64::from(*b)).powi(2);
            }
            writeln!(
                out,
                "audio_snr_db={:.1}",
                10.0 * (signal / noise.max(1.0)).log10()
            )
            .ok();
            (differing, worst)
        });
        writeln!(
            out,
            "RESULT {label} ahead={ahead}{} picture_latency={} ram_latency={} soak_ms_per_frame={ms:.3} soak_ram={:032x} audio_samples={} audio_differs={differing} audio_worst_delta={worst} prediction_right={}/{}",
            if round == 0 {
                " (warm-up, ignore)"
            } else if ahead == 9 {
                " (save only)"
            } else {
                ""
            },
            picture.map_or_else(|| "none".to_owned(), |n| n.to_string()),
            ram.map_or_else(|| "none".to_owned(), |n| n.to_string()),
            last.ram,
            heard.len(),
            look.right,
            look.total,
        )?;
        // The first run only warms the game up (some cores differ the first
        // time a state is loaded): the second one is the reference.
        if reference.is_none() && round == 1 {
            reference = Some(heard);
        }
    }
    Ok(())
}
