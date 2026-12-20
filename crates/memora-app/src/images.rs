//! Turning a bridge hand-over file, clipboard bytes or a copied image file
//! into a storable image. Runs on a worker thread: decoding a large
//! screenshot can take tens of milliseconds.

use std::fs;
use std::path::{Path, PathBuf};

use gtk::gdk_pixbuf::{InterpType, PixbufLoader, prelude::*};
use memora_core::NewImage;

const THUMBNAIL_MAX: i32 = 320;
/// Same limit as clipboard image data.
pub const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// File managers (Nautilus, Thunar, Dolphin…) copy a file as its path or
/// `file://` URI, not its pixels. When the copied text is exactly one image
/// file, returns its path and MIME type, judged by the file extension.
pub fn image_path_in(text: &str) -> Option<(PathBuf, &'static str)> {
    let t = text.trim();
    if t.is_empty() || t.contains('\n') {
        return None; // several files, or ordinary text
    }
    let path = if t.starts_with("file://") {
        gtk::glib::filename_from_uri(t).ok()?.0
    } else if t.starts_with('/') {
        PathBuf::from(t)
    } else {
        return None;
    };
    let mime = image_mime_for(&path)?;
    Some((path, mime))
}

fn image_mime_for(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jpe" | "jfif" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "svg" | "svgz" => "image/svg+xml",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "jxl" => "image/jxl",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

/// Reads and decodes a copied image file. `None` when it is missing, not a
/// regular file, empty, over the limit or not decodable on this system:
/// the caller then keeps the path as text, as before.
pub fn load_file(path: &Path, mime_type: &str) -> Option<NewImage> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let image = prepare_bytes(fs::read(path).ok()?, mime_type);
    image.width.is_some().then_some(image)
}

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

#[cfg(test)]
mod tests {
    use super::image_path_in;

    #[test]
    fn finds_single_image_files() {
        let p = |t| image_path_in(t).map(|(p, m)| (p.to_string_lossy().into_owned(), m));
        assert_eq!(
            p("/tmp/sc1.png"),
            Some(("/tmp/sc1.png".into(), "image/png"))
        );
        assert_eq!(
            p("/home/u/Downloads/71-مهرشاد.JPG\n"),
            Some(("/home/u/Downloads/71-مهرشاد.JPG".into(), "image/jpeg"))
        );
        assert_eq!(
            p("file:///home/u/My%20Logo.webp\r\n"),
            Some(("/home/u/My Logo.webp".into(), "image/webp"))
        );
        assert_eq!(p("/x/a.svg").unwrap().1, "image/svg+xml");
        assert_eq!(p("/x/a.heic").unwrap().1, "image/heic");
        // Not a single local image file: stays text.
        assert_eq!(p("/x/a.png\n/x/b.png"), None);
        assert_eq!(p("/x/report.pdf"), None);
        assert_eq!(p("see /x/a.png"), None);
        assert_eq!(p("https://example.com/a.png"), None);
        assert_eq!(p("relative/a.png"), None);
    }
}
