//! Explicit before/after comparison. Never updates or approves an old capture.
use image::{ImageReader, Rgba, RgbaImage};
use serde::Serialize;
use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

use super::{direct_directory, read_regular_bounded, valid_run_id, write_png};

pub fn reference(root: &Path, id: &str) -> Result<PathBuf, String> {
    if !valid_run_id(id) {
        return Err("Invalid reference run ID".into());
    }
    direct_directory(&root.join(id))
}
pub(super) fn read_png(path: &Path, size: [u32; 2]) -> Result<RgbaImage, String> {
    // Permit the full supported 4-million-pixel RGBA frame, including PNG
    // overhead, but never stream from a link, FIFO, or unbounded file.
    let bytes = read_regular_bounded(path, 20 * 1024 * 1024)?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(size[0]);
    limits.max_image_height = Some(size[1]);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let im = reader.decode().map_err(|e| e.to_string())?.into_rgba8();
    if im.dimensions() != (size[0], size[1]) {
        return Err("Incompatible resolution".into());
    }
    Ok(im)
}
#[derive(Serialize)]
pub struct Difference {
    pub changed_pixels: u64,
    pub total_pixels: u64,
    pub max_channel_delta: u8,
    pub diff: String,
}
pub fn compare(current: &Path, reference: &Path, size: [u32; 2]) -> Result<Difference, String> {
    let a = read_png(&current.join("actual.png"), size)?;
    let b = read_png(&reference.join("actual.png"), size)?;
    let mut diff = RgbaImage::new(size[0], size[1]);
    let mut changed = 0;
    let mut max_delta = 0;
    for ((a, b), out) in a.pixels().zip(b.pixels()).zip(diff.pixels_mut()) {
        let delta =
            a.0.iter()
                .zip(b.0)
                .map(|(x, y)| x.abs_diff(y))
                .max()
                .unwrap_or(0);
        max_delta = max_delta.max(delta);
        if delta > 0 {
            changed += 1;
            *out = Rgba([255, 0, 180, 255]);
        } else {
            *out = Rgba([a[0] / 3, a[1] / 3, a[2] / 3, 255]);
        }
    }
    write_png(&current.join("diff.png"), diff.as_raw(), size)?;
    Ok(Difference {
        changed_pixels: changed,
        total_pixels: u64::from(size[0]) * u64::from(size[1]),
        max_channel_delta: max_delta,
        diff: "diff.png".into(),
    })
}
