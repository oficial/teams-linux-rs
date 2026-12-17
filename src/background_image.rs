//! Local background images for camera calls. Images are decoded locally,
//! cropped to cover the 16:9 camera frame and copied to the user's data folder
//! under a content hash. Nothing is uploaded or logged beyond the local copy id.

use crate::i18n::tr;
use iced::widget::image::Handle;
use image_codec::ImageFormat;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

pub const IMAGE_WIDTH: u32 = crate::background_blur::FRAME_WIDTH;
pub const IMAGE_HEIGHT: u32 = crate::background_blur::FRAME_HEIGHT;
const THUMB_WIDTH: u32 = 160;
const THUMB_HEIGHT: u32 = 90;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_DIMENSION: u32 = 16_384;
const MAX_PIXELS: u64 = 64 * 1024 * 1024;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static IMAGE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct BackgroundImage {
    /// Process-local identity so GPU backends only re-upload when the image changes.
    pub id: u64,
    pub width: u32,
    pub height: u32,
    /// RGBA pixels already cover-cropped to `width x height`.
    pub rgba: Arc<[u8]>,
    pub thumbnail: Handle,
}

#[derive(Clone)]
pub struct PickedBackground {
    /// File name of the local copy inside the backgrounds folder.
    pub stored: String,
    /// Original file name, sanitized for display only.
    pub name: String,
    pub image: BackgroundImage,
}

pub(crate) fn valid_stored_id(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with('.')
        && !value.contains("..")
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

pub(crate) fn sanitize_display_name(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > 200
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['/', '\\'])
    {
        return None;
    }
    Some(trimmed.to_owned())
}

pub(crate) fn store_dir() -> Result<PathBuf, String> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .map(|home| home.join(".local/share"))
        })
        .ok_or_else(|| tr("Could not locate the local data folder.").to_owned())?;
    Ok(backgrounds_dir_from(&base))
}

fn backgrounds_dir_from(data_home: &Path) -> PathBuf {
    data_home.join("teams-linux-rs/backgrounds")
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path)
        .map_err(|_| tr("Could not read the selected background image.").to_owned())?;
    let size = file
        .metadata()
        .map_err(|_| tr("Could not read the selected background image.").to_owned())?
        .len();
    if size > MAX_BYTES as u64 {
        return Err(tr("The background image is larger than 32 MB.").into());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| tr("Could not read the selected background image.").to_owned())?;
    if bytes.len() > MAX_BYTES {
        return Err(tr("The background image is larger than 32 MB.").into());
    }
    Ok(bytes)
}

fn detected_extension(bytes: &[u8]) -> Result<&'static str, String> {
    let reader = image_codec::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| tr("The background image is invalid.").to_owned())?;
    match reader.format() {
        Some(ImageFormat::Png) => Ok("png"),
        Some(ImageFormat::Jpeg) => Ok("jpg"),
        Some(ImageFormat::WebP) => Ok("webp"),
        Some(ImageFormat::Bmp) => Ok("bmp"),
        Some(ImageFormat::Gif) => Ok("gif"),
        Some(ImageFormat::Tiff) => Ok("tiff"),
        _ => Err(tr("The background image must be PNG, JPEG, WebP, BMP, GIF or TIFF.").into()),
    }
}

/// Center-crops to the 16:9 frame ratio and resizes to the camera frame. The
/// crop keeps the image's proportions (cover), never stretching it.
fn cover_rgba(source: &image_codec::RgbaImage) -> image_codec::RgbaImage {
    let (width, height) = source.dimensions();
    let target_ratio = f64::from(IMAGE_WIDTH) / f64::from(IMAGE_HEIGHT);
    let source_ratio = f64::from(width) / f64::from(height);
    let (crop_width, crop_height) = if source_ratio > target_ratio {
        (
            ((f64::from(height) * target_ratio).round() as u32).clamp(1, width),
            height,
        )
    } else {
        (
            width,
            ((f64::from(width) / target_ratio).round() as u32).clamp(1, height),
        )
    };
    let left = (width - crop_width) / 2;
    let top = (height - crop_height) / 2;
    let cropped = if crop_width == width && crop_height == height {
        source.clone()
    } else {
        image_codec::imageops::crop_imm(source, left, top, crop_width, crop_height).to_image()
    };
    if cropped.width() == IMAGE_WIDTH && cropped.height() == IMAGE_HEIGHT {
        cropped
    } else {
        image_codec::imageops::resize(
            &cropped,
            IMAGE_WIDTH,
            IMAGE_HEIGHT,
            image_codec::imageops::FilterType::Triangle,
        )
    }
}

fn load_from_bytes(bytes: &[u8]) -> Result<BackgroundImage, String> {
    if bytes.len() > MAX_BYTES {
        return Err(tr("The background image is larger than 32 MB.").into());
    }
    detected_extension(bytes)?;
    let dimensions_reader = || {
        image_codec::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|_| tr("The background image is invalid.").to_owned())
    };
    let (width, height) = dimensions_reader()?
        .into_dimensions()
        .map_err(|_| tr("Could not decode the background image.").to_owned())?;
    if width == 0
        || height == 0
        || width > MAX_DIMENSION
        || height > MAX_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return Err(tr("The background image is too large. Use an image up to 64 megapixels.").into());
    }
    let mut reader = dimensions_reader()?;
    let mut limits = image_codec::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    reader.limits(limits);
    // GIF decodes its first frame here; animations are not played.
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| tr("Could not decode the background image.").to_owned())?;
    let orientation = {
        use image_codec::ImageDecoder;
        decoder
            .orientation()
            .unwrap_or(image_codec::metadata::Orientation::NoTransforms)
    };
    let mut decoded = image_codec::DynamicImage::from_decoder(decoder)
        .map_err(|_| tr("Could not decode the background image.").to_owned())?;
    // Phone photos often rely on EXIF orientation; honor it before the cover crop.
    decoded.apply_orientation(orientation);
    let decoded = decoded.to_rgba8();
    let cover = cover_rgba(&decoded);
    drop(decoded);
    let thumbnail = image_codec::imageops::resize(
        &cover,
        THUMB_WIDTH,
        THUMB_HEIGHT,
        image_codec::imageops::FilterType::Triangle,
    );
    Ok(BackgroundImage {
        id: IMAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed),
        width: IMAGE_WIDTH,
        height: IMAGE_HEIGHT,
        rgba: Arc::from(cover.into_raw().into_boxed_slice()),
        thumbnail: Handle::from_rgba(
            THUMB_WIDTH,
            THUMB_HEIGHT,
            thumbnail.into_raw(),
        ),
    })
}

fn write_stored_in(dir: &Path, id: &str, bytes: &[u8]) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|_| tr("Could not save the background image.").to_owned())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|_| tr("Could not save the background image.").to_owned())?;
    }
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = dir.join(format!(".background-{}-{sequence}.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let write = || -> std::io::Result<()> {
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, dir.join(id))
    };
    if write().is_err() {
        let _ = fs::remove_file(&temp);
        return Err(tr("Could not save the background image.").to_owned());
    }
    Ok(())
}

fn import_into_dir(dir: &Path, path: &Path) -> Result<PickedBackground, String> {
    let bytes = read_bounded(path)?;
    let image = load_from_bytes(&bytes)?;
    let extension = detected_extension(&bytes)?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let stored = format!("{digest}.{extension}");
    write_stored_in(dir, &stored, &bytes)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(sanitize_display_name)
        .unwrap_or_else(|| tr("Background image").to_owned());
    Ok(PickedBackground {
        stored,
        name,
        image,
    })
}

fn load_stored_from_dir(dir: &Path, id: &str) -> Result<BackgroundImage, String> {
    if !valid_stored_id(id) {
        return Err(tr("Could not load the background image.").into());
    }
    let bytes = read_bounded(&dir.join(id.trim()))
        .map_err(|_| tr("Could not load the background image.").to_owned())?;
    load_from_bytes(&bytes).map_err(|_| tr("Could not load the background image.").to_owned())
}

pub fn import_from_path(path: &Path) -> Result<PickedBackground, String> {
    import_into_dir(&store_dir()?, path)
}

pub fn load_stored(id: &str) -> Result<BackgroundImage, String> {
    load_stored_from_dir(&store_dir()?, id)
}

pub fn remove_stored(id: &str) {
    if !valid_stored_id(id) {
        return;
    }
    if let Ok(dir) = store_dir() {
        let _ = fs::remove_file(dir.join(id.trim()));
    }
}

pub fn pick_and_import() -> Result<Option<PickedBackground>, String> {
    let Some(path) = crate::images::choose_file_with_title(
        tr("Choose a background image"),
        tr("Use image"),
    )?
    else {
        return Ok(None);
    };
    import_from_path(&path).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(image: &image_codec::RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), format)
            .expect("encode test image");
        bytes
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "teams-linux-rs-{label}-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn background_image_covers_frame_without_distortion() {
        // Tall square-ratio image: top/bottom red, middle green. A 16:9 cover
        // crop must keep the center band and discard the outer red bands.
        let mut source = image_codec::RgbaImage::from_pixel(200, 200, image_codec::Rgba([220, 10, 10, 255]));
        for y in 90..110 {
            for x in 0..200 {
                source.put_pixel(x, y, image_codec::Rgba([20, 200, 30, 255]));
            }
        }
        let cover = cover_rgba(&source);
        assert_eq!(cover.dimensions(), (IMAGE_WIDTH, IMAGE_HEIGHT));
        assert_eq!(cover.get_pixel(IMAGE_WIDTH / 2, IMAGE_HEIGHT / 2).0, [20, 200, 30, 255]);
        // The top/bottom red bands remain at the edges, not stretched away.
        assert_eq!(cover.get_pixel(0, 0).0, [220, 10, 10, 255]);
        assert_eq!(cover.get_pixel(IMAGE_WIDTH - 1, IMAGE_HEIGHT - 1).0, [220, 10, 10, 255]);

        let mut wide = image_codec::RgbaImage::from_pixel(200, 100, image_codec::Rgba([10, 20, 220, 255]));
        for y in 0..100 {
            for x in 95..105 {
                wide.put_pixel(x, y, image_codec::Rgba([250, 250, 10, 255]));
            }
        }
        let cover = cover_rgba(&wide);
        assert_eq!(cover.dimensions(), (IMAGE_WIDTH, IMAGE_HEIGHT));
        assert_eq!(cover.get_pixel(IMAGE_WIDTH / 2, 0).0, [250, 250, 10, 255]);
    }

    #[test]
    fn background_image_roundtrips_through_local_copy() {
        let dir = temp_dir("backgrounds");
        let source_path = dir.join("my background.png");
        let mut source = image_codec::RgbaImage::from_pixel(64, 36, image_codec::Rgba([0, 0, 0, 255]));
        for y in 0..18 {
            for x in 0..36 {
                source.put_pixel(x, y, image_codec::Rgba([240, 120, 30, 255]));
            }
        }
        fs::write(&source_path, encode(&source, ImageFormat::Png)).unwrap();
        let store = backgrounds_dir_from(&dir.join("data"));

        let picked = import_into_dir(&store, &source_path).unwrap();
        assert_eq!(picked.name, "my background.png");
        assert!(valid_stored_id(&picked.stored));
        assert!(picked.stored.ends_with(".png"));
        assert_eq!(picked.image.width, IMAGE_WIDTH);
        assert_eq!(picked.image.height, IMAGE_HEIGHT);

        let loaded = load_stored_from_dir(&store, &picked.stored).unwrap();
        assert_eq!(loaded.width, IMAGE_WIDTH);
        assert_eq!(loaded.height, IMAGE_HEIGHT);
        assert_eq!(loaded.rgba.len(), (IMAGE_WIDTH * IMAGE_HEIGHT * 4) as usize);

        // Re-importing the same bytes reuses the same content hash.
        let again = import_into_dir(&store, &source_path).unwrap();
        assert_eq!(again.stored, picked.stored);

        let stored_path = store.join(&picked.stored);
        fs::remove_file(&stored_path).unwrap();
        assert!(!stored_path.exists());
        assert!(load_stored_from_dir(&store, &picked.stored).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn background_image_accepts_common_formats() {
        let rgb = image_codec::RgbImage::from_pixel(40, 30, image_codec::Rgb([90, 160, 210]));
        let rgba = image_codec::RgbaImage::from_pixel(40, 30, image_codec::Rgba([90, 160, 210, 255]));
        for format in [ImageFormat::Jpeg, ImageFormat::WebP, ImageFormat::Bmp] {
            let mut bytes = Vec::new();
            rgb.write_to(&mut Cursor::new(&mut bytes), format)
                .unwrap_or_else(|error| panic!("{format:?} encode: {error}"));
            let image = load_from_bytes(&bytes)
                .unwrap_or_else(|error| panic!("{format:?} should decode: {error}"));
            assert_eq!((image.width, image.height), (IMAGE_WIDTH, IMAGE_HEIGHT));
            assert_eq!(image.rgba.len(), (IMAGE_WIDTH * IMAGE_HEIGHT * 4) as usize);
        }
        // GIF uses the first frame (here a single frame in palette format).
        let bytes = encode(&rgba, ImageFormat::Gif);
        let image = load_from_bytes(&bytes).expect("GIF should decode its first frame");
        assert_eq!((image.width, image.height), (IMAGE_WIDTH, IMAGE_HEIGHT));
        assert_eq!(image.rgba.len(), (IMAGE_WIDTH * IMAGE_HEIGHT * 4) as usize);
    }

    #[test]
    fn invalid_or_oversized_background_images_are_rejected() {
        assert!(load_from_bytes(b"not an image").is_err());
        assert!(load_from_bytes(&vec![0u8; MAX_BYTES + 1]).is_err());
        assert!(!valid_stored_id("../outside.png"));
        assert!(!valid_stored_id("nested/file.png"));
        assert!(sanitize_display_name("bad\nname").is_none());
    }
}
