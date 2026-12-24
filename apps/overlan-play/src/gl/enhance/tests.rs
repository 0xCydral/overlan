//! The passes on a real graphics card, in a window nobody sees. A machine
//! without OpenGL 4.3 (the build servers) skips them.

#![allow(clippy::print_stdout)] // reports for the person running them

use std::num::NonZeroU32;

use anyhow::ensure;
use glutin::config::ConfigTemplateBuilder;
use glutin::context::{
    ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentContext,
};
use glutin::display::{Display, DisplayApiPreference, GlDisplay};
use glutin::surface::{Surface, SurfaceAttributesBuilder, WindowSurface};
use raw_window_handle::{RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle};
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_OVERLAPPED};
use windows::core::w;

use super::*;

type Size = (i32, i32);
type Pixel = [u8; 4];

struct Stage {
    gl: glow::Context,
    _surface: Surface<WindowSurface>,
    _context: PossiblyCurrentContext,
}

/// Where this program is loaded, which a window has to name for OpenGL.
fn program() -> HINSTANCE {
    unsafe extern "C" {
        static __ImageBase: u8;
    }
    // The linker defines the symbol; only its address is taken.
    HINSTANCE((&raw const __ImageBase).cast_mut().cast())
}

/// An OpenGL context as a viewer gets it, if there is a card.
fn stage() -> Result<Option<Stage>> {
    // On a machine with two cards, the screen may choose which one draws.
    let place = |name: &str| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let (left, top) = (place("ENHANCE_LEFT"), place("ENHANCE_TOP"));
    // SAFETY: a plain hidden window of a class the system owns, which lives
    // until the thread ends; the context is made current on this thread.
    unsafe {
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("overlan-play test"),
            WS_OVERLAPPED,
            left,
            top,
            64,
            64,
            None,
            None,
            Some(program()),
            None,
        )?;
        let handle = std::num::NonZeroIsize::new(window.0 as isize).context("no window")?;
        let mut win32 = Win32WindowHandle::new(handle);
        win32.hinstance = std::num::NonZeroIsize::new(program().0 as isize);
        let raw = RawWindowHandle::Win32(win32);
        let display = Display::new(
            RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
            DisplayApiPreference::Wgl(Some(raw)),
        )?;
        let template = ConfigTemplateBuilder::new()
            .compatible_with_native_window(raw)
            .build();
        let Some(config) = display.find_configs(template)?.next() else {
            println!("skipped: no OpenGL");
            return Ok(None);
        };
        let attributes = ContextAttributesBuilder::new()
            .with_profile(GlProfile::Compatibility)
            .with_context_api(ContextApi::OpenGl(None))
            .build(Some(raw));
        let context = display.create_context(&config, &attributes)?;
        let one = NonZeroU32::MIN;
        let surface = display.create_window_surface(
            &config,
            &SurfaceAttributesBuilder::<WindowSurface>::new().build(raw, one, one),
        )?;
        let context = context.make_current(&surface)?;
        let gl = glow::Context::from_loader_function_cstr(|name| display.get_proc_address(name).cast());
        println!(
            "{} ({})",
            gl.get_parameter_string(glow::RENDERER),
            gl.get_parameter_string(glow::VERSION)
        );
        let version = gl.version();
        if (version.major, version.minor) < (4, 3) {
            println!("skipped: no OpenGL 4.3");
            return Ok(None);
        }
        Ok(Some(Stage {
            gl,
            _surface: surface,
            _context: context,
        }))
    }
}

/// A picture in the top-left of a bigger texture full of red, as `upload`
/// leaves it when the window's texture has grown.
fn load(gl: &glow::Context, pixels: &[Pixel], size: Size) -> Result<glow::Texture> {
    let room = (size.0 + 40, size.1 + 24);
    let made = texture(gl, room, glow::RGBA8)?;
    let red = [255, 0, 0, 255].repeat(usize::try_from(room.0 * room.1)?);
    // SAFETY: the texture was just bound; the slices hold the sizes given.
    unsafe {
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        for (size, bytes) in [(room, red.as_slice()), (size, pixels.as_flattened())] {
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                size.0,
                size.1,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(bytes)),
            );
        }
    }
    Ok(made)
}

/// Holds a level whatever it costs, until told otherwise.
fn hold(enhancer: &mut Enhancer, level: Level) {
    enhancer.governor.set(level);
    enhancer.governor.skip = u32::MAX;
}

/// Draws `picture` into a framebuffer of `out` pixels, in `rect`, and reads
/// it, top row first. Repeats until the network is built.
fn enhance(
    stage: &Stage,
    enhancer: &mut Enhancer,
    picture: (&[Pixel], Size),
    out: Size,
    rect: (i32, i32, i32, i32),
) -> Result<Vec<Pixel>> {
    let gl = &stage.gl;
    let source = load(gl, picture.0, picture.1)?;
    let target = texture(gl, out, glow::RGBA8)?;
    // SAFETY: the context is current; the buffer fits what is read.
    unsafe {
        let framebuffer = gl.create_framebuffer().map_err(|e| anyhow!("{e}"))?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(target),
            0,
        );
        gl.disable(glow::SCISSOR_TEST);
        gl.clear_color(0.0, 0.0, 1.0, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        let job = Job {
            texture: source,
            src: picture.1,
            rect,
            top_first: true,
        };
        loop {
            enhancer.draw(gl, &job)?;
            if enhancer.governor.level != Level::Full || enhancer.model.ready() {
                break;
            }
        }
        enhancer.draw(gl, &job)?;
        let width = usize::try_from(out.0)?;
        let mut pixels = vec![[0; 4]; width * usize::try_from(out.1)?];
        gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
        gl.read_pixels(
            0,
            0,
            out.0,
            out.1,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(pixels.as_flattened_mut())),
        );
        ensure!(gl.get_error() == glow::NO_ERROR, "OpenGL reported an error");
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.delete_framebuffer(framebuffer);
        gl.delete_texture(target);
        gl.delete_texture(source);
        Ok(pixels.chunks_exact(width).rev().flatten().copied().collect())
    }
}

/// Reads an `.nv12` (1280x720, BT.601 limited; one or more pictures) or a
/// `.png`, and writes what the window would show:
/// `ENHANCE_IN`, `ENHANCE_OUT` (`.png`, or `.rgb` for several pictures),
/// `ENHANCE_SIZE` (2560x1440), `ENHANCE_LEVEL` (`full`, `clean` or `plain`).
#[test]
#[ignore = "writes a picture to look at, and times it"]
fn a_picture_to_look_at() -> Result<()> {
    let var = |name: &str| std::env::var(name).with_context(|| name.to_owned());
    let Some(stage) = stage()? else { return Ok(()) };
    let source = std::path::PathBuf::from(var("ENHANCE_IN")?);
    let (size, pictures) = if source.extension().is_some_and(|e| e == "nv12") {
        let bytes = std::fs::read(&source)?;
        let pictures = bytes
            .as_chunks::<{ 1280 * 720 * 3 / 2 }>()
            .0
            .iter()
            .map(|p| from_nv12(p))
            .collect();
        ((1280, 720), pictures)
    } else {
        let (size, pixels) = read_png(&source)?;
        (size, vec![pixels])
    };
    let wanted = var("ENHANCE_SIZE").unwrap_or_else(|_| "2560x1440".into());
    let (width, height) = wanted.split_once('x').context("a size")?;
    let out: Size = (width.parse()?, height.parse()?);
    let level = match var("ENHANCE_LEVEL").as_deref() {
        Ok("clean") => Level::Clean,
        Ok("plain") => Level::Plain,
        _ => Level::Full,
    };
    let started = std::time::Instant::now();
    let mut enhancer = Enhancer::new(&stage.gl)?;
    println!("cleanup built in {:.0?}", started.elapsed());
    hold(&mut enhancer, level);
    let started = std::time::Instant::now();
    let rect = (0, 0, out.0, out.1);
    let target = std::path::PathBuf::from(var("ENHANCE_OUT")?);
    let mut all = Vec::new();
    for (index, picture) in pictures.iter().enumerate() {
        let shown = enhance(&stage, &mut enhancer, (picture, size), out, rect)?;
        if index == 0 {
            println!("the first picture took {:.0?}", started.elapsed());
        }
        all.extend(shown.iter().flat_map(|p| [p[0], p[1], p[2]]));
    }
    if target.extension().is_some_and(|e| e == "rgb") {
        std::fs::write(&target, &all)?;
    } else {
        let file = std::io::BufWriter::new(std::fs::File::create(&target)?);
        let mut encoder = png::Encoder::new(file, out.0.cast_unsigned(), out.1.cast_unsigned());
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder
            .write_header()?
            .write_image_data(&all[..all.len() / pictures.len()])?;
    }
    if let Some(times) = cost(&stage, &mut enhancer, (&pictures[0], size), out)? {
        println!("{level:?} {size:?} to {out:?}: {times:.2} ms");
    }
    Ok(())
}

/// The card's median time for a picture at the enhancer's level.
fn cost(stage: &Stage, enhancer: &mut Enhancer, picture: (&[Pixel], Size), out: Size) -> Result<Option<f32>> {
    let gl = &stage.gl;
    let source = load(gl, picture.0, picture.1)?;
    let target = texture(gl, out, glow::RGBA8)?;
    let mut times = Vec::new();
    // SAFETY: as in `enhance`.
    unsafe {
        let framebuffer = gl.create_framebuffer().map_err(|e| anyhow!("{e}"))?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(target),
            0,
        );
        let job = Job {
            texture: source,
            src: picture.1,
            rect: (0, 0, out.0, out.1),
            top_first: true,
        };
        let mut watch = Timer::default();
        for _ in 0..80 {
            // The enhancer's own timer would nest: it is kept from starting.
            enhancer.governor.settled = true;
            enhancer.governor.untimed = 0;
            watch.begin(gl);
            enhancer.draw(gl, &job)?;
            watch.end(gl);
            gl.finish();
            times.extend(watch.finished(gl));
        }
        watch.close(gl);
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.delete_framebuffer(framebuffer);
        gl.delete_texture(target);
        gl.delete_texture(source);
    }
    let mut times = times.split_off(times.len() / 2);
    times.sort_by(f32::total_cmp);
    Ok(times.get(times.len() / 2).copied())
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to a byte
fn from_nv12(bytes: &[u8]) -> Vec<Pixel> {
    let (width, height) = (1280, 720);
    let at = |x: usize, y: usize, plane: usize| {
        let (x, y) = (x.min(width / 2 - 1), y.min(height / 2 - 1));
        f32::from(bytes[width * height + y * width + x * 2 + plane]) - 128.0
    };
    let byte = |v: f32| (v + 0.5).clamp(0.0, 255.0) as u8;
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            // Colour sits between rows and on every other column.
            let chroma = |plane| {
                let row = |cy: usize| f32::midpoint(at(x / 2, cy, plane), at(x.div_ceil(2), cy, plane));
                let other = if y % 2 == 0 {
                    (y / 2).saturating_sub(1)
                } else {
                    y / 2 + 1
                };
                row(y / 2) * 0.75 + row(other) * 0.25
            };
            let luma = (f32::from(bytes[y * width + x]) - 16.0) * 1.164_383;
            let (cb, cr) = (chroma(0), chroma(1));
            pixels.push([
                byte(luma + 1.596_027 * cr),
                byte(luma - 0.391_762 * cb - 0.812_968 * cr),
                byte(luma + 2.017_232 * cb),
                255,
            ]);
        }
    }
    pixels
}

fn read_png(path: &std::path::Path) -> Result<(Size, Vec<Pixel>)> {
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?)).read_info()?;
    let mut bytes = vec![0; reader.output_buffer_size().context("too big")?];
    let info = reader.next_frame(&mut bytes)?;
    let step = info.color_type.samples();
    ensure!(
        step >= 3 && info.bit_depth == png::BitDepth::Eight,
        "an RGB picture"
    );
    let pixels = bytes[..info.buffer_size()]
        .chunks_exact(step)
        .map(|p| [p[0], p[1], p[2], 255])
        .collect();
    Ok(((info.width.cast_signed(), info.height.cast_signed()), pixels))
}

const SRC: Size = (320, 192);

/// A picture from a function of the pixel's place, in grey levels.
fn grey(size: Size, level: impl Fn(i32, i32) -> u8) -> Vec<Pixel> {
    (0..size.1)
        .flat_map(|y| (0..size.0).map(move |x| (x, y)))
        .map(|(x, y)| {
            let l = level(x, y);
            [l, l, l, 255]
        })
        .collect()
}

/// Green of the shown pixel.
fn at(shown: &[Pixel], out: Size, x: i32, y: i32) -> i32 {
    usize::try_from(y * out.0 + x).map_or(-1, |index| shown[index][1].into())
}

const LEVELS: [Level; 3] = [Level::Full, Level::Clean, Level::Plain];

#[test]
fn blocks_go_and_edges_stay() -> Result<()> {
    let Some(stage) = stage()? else { return Ok(()) };
    let mut enhancer = Enhancer::new(&stage.gl)?;
    let out = (SRC.0 * 2, SRC.1 * 2);
    let whole = (0, 0, out.0, out.1);

    // A dark gradient of 16 levels in 16x16 blocks, each up to two levels off.
    let blocky = grey(SRC, |x, y| {
        let (bx, by) = (x / 16, y / 16);
        u8::try_from(24 + bx * 16 / 20 + (bx * 7 + by * 3) % 5 - 2).unwrap_or(0)
    });
    // The biggest step between pixels that touch, and the biggest between
    // block-sized averages, so a blur of the edges alone does not pass.
    let step = |shown: &[Pixel], out: Size| {
        (0..out.1)
            .flat_map(|y| (1..out.0).map(move |x| (x, y)))
            .map(|(x, y)| (at(shown, out, x, y) - at(shown, out, x - 1, y)).abs())
            .max()
    };
    let uneven = |shown: &[Pixel], out: Size| {
        let side = out.0 / 20;
        let mean = |bx: i32, by: i32| {
            let sum: i32 = (0..side * side)
                .map(|i| at(shown, out, bx * side + i % side, by * side + i / side))
                .sum();
            f64::from(sum) / f64::from(side * side)
        };
        (1..11)
            .flat_map(|by| (1..19).map(move |bx| (bx, by)))
            .map(|(bx, by)| (mean(bx, by) - mean(bx, by - 1)).abs())
            .fold(0.0, f64::max)
    };
    for level in LEVELS {
        hold(&mut enhancer, level);
        let shown = enhance(&stage, &mut enhancer, (&blocky, SRC), out, whole)?;
        let (before, after) = (uneven(&blocky, SRC), uneven(&shown, out));
        println!(
            "{level:?}: steps {:?} -> {:?}, blocks {before:.2} -> {after:.2} levels",
            step(&blocky, SRC),
            step(&shown, out)
        );
        ensure!(
            after < before * 0.4,
            "{level:?} leaves the blocks: {before:.2} -> {after:.2}"
        );
        ensure!(step(&shown, out) <= Some(2), "{level:?} leaves steps");
    }

    // Thin lines, upright and level, and strokes like small text.
    let lines = grey(SRC, |x, y| {
        let text = (200..260).contains(&x) && (60..70).contains(&y) && (x % 4 < 2 || y == 64);
        if x == 60 || y == 130 || text { 200 } else { 40 }
    });
    for level in LEVELS {
        hold(&mut enhancer, level);
        let shown = enhance(&stage, &mut enhancer, (&lines, SRC), out, whole)?;
        let peak = |points: &[(i32, i32)]| points.iter().map(|&(x, y)| at(&shown, out, x, y)).max();
        let upright = peak(&[(120, 40), (121, 40)]);
        let flat = peak(&[(300, 260), (300, 261)]);
        let stroke = peak(&[(448, 125), (449, 125), (450, 125), (451, 125)]);
        let gap = [(452, 125), (453, 125), (454, 125), (455, 125)]
            .iter()
            .map(|&(x, y)| at(&shown, out, x, y))
            .min();
        let beside = at(&shown, out, 112, 40);
        println!(
            "{level:?}: lines {upright:?} {flat:?} of 200, stroke {stroke:?} gap {gap:?}, beside {beside}"
        );
        ensure!(
            upright > Some(150) && flat > Some(150),
            "{level:?} loses thin lines"
        );
        ensure!(stroke > Some(150) && gap < Some(90), "{level:?} smears strokes");
        ensure!((beside - 40).abs() <= 3, "{level:?} rings beside a line");
    }
    Ok(())
}

#[test]
fn the_picture_fills_its_rectangle_and_nothing_else() -> Result<()> {
    let Some(stage) = stage()? else { return Ok(()) };
    let mut enhancer = Enhancer::new(&stage.gl)?;
    // Not a multiple of anything the passes work in; the top row and the left
    // column differ, so a flip or a shift shows.
    let src = (317, 189);
    let picture = grey(src, |x, y| match (x, y) {
        (_, ..12) => 220,
        (..12, _) => 120,
        _ => 60,
    });
    let (out, rect) = ((700, 500), (20, 30, 600, 358));
    for level in LEVELS {
        hold(&mut enhancer, level);
        let shown = enhance(&stage, &mut enhancer, (&picture, src), out, rect)?;
        let pixel = |x: i32, y: i32| usize::try_from(y * out.0 + x).map(|i| shown[i]);
        let top = out.1 - rect.1 - rect.3;
        for (x, y) in [(19, 300), (620, 300), (300, top - 1), (300, 470)] {
            ensure!(
                pixel(x, y)? == [0, 0, 255, 255],
                "{level:?} drew outside, at {x},{y}"
            );
        }
        for (x, y, wanted) in [
            (300, top, 220),
            (619, top, 220),
            (20, top + 200, 120),
            (20, 469, 120),
            (619, 469, 60),
            (619, top + 200, 60),
            (300, 469, 60),
        ] {
            let [red, green, blue, _] = pixel(x, y)?.map(i32::from);
            // Red is what lies beyond the picture in its texture.
            ensure!(
                [red, green, blue].iter().all(|v| (v - wanted).abs() <= 12),
                "{level:?} at {x},{y}: {red},{green},{blue} for {wanted}"
            );
        }
    }
    Ok(())
}

#[test]
fn the_state_is_put_back() -> Result<()> {
    let Some(stage) = stage()? else { return Ok(()) };
    let gl = &stage.gl;
    let mut enhancer = Enhancer::new(gl)?;
    let picture = grey(SRC, |x, _| u8::try_from(x / 4).unwrap_or(0));
    hold(&mut enhancer, Level::Full);
    let whole = (0, 0, 640, 384);
    enhance(&stage, &mut enhancer, (&picture, SRC), (640, 384), whole)?;
    let source = load(gl, &picture, SRC)?;
    let read = || {
        // SAFETY: the context is current.
        unsafe {
            let mut viewport = [0; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
            let mut all = viewport.to_vec();
            all.extend(
                [
                    glow::CURRENT_PROGRAM,
                    glow::VERTEX_ARRAY_BINDING,
                    glow::ACTIVE_TEXTURE,
                    glow::DRAW_FRAMEBUFFER_BINDING,
                    glow::READ_FRAMEBUFFER_BINDING,
                ]
                .map(|name| gl.get_parameter_i32(name)),
            );
            all.extend(
                [
                    glow::DEPTH_TEST,
                    glow::BLEND,
                    glow::CULL_FACE,
                    glow::STENCIL_TEST,
                    glow::SCISSOR_TEST,
                ]
                .map(|name| i32::from(gl.is_enabled(name))),
            );
            all.extend(
                [
                    glow::IMAGE_BINDING_NAME,
                    glow::IMAGE_BINDING_ACCESS,
                    glow::IMAGE_BINDING_FORMAT,
                ]
                .map(|name| gl.get_parameter_indexed_i32(name, 0)),
            );
            all.extend(
                gl.get_parameter_bool_array::<4>(glow::COLOR_WRITEMASK)
                    .map(i32::from),
            );
            let active = gl.get_parameter_i32(glow::ACTIVE_TEXTURE).cast_unsigned();
            for unit in 0..4 {
                gl.active_texture(glow::TEXTURE0 + unit);
                all.push(gl.get_parameter_i32(glow::TEXTURE_BINDING_2D));
                all.push(gl.get_parameter_i32(glow::SAMPLER_BINDING));
            }
            gl.active_texture(active);
            all
        }
    };
    // SAFETY: the context is current; the names are made here.
    unsafe {
        let make = |size| texture(gl, size, glow::RGBA8);
        for unit in 0..4 {
            let bound = make((8, 8))?;
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, Some(bound));
            gl.bind_sampler(unit, Some(gl.create_sampler().map_err(|e| anyhow!("{e}"))?));
        }
        let image = make((8, 8))?;
        gl.active_texture(glow::TEXTURE0 + 1);
        gl.bind_image_texture(0, Some(image), 0, false, 0, glow::READ_WRITE, glow::RGBA8);
        for name in [glow::DEPTH_TEST, glow::BLEND, glow::CULL_FACE, glow::SCISSOR_TEST] {
            gl.enable(name);
        }
        gl.color_mask(true, false, true, false);
        gl.viewport(3, 4, 50, 60);
    }
    let before = read();
    enhancer.draw(
        gl,
        &Job {
            texture: source,
            src: SRC,
            rect: whole,
            top_first: true,
        },
    )?;
    ensure!(read() == before, "{:?} was {before:?}", read());
    // SAFETY: the context is current.
    ensure!(
        unsafe { gl.get_error() } == glow::NO_ERROR,
        "OpenGL reported an error"
    );
    enhancer.close(gl);
    Ok(())
}

#[test]
fn an_error_of_the_card_ends_the_enhancing_instead_of_showing_nothing() -> Result<()> {
    let Some(stage) = stage()? else { return Ok(()) };
    let gl = &stage.gl;
    let mut enhancer = Enhancer::new(gl)?;
    let source = load(gl, &grey(SRC, |x, _| u8::try_from(x / 4).unwrap_or(0)), SRC)?;
    // A viewport of no size is an error on any card.
    let job = Job {
        texture: source,
        src: SRC,
        rect: (0, 0, -1, -1),
        top_first: true,
    };
    assert!(enhancer.draw(gl, &job).is_err());
    enhancer.close(gl);
    Ok(())
}

#[test]
#[ignore = "a measurement: what this graphics card settles on"]
fn the_card_finds_its_level() -> Result<()> {
    let Some(stage) = stage()? else { return Ok(()) };
    let gl = &stage.gl;
    let src = (1280, 720);
    let picture = grey(src, |x, y| u8::try_from((x * y / 64 + x / 9) % 200).unwrap_or(0));
    let source = load(gl, &picture, src)?;
    let target = texture(gl, (2560, 1440), glow::RGBA8)?;
    let mut enhance = Enhance::default();
    enhance.set_viewer();
    // SAFETY: the context is current; the names are made here.
    unsafe {
        let framebuffer = gl.create_framebuffer().map_err(|e| anyhow!("{e}"))?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(target),
            0,
        );
    }
    let mut last = None;
    for index in 0..600 {
        let started = std::time::Instant::now();
        let shown = enhance.show(
            gl,
            Filter::Smooth,
            &Job {
                texture: source,
                src,
                rect: (0, 0, 2560, 1440),
                top_first: true,
            },
        );
        // SAFETY: the context is current.
        unsafe { gl.finish() };
        let level = match &enhance.enhancer {
            Enhancing::Ready(enhancer) => Some(enhancer.governor.level),
            _ => None,
        };
        if last != Some(level) || started.elapsed().as_millis() > 100 {
            println!(
                "picture {index}: {level:?}, shown {shown}, {:.0?}",
                started.elapsed()
            );
        }
        last = Some(level);
        if !shown {
            break;
        }
    }
    enhance.set(gl, false);
    // SAFETY: the context is current.
    ensure!(
        unsafe { gl.get_error() } == glow::NO_ERROR,
        "OpenGL reported an error"
    );
    Ok(())
}
