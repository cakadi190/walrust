//! Photos and files on disk. Everything received is untrusted: names, types and content.
use crate::lang::t;
use crate::model::{Kind, Media, Picture};
use crate::say;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use std::io::{self, BufRead, Cursor, Seek};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Longest side of a photo we send, like WhatsApp's standard quality.
/// The longest side and the JPEG quality of photos that are sent: to save data, the usual
/// one, and the best.
pub const QUALITIES: [(u32, u8); 3] = [(1024, 68), (1600, 82), (3200, 90)];
const THUMBNAIL_SIDE: u32 = 72;

/// Photos of up to about 40 megapixels.
pub(crate) fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_000);
    limits.max_image_height = Some(16_000);
    limits.max_alloc = Some(160 << 20);
    limits
}

pub fn decode(source: impl BufRead + Seek) -> image::ImageResult<DynamicImage> {
    let mut reader = ImageReader::new(source).with_guessed_format()?;
    reader.limits(limits());
    let mut decoder = reader.into_decoder()?;
    // `from_decoder` checks the sides but not this: a small file can ask for gigabytes.
    if decoder.total_bytes() > limits().max_alloc.unwrap_or(u64::MAX) {
        let kind = image::error::LimitErrorKind::InsufficientMemory;
        let error = image::error::LimitError::from_kind(kind);
        return Err(image::ImageError::Limits(error));
    }
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// Makes `image` smaller if a side is longer than `side`.
fn shrink(image: DynamicImage, side: u32) -> DynamicImage {
    if image.width().max(image.height()) <= side {
        return image;
    }
    // Quickly to about the size, then carefully: the quick way alone looks jagged.
    let near = match image.width().max(image.height()) > side * 3 {
        true => image.thumbnail(side * 2, side * 2),
        false => image,
    };
    near.resize(side, side, image::imageops::FilterType::CatmullRom)
}

/// Transparent parts become white, as in WhatsApp.
fn flatten(image: DynamicImage) -> image::RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let rgba = image.into_rgba8();
    image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let over = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
        image::Rgb([over(r), over(g), over(b)])
    })
}

fn picture(row: i64, image: DynamicImage, side: u32) -> Picture {
    let rgb = flatten(shrink(image, side));
    Picture {
        row,
        width: rgb.width(),
        height: rgb.height(),
        rgb: rgb.into_raw(),
        preview: false,
        full: false,
    }
}

pub fn load(row: i64, path: &Path, side: u32) -> Option<Picture> {
    let file = std::fs::File::open(path).ok()?;
    let image = decode(io::BufReader::new(file)).ok()?;
    Some(picture(row, image, side))
}

/// Pictures from the clipboard and the camera wait here, as files, until they are sent.
#[cfg(windows)]
fn pasted() -> PathBuf {
    std::env::temp_dir().join("walrust-tempel")
}

/// Not `/tmp`, which everyone on the PC shares.
#[cfg(not(windows))]
fn pasted() -> PathBuf {
    let set = |name| std::env::var_os(name).map(PathBuf::from);
    let own = set("XDG_RUNTIME_DIR")
        .filter(|p| p.is_absolute())
        .or_else(|| Some(set("HOME")?.join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    own.join("walrust-tempel")
}

/// Makes the folder above, for nobody but the user.
fn make_pasted(folder: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// Nothing pasted should outlive the app.
pub fn forget_pasted() {
    let _ = std::fs::remove_dir_all(pasted());
}

/// Files on the clipboard, or a picture on it as a file. Text is left to the text field.
pub fn paste() -> Option<Vec<PathBuf>> {
    let mut clipboard = arboard::Clipboard::new().ok()?;
    if let Ok(files) = clipboard.get().file_list()
        && !files.is_empty()
    {
        return Some(files);
    }
    // Spreadsheets offer a picture of the text too.
    if clipboard.get_text().is_ok_and(|t| !t.is_empty()) {
        return None;
    }
    let found = clipboard.get_image().ok()?;
    let (width, height) = (found.width as u32, found.height as u32);
    let image = image::RgbaImage::from_raw(width, height, found.bytes.into_owned())?;
    let path = unused("Tempelan", "png")?;
    image.save(&path).ok()?;
    Some(vec![path])
}

/// Linux serves the clipboard from the program that filled it, so it has to stay.
static CLIPBOARD: std::sync::Mutex<Option<arboard::Clipboard>> = std::sync::Mutex::new(None);

/// Puts the picture in this file on the clipboard.
pub fn copy_image(path: &Path) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    // Upright, and within the limits for files of strangers.
    let image = decode(io::BufReader::new(file)).map_err(|e| e.to_string())?;
    let image = image.into_rgba8();
    let data = arboard::ImageData {
        width: image.width() as usize,
        height: image.height() as usize,
        bytes: image.into_raw().into(),
    };
    let mut kept = CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner());
    if kept.is_none() {
        *kept = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    let clipboard = kept.as_mut().ok_or("no clipboard")?;
    clipboard.set_image(data).map_err(|e| e.to_string())
}

/// A new name in the folder of what waits to be sent.
fn unused(name: &str, extension: &str) -> Option<PathBuf> {
    let folder = pasted();
    make_pasted(&folder).ok()?;
    (1..)
        .map(|n| folder.join(format!("{name} {n}.{extension}")))
        .find(|path| !path.exists())
}

/// A photo from the camera as a file, until it is sent.
pub fn keep_shot(image: &image::RgbImage) -> Option<PathBuf> {
    let path = unused("Foto", "jpg")?;
    let mut file = io::BufWriter::new(std::fs::File::create(&path).ok()?);
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 90);
    image.write_with_encoder(encoder).ok()?;
    Some(path)
}

/// How a file is sent when it is to be shown in the chat.
pub fn shown_as(path: &Path) -> Kind {
    match extension(&file_name(path)).as_str() {
        "jpg" | "jpeg" | "png" | "webp" => Kind::Image,
        "mp4" => Kind::Video,
        end if SOUNDS.contains(&end) => Kind::Audio,
        _ => Kind::Document,
    }
}

/// Stands in for a video without a preview.
pub fn dark(row: i64) -> Picture {
    Picture {
        row,
        width: 1,
        height: 1,
        rgb: vec![40, 44, 50],
        preview: false,
        full: false,
    }
}

/// A profile photo, for beside a name.
pub fn load_avatar(jpeg: &[u8]) -> Option<Picture> {
    let image = decode(Cursor::new(jpeg)).ok()?;
    Some(picture(0, image, 128))
}

/// The middle of a photo as WhatsApp takes it for a profile.
pub fn profile_photo(file: &Path) -> Result<Vec<u8>, String> {
    let read = std::fs::read(file).map_err(|e| say!("Foto tidak bisa dibaca: {e}", e))?;
    let image = decode(Cursor::new(read)).map_err(|_| t("File ini bukan foto.").to_string())?;
    let side = image.width().min(image.height());
    let (x, y) = ((image.width() - side) / 2, (image.height() - side) / 2);
    let image = image.to_rgb8();
    let square = image::imageops::crop_imm(&image, x, y, side, side).to_image();
    let small = shrink(DynamicImage::ImageRgb8(square), 640).into_rgb8();
    jpeg(&small, 88).map_err(|e| say!("Foto tidak bisa disiapkan: {e}", e))
}

/// Saves the photo `from` as a JPEG with sides of at most `side`.
pub fn save_smaller(from: &Path, to: &Path, side: u32) -> Result<(), String> {
    let image = std::fs::read(from).map_err(|e| say!("Foto tidak bisa dibaca: {e}", e))?;
    let image = decode(Cursor::new(image)).map_err(|_| t("File ini bukan foto.").to_string())?;
    let small = jpeg(&shrink(image, side).into_rgb8(), 85);
    let saved = small.map_err(|e| e.to_string());
    let saved = saved.and_then(|small| std::fs::write(to, small).map_err(|e| e.to_string()));
    saved.map_err(|e| say!("Foto tidak bisa disimpan: {e}", e))
}

pub fn load_bytes(bytes: &[u8], side: u32) -> Option<Picture> {
    let image = decode(Cursor::new(bytes)).ok()?;
    Some(picture(0, image, side))
}

pub fn load_thumbnail(row: i64, jpeg: &[u8]) -> Option<Picture> {
    let image = decode(Cursor::new(jpeg)).ok()?;
    Some(Picture {
        preview: true,
        ..picture(row, image, 200)
    })
}

fn jpeg(image: &image::RgbImage, quality: u8) -> image::ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality).encode_image(image)?;
    Ok(out)
}

/// The picture of a page for the card below its link, and its size.
pub fn card_photo(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let rgb = flatten(shrink(decode(Cursor::new(bytes)).ok()?, 800));
    // Dots that count visits, not pictures.
    if rgb.width() < 40 || rgb.height() < 40 {
        return None;
    }
    Some((jpeg(&rgb, 80).ok()?, rgb.width(), rgb.height()))
}

/// Width and height, without decoding the rest.
pub fn size_of(picture: &[u8]) -> Option<(u32, u32)> {
    let reader = ImageReader::new(Cursor::new(picture)).with_guessed_format();
    reader.ok()?.into_dimensions().ok()
}

/// The same picture for the message itself, which must stay small.
pub fn card_thumbnail(card: &[u8]) -> Option<Vec<u8>> {
    let small = shrink(decode(Cursor::new(card)).ok()?, 192).into_rgb8();
    jpeg(&small, 60).ok()
}

/// A picture that is kept with its message instead of in a file.
pub fn map_photo(map: Picture) -> Option<Vec<u8>> {
    let map = image::RgbImage::from_raw(map.width, map.height, map.rgb)?;
    jpeg(&map, 78).ok()
}

pub fn load_card(row: i64, jpeg: &[u8], side: u32) -> Option<Picture> {
    Some(picture(row, decode(Cursor::new(jpeg)).ok()?, side))
}

/// A photo ready to be sent: smaller, upright, and without the location and camera
/// details that the original file may hold. The file goes into `folder`.
pub fn prepare_photo(folder: &Path, source: &Path, quality: i32) -> Result<Media, String> {
    let (side, quality) = QUALITIES[quality.clamp(0, 2) as usize];
    let shown = || file_name(source);
    let file = std::fs::File::open(source).map_err(|e| format!("{}: {e}", shown()))?;
    let image = decode(io::BufReader::new(file))
        .map_err(|_| say!("{name} bukan foto yang bisa dibaca.", name = shown()))?;
    let rgb = flatten(shrink(image, side));
    let failed = |_| say!("{name} tidak bisa diproses.", name = shown());
    let bytes = jpeg(&rgb, quality).map_err(failed)?;
    let (width, height) = rgb.dimensions();
    let small = shrink(DynamicImage::ImageRgb8(rgb), THUMBNAIL_SIDE).into_rgb8();
    let thumbnail = jpeg(&small, 60).map_err(failed)?;
    let (name, path) = new_file(folder, "", "image/jpeg").map_err(|e| e.to_string())?;
    std::fs::write(path, &bytes).map_err(|e| say!("Foto tidak bisa disimpan: {e}", e))?;
    Ok(Media {
        name: String::new(),
        mime: "image/jpeg".into(),
        size: bytes.len() as u64,
        width,
        height,
        file: name,
        thumbnail,
        ..Media::default()
    })
}

/// Larger videos have to go as documents.
const MAX_VIDEO: u64 = 100 << 20;

/// A copy of an MP4 video, sent as it is.
pub fn prepare_video(folder: &Path, source: &Path) -> Result<Media, String> {
    let shown = file_name(source);
    let failed = |e: io::Error| format!("{shown}: {e}");
    let size = std::fs::metadata(source).map_err(failed)?.len();
    if size == 0 || size > MAX_VIDEO {
        return Err(say!(
            "{shown} lebih besar dari 100 MB. Kirim sebagai dokumen.",
            shown
        ));
    }
    let probed = crate::video::probe(source).unwrap_or_default();
    let thumbnail = image::load_from_memory(&probed.picture)
        .ok()
        .and_then(|i| jpeg(&flatten(shrink(i, THUMBNAIL_SIDE * 2)), 60).ok())
        .unwrap_or_default();
    let mime = "video/mp4";
    let (file, path) = new_file(folder, "", mime).map_err(failed)?;
    if let Err(e) = std::fs::copy(source, &path) {
        delete(folder, &file);
        return Err(failed(e));
    }
    Ok(Media {
        mime: mime.into(),
        size,
        width: probed.width,
        height: probed.height,
        seconds: probed.seconds,
        file,
        thumbnail,
        ..Media::default()
    })
}

/// Kinds of sound that phones play in the chat.
pub const SOUNDS: [&str; 6] = ["mp3", "m4a", "aac", "ogg", "opus", "amr"];

/// A copy of a sound file, sent as it is. Without a drawing it is no voice message.
pub fn prepare_audio(folder: &Path, source: &Path) -> Result<Media, String> {
    let shown = file_name(source);
    let failed = |e: io::Error| format!("{shown}: {e}");
    let size = std::fs::metadata(source).map_err(failed)?.len();
    let end = extension(&shown);
    if size == 0 || size > MAX_VIDEO || !SOUNDS.contains(&end.as_str()) {
        return prepare_document(folder, source);
    }
    let mime = match end.as_str() {
        "mp3" => "audio/mpeg",
        "ogg" | "opus" => "audio/ogg; codecs=opus",
        "amr" => "audio/amr",
        "aac" => "audio/aac",
        _ => "audio/mp4",
    };
    let (file, path) = new_file(folder, "", mime).map_err(failed)?;
    if let Err(e) = std::fs::copy(source, &path) {
        delete(folder, &file);
        return Err(failed(e));
    }
    Ok(Media {
        mime: mime.into(),
        size,
        seconds: crate::voice::length(source).unwrap_or(0),
        file,
        ..Media::default()
    })
}

/// What a photo or video looks like before it is sent.
pub fn preview(file: &Path, kind: Kind, side: u32) -> Option<Picture> {
    match kind {
        Kind::Video => load_bytes(&crate::video::probe(file).ok()?.picture, side),
        _ => load(0, file, side),
    }
}

/// The drawing of a voice message takes the place of a thumbnail.
pub fn prepare_voice(folder: &Path, voice: crate::model::Voice) -> io::Result<Media> {
    let mime = "audio/ogg; codecs=opus";
    let (file, path) = new_file(folder, "", mime)?;
    std::fs::write(&path, &voice.ogg)?;
    Ok(Media {
        mime: mime.into(),
        size: voice.ogg.len() as u64,
        seconds: voice.seconds,
        thumbnail: voice.waveform,
        file,
        ..Media::default()
    })
}

/// A copy of any file, so it can still be sent if the original changes or disappears.
pub fn prepare_document(folder: &Path, source: &Path) -> Result<Media, String> {
    let name = file_name(source);
    let failed = |e: io::Error| format!("{name}: {e}");
    let size = std::fs::metadata(source).map_err(failed)?.len();
    if size == 0 || size > MAX_FILE {
        return Err(say!("{name} kosong atau lebih besar dari 2 GB.", name));
    }
    let mime = mime(&name);
    let (file, path) = new_file(folder, &name, mime).map_err(failed)?;
    if let Err(e) = std::fs::copy(source, &path) {
        delete(folder, &file);
        return Err(failed(e));
    }
    Ok(Media {
        mime: mime.into(),
        size,
        file,
        name,
        seconds: match mime == "application/pdf" {
            true => crate::pdf::pages(&path),
            false => 0,
        },
        ..Media::default()
    })
}

/// The same file once more under another name, so each message can delete its own.
/// Takes no extra space where the drive supports that.
pub fn duplicate(folder: &Path, media: &Media) -> io::Result<String> {
    let from = folder.join(&media.file);
    if media.file.is_empty() || !from.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let (name, path) = new_file(folder, &media.name, &media.mime)?;
    let _ = std::fs::remove_file(&path);
    if std::fs::hard_link(&from, &path).is_err()
        && let Err(e) = std::fs::copy(&from, &path)
    {
        delete(folder, &name);
        return Err(e);
    }
    Ok(name)
}

/// WhatsApp's own limit.
pub const MAX_FILE: u64 = 2 << 30;

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// Common types only; for the rest WhatsApp goes by the name.
fn mime(name: &str) -> &'static str {
    match extension(name).as_str() {
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

pub fn extension(name: &str) -> String {
    let end = name.rsplit_once('.').map_or("", |(_, end)| end);
    end.to_lowercase()
}

/// The user's folder for downloads, wherever they moved it to.
#[cfg(windows)]
pub fn downloads() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    // SAFETY: on success Windows wrote a string that is ours to free, once it is copied.
    let folder = unsafe {
        let found = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let folder = found.to_string();
        CoTaskMemFree(Some(found.as_ptr().cast_const().cast()));
        PathBuf::from(folder.ok()?)
    };
    folder.is_dir().then_some(folder)
}

#[cfg(target_os = "linux")]
pub use crate::files::downloads;

/// Linux has no mark for this; received files are never made executable.
#[cfg(target_os = "linux")]
pub fn mark_untrusted(_: &Path) {}

/// Opens a received file, or its folder if opening it could run something.
#[cfg(target_os = "linux")]
pub fn open(path: &Path) -> io::Result<()> {
    if opens_directly(&file_name(path)) {
        return open::that_detached(path);
    }
    crate::files::reveal(path)
}

/// `name` in `folder`, then with a number behind it.
fn names(folder: &Path, name: &str) -> impl Iterator<Item = PathBuf> {
    let (stem, end) = match name.rsplit_once('.') {
        Some((stem, end)) if !stem.is_empty() => (stem, format!(".{end}")),
        _ => (name, String::new()),
    };
    (1..).map(move |i| match i {
        1 => folder.join(name),
        i => folder.join(format!("{stem} ({i}){end}")),
    })
}

/// A name in `folder` that nothing has yet.
pub fn free_name(folder: &Path, name: &str) -> PathBuf {
    let free = names(folder, name).find(|path| !path.exists());
    free.unwrap_or_else(|| folder.join(name))
}

/// Copies a file into `folder` under a name that nothing has yet. One that is there already
/// is not copied again: then the second value is `false`.
pub fn keep(file: &Path, folder: &Path, name: &str) -> io::Result<(PathBuf, bool)> {
    // Photos of an album were often sent in the same second, so they want the same name.
    static ONE_BY_ONE: Mutex<()> = Mutex::new(());
    let _turn = ONE_BY_ONE.lock();
    for path in names(folder, name) {
        if !path.exists() {
            std::fs::copy(file, &path)?;
            return Ok((path, true));
        }
        if same(file, &path).unwrap_or(false) {
            return Ok((path, false));
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Whether both files hold the same.
fn same(a: &Path, b: &Path) -> io::Result<bool> {
    let (a, b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let mut a = io::BufReader::with_capacity(1 << 16, a);
    let mut b = io::BufReader::with_capacity(1 << 16, b);
    loop {
        let (x, y) = (a.fill_buf()?, b.fill_buf()?);
        let n = x.len().min(y.len());
        if n == 0 || x[..n] != y[..n] {
            return Ok(x.is_empty() && y.is_empty());
        }
        a.consume(n);
        b.consume(n);
    }
}

/// Whether a received file may be opened with a click. Programs, scripts, shortcuts and
/// documents with macros are only shown in their folder.
pub fn opens_directly(name: &str) -> bool {
    const SAFE: [&str; 27] = [
        "pdf", "txt", "log", "md", "csv", "rtf", "docx", "xlsx", "pptx", "odt", "ods", "odp",
        "epub", "jpg", "jpeg", "png", "gif", "webp", "heic", "mp3", "ogg", "wav", "mp4", "mov",
        "m4a", "3gp", "webm",
    ];
    SAFE.contains(&extension(name).as_str())
}

/// Without what cannot be seen, or turns the reading around to disguise the type.
pub fn visible(name: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    };
    name.chars().filter(|&c| !hidden(c)).collect()
}

/// A name Windows accepts, that cannot leave its folder or disguise its type.
pub fn safe_name(name: &str) -> String {
    let clean: String = visible(name)
        .chars()
        .map(|c| if r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    let (stem, end) = match clean.rsplit_once('.') {
        Some((stem, end)) if end.chars().count() <= 10 => (stem, Some(end)),
        _ => (clean, None),
    };
    // Linux allows 255 bytes for a name, which is fewer than 80 characters can take.
    let stem: String = stem
        .char_indices()
        .take(80)
        .take_while(|(at, c)| at + c.len_utf8() <= 200)
        .map(|(_, c)| c)
        .collect();
    // Windows drops these at the end, which could leave another type than was shown.
    let mut stem = stem.trim_end_matches([' ', '.']).to_owned();
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_uppercase();
    let numbered =
        device.chars().count() == 4 && (device.starts_with("COM") || device.starts_with("LPT"));
    if stem.is_empty()
        || numbered
        || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&device.as_str())
    {
        stem.insert(0, '_');
    }
    match end {
        Some(end) => format!("{stem}.{end}"),
        None => stem,
    }
}

/// An unused place in `folder`: its name there and its full path. A document keeps its
/// name inside a folder of its own; a photo has none.
pub fn new_file(folder: &Path, name: &str, mime: &str) -> io::Result<(String, PathBuf)> {
    std::fs::create_dir_all(folder)?;
    let mut time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    loop {
        let relative = if name.is_empty() {
            let end = match mime {
                "image/png" => "png",
                "image/webp" => "webp",
                "video/3gpp" => "3gp",
                m if m.starts_with("video/") => "mp4",
                m if m.starts_with("audio/ogg") => "ogg",
                "audio/mpeg" => "mp3",
                "audio/wav" | "audio/x-wav" => "wav",
                m if m.starts_with("audio/") => "m4a",
                _ => "jpg",
            };
            format!("{time:x}.{end}")
        } else {
            format!("{time:x}/{}", safe_name(name))
        };
        let path = folder.join(&relative);
        let created = if name.is_empty() {
            std::fs::File::create_new(&path).map(drop)
        } else {
            std::fs::create_dir(folder.join(format!("{time:x}")))
        };
        match created {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => time += 1,
            other => return other.map(|()| (relative, path)),
        }
    }
}

/// Deletes a file made by [`new_file`]. Returns whether it is gone.
pub fn delete(folder: &Path, file: &str) -> bool {
    let path = folder.join(file);
    let gone = match std::fs::remove_file(&path) {
        Ok(()) => true,
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    };
    if gone && let Some((own, _)) = file.split_once('/') {
        // Succeeds only when empty.
        let _ = std::fs::remove_dir(folder.join(own));
    }
    gone
}

/// Marks a file as coming from the internet, so Windows and Office are careful with it.
#[cfg(windows)]
pub fn mark_untrusted(path: &Path) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    // Not every drive supports this.
    let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

/// Opens a received file, or its folder if opening it could run something.
#[cfg(windows)]
pub fn open(path: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    if opens_directly(&file_name(path)) {
        return open::that_detached(path);
    }
    // Explorer's own quoting rules; a Windows file name cannot contain quotes.
    let select = format!(
        "/select,\"{}\"",
        path.display().to_string().replace('/', "\\")
    );
    // In full: a file called explorer.exe next to the program must not run instead.
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    std::process::Command::new(Path::new(&windows).join("explorer.exe"))
        .raw_arg(select)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("walrust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn kept_files_never_replace_others() {
        let folder = folder("keep");
        std::fs::write(folder.join("nota.pdf"), "").unwrap();
        assert_eq!(free_name(&folder, "nota.pdf"), folder.join("nota (2).pdf"));
        assert_eq!(free_name(&folder, "README"), folder.join("README"));
        let keep = |what: &[u8], name: &str| {
            let from = folder.join("from");
            std::fs::write(&from, what).unwrap();
            let (path, new) = keep(&from, &folder, name).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), what);
            (file_name(&path), new)
        };
        let long = vec![7; 200_000];
        assert_eq!(keep(b"satu", "nota.pdf"), ("nota (2).pdf".into(), true));
        assert_eq!(keep(b"dua!", "nota.pdf"), ("nota (3).pdf".into(), true));
        assert_eq!(keep(&long, "nota.pdf"), ("nota (4).pdf".into(), true));
        // Saved once more.
        assert_eq!(keep(b"satu", "nota.pdf"), ("nota (2).pdf".into(), false));
        assert_eq!(keep(&long, "nota.pdf"), ("nota (4).pdf".into(), false));
        assert_eq!(keep(b"", "nota.pdf"), ("nota.pdf".into(), false));
        assert_eq!(keep(b"satu", "README"), ("README".into(), true));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn received_names_are_made_safe() {
        for (name, safe) in [
            ("laporan akhir.pdf", "laporan akhir.pdf"),
            ("..\\..\\Startup\\a.bat", "_.._Startup_a.bat"),
            ("/etc/passwd", "_etc_passwd"),
            ("C:\\x.txt", "C__x.txt"),
            ("foto\u{202e}gpj.exe", "fotogpj.exe"),
            ("nul.txt", "_nul.txt"),
            ("COM1", "_COM1"),
            ("a.pdf:hidden", "a.pdf_hidden"),
            ("... ", "_"),
            ("", "_"),
        ] {
            assert_eq!(safe_name(name), safe, "{name:?}");
        }
        assert!(safe_name(&format!("{}.pdf", "🙂".repeat(80))).len() <= 255);
        let long = safe_name(&format!("{}.docx", "é".repeat(500)));
        assert!(long.ends_with("é.docx") && long.chars().count() == 85);
    }

    #[test]
    fn only_harmless_types_open_with_a_click() {
        for name in ["a.pdf", "A.DOCX", "x.y.png"] {
            assert!(opens_directly(name), "{name}");
        }
        for name in [
            "a.exe",
            "a.pdf.exe",
            "a.lnk",
            "a.docm",
            "a.html",
            "a.js",
            "a.zip",
            "a",
            "pdf",
        ] {
            assert!(!opens_directly(name), "{name}");
        }
    }

    #[test]
    fn photos_are_shrunk_flattened_and_lose_their_details() {
        let folder = folder("photo");
        let original = folder.join("asli.png");
        let mut image = image::RgbaImage::from_pixel(3200, 800, image::Rgba([200, 30, 30, 255]));
        image.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        image.save(&original).unwrap();
        let sizes = [0, 1, 2].map(|q| prepare_photo(&folder, &original, q).unwrap().size);
        assert!(sizes[0] < sizes[1] && sizes[1] < sizes[2], "{sizes:?}");
        let sent = prepare_photo(&folder, &original, 1).unwrap();
        assert_eq!((sent.width, sent.height), (1600, 400));
        assert!(sent.thumbnail.len() < 4000 && !sent.thumbnail.is_empty());
        let bytes = std::fs::read(folder.join(&sent.file)).unwrap();
        assert_eq!(bytes.len() as u64, sent.size);
        assert!(!bytes.windows(4).any(|w| w == b"Exif"));
        let shown = load(7, &folder.join(&sent.file), 330).unwrap();
        assert_eq!((shown.row, shown.width, shown.height), (7, 330, 83));
        assert_eq!(shown.rgb.len(), 330 * 83 * 3);
        assert!(load_thumbnail(7, &sent.thumbnail).unwrap().preview);

        std::fs::write(&original, "bukan gambar").unwrap();
        assert!(prepare_photo(&folder, &original, 1).is_err());
        assert!(load_thumbnail(7, b"rusak").is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn documents_are_copied_and_deleted_with_their_folder() {
        let folder = folder("document");
        let (original, own) = (folder.join("nota.pdf"), folder.join("media"));
        std::fs::write(&original, "isi").unwrap();
        let first = prepare_document(&own, &original).unwrap();
        let second = prepare_document(&own, &original).unwrap();
        assert_ne!(first.file, second.file);
        assert_eq!((first.name.as_str(), first.size), ("nota.pdf", 3));
        assert_eq!(first.mime, "application/pdf");
        mark_untrusted(&own.join(&first.file));
        assert!(delete(&own, &first.file) && delete(&own, &second.file));
        assert!(delete(&own, &first.file), "deleting twice is fine");
        assert_eq!(std::fs::read_dir(&own).unwrap().count(), 0);
        assert!(original.exists());
        std::fs::write(&original, "").unwrap();
        assert!(prepare_document(&own, &original).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
