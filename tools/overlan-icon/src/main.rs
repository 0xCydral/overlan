//! Renders the app icon into the files the apps embed.
//!
//! ```text
//! cargo run -p overlan-icon
//! ```
//!
//! Reads `assets/icon/overlan.svg` (large sizes) and `overlan-small.svg`
//! (heavier strokes that stay legible at 32 px and below) and writes, next to
//! them:
//!
//! - `overlan.ico`: every Windows size, each stored as PNG (Vista and later);
//! - `overlan.png`: 256 px, for the Linux menu entry;
//! - `overlan-64.rgba`: 64 px raw RGBA, for the window icon at run time.
//!
//! The outputs are committed, so building the apps never needs this tool.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use resvg::{tiny_skia, usvg};

/// Windows icon sizes; the small artwork is used up to this size.
const ICO_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
const SMALL_MAX: u32 = 32;

fn main() -> Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon");
    let large = load(&dir.join("overlan.svg"))?;
    let small = load(&dir.join("overlan-small.svg"))?;
    let art = |size: u32| if size <= SMALL_MAX { &small } else { &large };

    let mut images = Vec::new();
    for size in ICO_SIZES {
        images.push((size, render(art(size), size)?.encode_png()?));
    }
    write(&dir.join("overlan.ico"), &ico(&images)?)?;
    write(&dir.join("overlan.png"), &render(&large, 256)?.encode_png()?)?;
    write(
        &dir.join("overlan-64.rgba"),
        &unpremultiplied(&render(&large, 64)?),
    )?;
    Ok(())
}

fn load(path: &PathBuf) -> Result<usvg::Tree> {
    let data = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    usvg::Tree::from_data(&data, &usvg::Options::default())
        .with_context(|| format!("invalid SVG {}", path.display()))
}

fn render(tree: &usvg::Tree, size: u32) -> Result<tiny_skia::Pixmap> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).context("empty icon size")?;
    #[allow(clippy::cast_precision_loss)] // icon sizes are tiny
    let scale = size as f32 / tree.size().width();
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap)
}

/// Straight (not premultiplied) RGBA, as window icons expect.
fn unpremultiplied(pixmap: &tiny_skia::Pixmap) -> Vec<u8> {
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

/// An ICO file whose images are PNG streams.
fn ico(images: &[(u32, Vec<u8>)]) -> Result<Vec<u8>> {
    let count = u16::try_from(images.len())?;
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * u32::from(count);
    for (size, png) in images {
        if *size > 256 {
            bail!("ICO images are at most 256 px");
        }
        // 256 is stored as 0.
        let side = u8::try_from(*size % 256)?;
        let len = u32::try_from(png.len())?;
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // color planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += len;
    }
    for (_, png) in images {
        out.extend_from_slice(png);
    }
    Ok(out)
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::write(path, bytes).with_context(|| format!("cannot write {}", path.display()))
}
