//! Turning a bridge hand-over file into a storable image. Runs on a worker
//! thread: decoding a large screenshot can take tens of milliseconds.

use std::fs;
use std::path::Path;

use gtk::gdk_pixbuf::{InterpType, PixbufLoader, prelude::*};
use memora_core::NewImage;

const THUMBNAIL_MAX: i32 = 320;

pub fn prepare(handover: &Path, mime_type: &str) -> std::io::Result<NewImage> {
    let bytes = fs::read(handover);
    let _ = fs::remove_file(handover); // never leave clipboard data in the runtime dir
    Ok(prepare_bytes(bytes?, mime_type))
}

pub fn prepare_bytes(bytes: Vec<u8>, mime_type: &str) -> NewImage {
    let (width, height, thumbnail_png) = match decode(&bytes, mime_type) {
        Some((w, h, t)) => (Some(w), Some(h), t),
        // Undecodable images are still stored and can be copied back.
        None => (None, None, None),
    };
    NewImage {
        bytes,
        mime_type: mime_type.to_string(),
        width,
        height,
        thumbnail_png,
    }
}

fn decode(bytes: &[u8], mime_type: &str) -> Option<(u32, u32, Option<Vec<u8>>)> {
    let loader = PixbufLoader::with_mime_type(mime_type).unwrap_or_else(|_| PixbufLoader::new());
    loader.write(bytes).ok()?;
    loader.close().ok()?;
    let pixbuf = loader.pixbuf()?;
    let (w, h) = (pixbuf.width(), pixbuf.height());
    let scale = (f64::from(THUMBNAIL_MAX) / f64::from(w.max(h))).min(1.0);
    let (tw, th) = (
        ((f64::from(w) * scale).round() as i32).max(1),
        ((f64::from(h) * scale).round() as i32).max(1),
    );
    let thumb = if scale < 1.0 {
        pixbuf.scale_simple(tw, th, InterpType::Bilinear)
    } else {
        Some(pixbuf)
    };
    let png = thumb.and_then(|t| t.save_to_bufferv("png", &[]).ok());
    Some((w as u32, h as u32, png))
}
