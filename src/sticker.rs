//! Stickers: reading those people send, moving or not, and making new ones. Everything
//! received is untrusted.
use crate::lang::t;
use crate::media::{decode, extension, file_name};
use crate::model::{Cut, Frame, Moving, Recipe, Voice};
use crate::say;
use crate::{video, voice};
use image::codecs::{gif::GifDecoder, webp::WebPDecoder};
use image::{AnimationDecoder, ImageDecoder, RgbaImage, imageops};
use std::borrow::Cow;
use std::io::{Cursor, Read};
use std::path::Path;
use std::time::{Duration, Instant};

/// Both sides of every sticker, set by WhatsApp.
pub const SIDE: u32 = 512;
/// Largest file read as a sticker or made into one.
const MAX_FILE: u64 = 64 << 20;
/// What is kept of one, compressed, for as long as it is shown; of a longer one some
/// pictures are left out.
const KEPT: usize = 5 << 20;
/// The same for the panel, where there are many.
const SMALL: u32 = 160;
const SMALL_KEPT: usize = 2 << 20;
/// Decoding a hostile file must end some day. Longer in tests, which run unoptimized and all
/// at once; there the time would cut off pictures of good files.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 5 });

/// SHA-256 in Base64, by which WhatsApp tells stickers apart.
pub fn hash(file: &[u8]) -> String {
    name_of(ring::digest::digest(&ring::digest::SHA256, file).as_ref())
}

/// The same for a sum that is already known.
pub fn name_of(sha256: &[u8]) -> String {
    use base64::prelude::{BASE64_STANDARD, Engine};
    BASE64_STANDARD.encode(sha256)
}

/// A picture in a [`Reel`], and when the next one follows.
trait Still {
    fn new(image: RgbaImage, until: u32) -> Self;
    fn size(&self) -> usize;
    fn until(&mut self) -> &mut u32;
}

/// To be worked on.
impl Still for (RgbaImage, u32) {
    fn new(image: RgbaImage, until: u32) -> Self {
        (image, until)
    }
    fn size(&self) -> usize {
        self.0.len()
    }
    fn until(&mut self) -> &mut u32 {
        &mut self.1
    }
}

/// To be shown.
impl Still for Frame {
    fn new(mut image: RgbaImage, until: u32) -> Self {
        premultiply(&mut image);
        Self::new(&image, image.width(), until)
    }
    fn size(&self) -> usize {
        self.packed.len()
    }
    fn until(&mut self) -> &mut u32 {
        &mut self.until
    }
}

/// Collects pictures within a budget: when it is full, every other one goes.
struct Reel<T> {
    side: u32,
    budget: usize,
    /// Of the pictures, once they were made smaller.
    size: (u32, u32),
    frames: Vec<T>,
    now: u32,
    seen: usize,
    step: usize,
}

impl<T: Still> Reel<T> {
    fn new(side: u32, budget: usize) -> Self {
        Self {
            side,
            budget,
            size: (0, 0),
            frames: vec![],
            now: 0,
            seen: 0,
            step: 1,
        }
    }

    fn push(&mut self, image: RgbaImage, shown: u32) {
        // Browsers slow down what claims to be faster than anybody can see.
        self.now += if shown < 11 { 100 } else { shown };
        if self.seen.is_multiple_of(self.step) {
            let image = smaller(image, self.side);
            self.size = image.dimensions();
            self.frames.push(T::new(image, self.now));
        } else if let Some(last) = self.frames.last_mut() {
            *last.until() = self.now;
        }
        self.seen += 1;
        if self.frames.len() > 1 && self.frames.iter().map(T::size).sum::<usize>() > self.budget {
            halve(&mut self.frames);
            self.step *= 2;
        }
    }
}

fn smaller(image: RgbaImage, side: u32) -> RgbaImage {
    let (w, h) = image.dimensions();
    let most = w.max(h);
    if most <= side {
        return image;
    }
    let to = |v: u32| (u64::from(v) * u64::from(side) / u64::from(most)).max(1) as u32;
    // Without this, dark or bright edges appear around transparent parts.
    let mut image = image;
    premultiply(&mut image);
    let mut small = imageops::thumbnail(&image, to(w), to(h));
    for p in small.pixels_mut() {
        let a = u32::from(p.0[3]);
        for c in &mut p.0[..3] {
            *c = (u32::from(*c) * 255)
                .checked_div(a)
                .map_or(0, |c| c.min(255) as u8);
        }
    }
    small
}

fn premultiply(image: &mut RgbaImage) {
    for p in image.pixels_mut() {
        let a = u32::from(p.0[3]);
        for c in &mut p.0[..3] {
            *c = ((u32::from(*c) * a + 127) / 255) as u8;
        }
    }
}

/// The pictures of an animation until `longest`, or the single one of anything else.
fn pictures<T: Still>(bytes: &[u8], side: u32, budget: usize, longest: u32) -> Option<Reel<T>> {
    let bytes = &*honest(bytes);
    let mut reel = Reel::new(side, budget);
    let frames = if bytes.starts_with(b"GIF8") {
        let mut decoder = GifDecoder::new(Cursor::new(bytes)).ok()?;
        fits(decoder.dimensions())?;
        // A frame may claim to be far larger than the picture it belongs to.
        decoder.set_limits(crate::media::limits()).ok()?;
        Some(decoder.into_frames())
    } else if bytes.starts_with(b"RIFF") {
        let decoder = WebPDecoder::new(Cursor::new(bytes)).ok()?;
        fits(decoder.dimensions())?;
        decoder.has_animation().then(|| decoder.into_frames())
    } else {
        None
    };
    let started = Instant::now();
    if let Some(frames) = frames {
        // What comes before a broken part is still worth showing.
        for frame in frames.map_while(Result::ok) {
            let (top, bottom) = frame.delay().numer_denom_ms();
            let shown = top.checked_div(bottom).unwrap_or(0).min(10_000);
            reel.push(frame.into_buffer(), shown);
            if reel.now >= longest || started.elapsed() > PATIENCE {
                break;
            }
        }
    } else {
        let image = decode(Cursor::new(bytes)).ok()?;
        reel.push(image.into_rgba8(), 0);
    }
    (!reel.frames.is_empty()).then_some(reel)
}

fn fits((width, height): (u32, u32)) -> Option<()> {
    (u64::from(width) * u64::from(height) <= 4096 * 4096).then_some(())
}

fn read(path: &Path) -> Option<Vec<u8>> {
    let size = std::fs::metadata(path).ok()?.len();
    (size <= MAX_FILE).then(|| std::fs::read(path).ok())?
}

/// Makes the header of a WebP file say whether it has transparent parts. Some makers of
/// stickers get this wrong. Phones look at the picture itself, but our decoder believes the
/// header: it then paints holes black, or refuses the file.
fn honest(bytes: &[u8]) -> Cow<'_, [u8]> {
    const HOLES: u8 = 0x10;
    if bytes.len() < 30 || !bytes.starts_with(b"RIFF") || &bytes[12..16] != b"VP8X" {
        return bytes.into();
    }
    // Moving ones are put together with holes either way.
    let holes = bytes[20] & 2 != 0 || {
        let mut at = 30;
        loop {
            match bytes.get(at..at + 8) {
                Some(part) if matches!(&part[..4], b"ALPH" | b"VP8L") => break true,
                Some(part) if &part[..4] != b"VP8 " => {
                    let size = u32::from_le_bytes([part[4], part[5], part[6], part[7]]) as usize;
                    at = at.saturating_add(8 + size + size % 2);
                }
                _ => break false,
            }
        }
    };
    if (bytes[20] & HOLES != 0) == holes {
        return bytes.into();
    }
    let mut bytes = bytes.to_vec();
    bytes[20] ^= HOLES;
    bytes.into()
}

/// A received sticker with sides of at most `side`.
pub fn load(path: &Path, side: u32) -> Option<Moving> {
    open(path, side, false)
}

/// Only its first picture, which is there many times sooner.
pub fn first(path: &Path, side: u32) -> Option<Moving> {
    open(path, side, true)
}

fn open(path: &Path, side: u32, first: bool) -> Option<Moving> {
    let bytes = read(path)?;
    if bytes.starts_with(b"PK") {
        return drawn(&bytes, side, first);
    }
    let mut moving = shown(&bytes, side, if first { 1 } else { u32::MAX })?;
    moving.more = first && (moves(path) || bytes.starts_with(b"GIF8"));
    Some(moving)
}

/// The emoji that the file says it stands for, or nothing.
pub fn feel(path: &Path) -> String {
    let notes = notes(path).unwrap_or_default();
    let emoji = notes["emojis"].as_array().into_iter().flatten();
    let emoji: String = emoji.filter_map(|e| e.as_str()).take(6).collect();
    emoji.chars().take(40).collect()
}

/// The pack it says it is from: what tells it apart, its name, and who made it.
pub fn pack(path: &Path) -> Option<(String, String, String)> {
    let notes = notes(path)?;
    let part = |name: &str| {
        let text = notes[name].as_str().unwrap_or_default();
        let text: String = crate::media::visible(text).chars().take(80).collect();
        text.trim().to_string()
    };
    let (name, maker) = (part("sticker-pack-name"), part("sticker-pack-publisher"));
    let id = match part("sticker-pack-id") {
        id if id.is_empty() => format!("{name}\n{maker}"),
        id => id,
    };
    (!name.is_empty()).then_some((id, name, maker))
}

/// What the makers of stickers write into a part at the end of the file.
fn notes(path: &Path) -> Option<serde_json::Value> {
    use std::io::{Seek, SeekFrom};
    let mut file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut head = [0; 12];
    file.read_exact(&mut head).ok()?;
    if !head.starts_with(b"RIFF") || &head[8..] != b"WEBP" {
        return None;
    }
    // Moving stickers have some hundred parts before it.
    for _ in 0..5000 {
        let mut part = [0; 8];
        file.read_exact(&mut part).ok()?;
        let size = u32::from_le_bytes([part[4], part[5], part[6], part[7]]);
        if &part[..4] != b"EXIF" {
            file.seek(SeekFrom::Current(i64::from(size) + i64::from(size % 2)))
                .ok()?;
            continue;
        }
        let mut notes = vec![];
        file.take(u64::from(size.min(1 << 16)))
            .read_to_end(&mut notes)
            .ok()?;
        let start = notes.iter().position(|b| *b == b'{')?;
        let end = notes.iter().rposition(|b| *b == b'}')?;
        return serde_json::from_slice(notes.get(start..=end)?).ok();
    }
    None
}

/// Feelings that stickers are sorted by, each with its emoji.
pub const MOODS: [&str; 6] = [
    "❤😍🥰😘💕💖💗💓💞💘💝💋😻🤗💑💏🫶😚😙💛💚💙💜🧡🖤🤍",
    "👋🙋🤝🙏🫡👐🤚✋🖐😊☺",
    "😂🤣😀😃😄😁😆😅😎😋😜🤪😝🙂😇😹👍👌💪😌😏",
    "😢😭😔😞😟🙁☹😩😫🥺😿💔😥😓😪😰😨😱😖😣😕",
    "😡😠🤬👿😤💢👊🖕😾😒🙄😑👎💩",
    "🎉🥳🎂🎊🎁🎈🍾🥂👏🙌🏆✨🎆🎇🔥💯",
];

/// Which of them fit a sticker with these emoji.
pub fn has_mood(feel: &str, mood: usize) -> bool {
    let wanted = MOODS.get(mood).copied().unwrap_or_default();
    // The sign that asks for a coloured drawing is no emoji of its own.
    feel.chars()
        .any(|c| c > '\u{2000}' && !matches!(c, '\u{fe0f}' | '\u{200d}') && wanted.contains(c))
}

/// Whether the file holds more than one picture.
pub fn moves(path: &Path) -> bool {
    let mut head = [0; 21];
    let read = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head));
    // A zip archive holds a drawing; a WebP file says it in its first part.
    read.is_ok() && (head.starts_with(b"PK") || (&head[12..16] == b"VP8X" && head[20] & 2 != 0))
}

pub fn show(bytes: &[u8], side: u32) -> Option<Moving> {
    shown(bytes, side, u32::MAX)
}

fn shown(bytes: &[u8], side: u32, longest: u32) -> Option<Moving> {
    let reel = pictures(bytes, side, budget(side), longest)?;
    let (width, height) = reel.size;
    Some(Moving {
        width,
        height,
        frames: reel.frames,
        more: false,
    })
}

fn budget(side: u32) -> usize {
    if side <= SMALL { SMALL_KEPT } else { KEPT }
}

/// Whether following the compositions of a drawing comes to an end soon. The renderer
/// does not look: one that contains itself would overflow the stack and end the program.
fn bounded(animation: &rasterlottie::Animation) -> bool {
    fn walk(
        animation: &rasterlottie::Animation,
        layers: &[rasterlottie::Layer],
        deep: u32,
        left: &mut u32,
    ) -> bool {
        layers.iter().all(|layer| {
            let Some(less) = left.checked_sub(1) else {
                return false;
            };
            *left = less;
            let Some(id) = &layer.ref_id else {
                return true;
            };
            let mut inner = animation.assets.iter().filter(|a| a.id == *id);
            inner.all(|a| deep < 16 && walk(animation, &a.layers, deep + 1, left))
        })
    }
    walk(animation, &animation.layers, 0, &mut 4000)
}

/// WhatsApp's own moving stickers are drawings (Lottie) in a zip archive.
fn drawn(archive: &[u8], side: u32, first: bool) -> Option<Moving> {
    use rasterlottie::{Animation, RenderConfig, Renderer, Rgba8};
    let mut archive = zip::ZipArchive::new(Cursor::new(archive)).ok()?;
    let mut json = String::new();
    let file = archive.by_name("animation/animation.json").ok()?;
    file.take(8 << 20).read_to_string(&mut json).ok()?;
    let animation = Animation::from_json_str(&json).ok()?;
    let largest = animation.width.max(animation.height) as f32;
    let seconds = animation.duration_seconds();
    if !(1. ..=4096.).contains(&largest) || !(0. ..=30.).contains(&seconds) {
        return None;
    }
    if !bounded(&animation) {
        return None;
    }
    let ready = Renderer::default().prepare(&animation).ok()?;
    let config = RenderConfig::new(Rgba8::TRANSPARENT, side as f32 / largest);
    let started = Instant::now();
    let start = ready.render_frame(animation.in_point, config).ok()?;
    // As many as there is time for, 25 per second at most.
    let time = PATIENCE.as_secs_f32() / 2. / started.elapsed().as_secs_f32().max(0.001);
    let count = (seconds * 25.).clamp(1., time.max(1.)) as u32;
    let mut moving = Moving {
        width: start.width,
        height: start.height,
        frames: vec![],
        more: first && count > 1,
    };
    let count = if first { 1 } else { count };
    for i in 0..count {
        let part = i as f32 / count as f32;
        let at = animation.in_point + animation.duration_frames() * part;
        let pixels = match i {
            0 => start.pixels.clone(),
            _ => ready.render_frame(at, config).ok()?.pixels,
        };
        let until = (seconds * 1000. * (i + 1) as f32 / count as f32) as u32;
        moving.frames.push(Frame::new(&pixels, start.width, until));
        if started.elapsed() > PATIENCE {
            break;
        }
    }
    // Drawings pack well, so this is seldom needed.
    let frames = &mut moving.frames;
    while frames.len() > 1 && frames.iter().map(Still::size).sum::<usize>() > budget(side) {
        halve(frames);
    }
    Some(moving)
}

/// Longest moving sticker we make, and longest sound, in seconds.
const LONGEST: u32 = 6;
/// Pictures of a sticker while it is made.
const WORKING: usize = 64 << 20;
/// What other apps accept without complaint.
const MAX_STILL: usize = 100 << 10;
const MAX_MOVING: usize = 500 << 10;

fn is_film(path: &Path) -> bool {
    let film = ["mp4", "mov", "m4v", "webm", "mkv", "avi", "wmv", "3gp"];
    film.contains(&extension(&file_name(path)).as_str())
}

fn prepare(recipe: &Recipe, side: u32) -> Result<Vec<(RgbaImage, u32)>, String> {
    let name = file_name(&recipe.from);
    let unreadable = || say!("{name} tidak bisa dijadikan stiker.", name);
    let reel = if is_film(&recipe.from) {
        let mut reel = Reel::new(side * 2, WORKING);
        for picture in video::pictures(&recipe.from, LONGEST).map_err(|_| unreadable())? {
            let image = decode(Cursor::new(picture)).map_err(|_| unreadable())?;
            reel.push(image.into_rgba8(), 1000 / video::PER_SECOND);
        }
        reel
    } else {
        let bytes = read(&recipe.from).ok_or_else(unreadable)?;
        // Twice as large, since cutting takes a part of it.
        let longest = LONGEST * 1000;
        pictures(&bytes, side * 2, WORKING, longest).ok_or_else(unreadable)?
    };
    if reel.frames.is_empty() {
        return Err(unreadable());
    }
    let cut = |(image, until)| (cut(image, recipe.cut, side), until);
    Ok(reel.frames.into_iter().map(cut).collect())
}

/// Puts a picture into a square of `side`.
fn cut(image: RgbaImage, how: Cut, side: u32) -> RgbaImage {
    let (w, h) = image.dimensions();
    let least = w.min(h);
    let image = match how {
        Cut::Whole => image,
        _ => imageops::crop_imm(&image, (w - least) / 2, (h - least) / 2, least, least).to_image(),
    };
    let most = image.width().max(image.height());
    let image = if most > side {
        smaller(image, side)
    } else {
        let to = |v: u32| (v * side / most).max(1);
        let (w, h) = (to(image.width()), to(image.height()));
        imageops::resize(&image, w, h, imageops::FilterType::Triangle)
    };
    let mut square = RgbaImage::new(side, side);
    let (x, y) = ((side - image.width()) / 2, (side - image.height()) / 2);
    imageops::replace(&mut square, &image, x.into(), y.into());
    if how == Cut::Circle {
        let middle = side as f32 / 2.;
        for (x, y, p) in square.enumerate_pixels_mut() {
            let away = (x as f32 + 0.5 - middle).hypot(y as f32 + 0.5 - middle);
            let inside = (middle - away + 0.5).clamp(0., 1.);
            p.0[3] = (f32::from(p.0[3]) * inside) as u8;
        }
    }
    square
}

/// What a recipe would give, small enough to be shown.
pub fn preview(recipe: &Recipe, side: u32) -> Result<Moving, String> {
    let frames = prepare(recipe, side)?.into_iter();
    let mut frames: Vec<Frame> = frames
        .map(|(image, until)| Still::new(image, until))
        .collect();
    while frames.len() > 1 && frames.iter().map(Still::size).sum::<usize>() > KEPT {
        halve(&mut frames);
    }
    Ok(Moving {
        width: side,
        height: side,
        frames,
        more: false,
    })
}

/// Every other picture goes, and the one before it is shown for as long as both.
fn halve<T: Still>(frames: &mut Vec<T>) {
    let ends: Vec<u32> = frames.iter_mut().map(|f| *f.until()).collect();
    let mut at = 0;
    frames.retain_mut(|f| {
        at += 1;
        if let Some(later) = ends.get(at) {
            *f.until() = *later;
        }
        at % 2 == 1
    });
}

#[derive(Debug)]
pub struct Made {
    pub webp: Vec<u8>,
    pub moves: bool,
    pub sound: Option<Voice>,
}

/// Blocks for as long as it takes, up to some seconds for a long video.
pub fn make(recipe: &Recipe) -> Result<Made, String> {
    let mut frames = prepare(recipe, SIDE)?;
    let moves = frames.len() > 1;
    let limit = if moves { MAX_MOVING } else { MAX_STILL };
    let failed = || t("Stiker tidak bisa dibuat.").to_string();
    let mut quality = 80.;
    let webp = loop {
        let webp = encode(&frames, quality).ok_or_else(failed)?;
        if webp.len() <= limit {
            break webp;
        }
        if quality > 30. {
            // Straight towards the right size: files shrink about as fast as this.
            let over = limit as f32 / webp.len() as f32;
            quality = (quality * over.clamp(0.5, 0.85)).max(30.);
        } else if frames.len() > 8 {
            halve(&mut frames);
        } else if quality > 5. {
            quality /= 2.;
        } else {
            return Err(failed());
        }
    };
    let sound = match &recipe.sound {
        Some(from) => Some(voice::convert(from, LONGEST).ok_or_else(|| {
            say!(
                "Suara dari {name} tidak bisa dibaca.",
                name = file_name(from)
            )
        })?),
        None => None,
    };
    Ok(Made { webp, moves, sound })
}

fn encode(frames: &[(RgbaImage, u32)], quality: f32) -> Option<Vec<u8>> {
    if let [(image, _)] = frames {
        let (w, h) = image.dimensions();
        let encoder = webp::Encoder::from_rgba(image, w, h);
        return Some(encoder.encode_simple(false, quality).ok()?.to_vec());
    }
    let mut config = webp::WebPConfig::new().ok()?;
    config.quality = quality;
    // Half the usual effort: a sticker of many pictures would take too long.
    config.method = 2;
    let mut encoder = webp::AnimEncoder::new(SIDE, SIDE, &config);
    let mut starts = 0;
    for (image, until) in frames {
        let (w, h) = image.dimensions();
        encoder.add_frame(webp::AnimFrame::from_rgba(image, w, h, starts));
        starts = *until as i32;
    }
    Some(encoder.try_encode().ok()?.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_sticker_stands_for_is_read_from_its_file() {
        let notes = r#"xx{"sticker-pack-id":"a","sticker-pack-name":" Kucing\u202e ",
            "sticker-pack-publisher":"Rani","emojis":["😂","❤️"]}"#;
        let mut file = b"RIFF\0\0\0\0WEBPVP8 \x03\0\0\0abc\0EXIF".to_vec();
        file.extend((notes.len() as u32).to_le_bytes());
        file.extend(notes.as_bytes());
        let path = std::env::temp_dir().join(format!("walrust-feel-{}", std::process::id()));
        std::fs::write(&path, &file).unwrap();
        let (found, from) = (feel(&path), pack(&path));
        std::fs::write(&path, &file[..30]).unwrap();
        let broken = feel(&path);
        assert_eq!(pack(&path), None);
        assert_eq!(from, Some(("a".into(), "Kucing".into(), "Rani".into())));
        std::fs::remove_file(&path).unwrap();
        assert_eq!((found.as_str(), broken.as_str()), ("😂❤️", ""));
        assert!(has_mood(&found, 0) && has_mood(&found, 2) && !has_mood(&found, 3));
        assert!(!has_mood("-", 0) && !has_mood("", 1));
        assert!(!has_mood("\u{fe0f}", 0));
    }
    use image::Rgba;

    fn folder(name: &str) -> std::path::PathBuf {
        let name = format!("walrust-sticker-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn gif(path: &Path, count: u8) {
        let file = std::fs::File::create(path).unwrap();
        let mut encoder = image::codecs::gif::GifEncoder::new(file);
        for i in 0..count {
            let color = Rgba([i.wrapping_mul(40), 90, 200, 255]);
            let image = RgbaImage::from_pixel(300, 200, color);
            let delay = image::Delay::from_numer_denom_ms(100, 1);
            let frame = image::Frame::from_parts(image, 0, 0, delay);
            encoder.encode_frame(frame).unwrap();
        }
    }

    #[test]
    fn a_moving_picture_becomes_a_moving_sticker() {
        let folder = folder("moving");
        let from = folder.join("gerak.gif");
        gif(&from, 5);
        let recipe = Recipe {
            from,
            cut: Cut::Whole,
            sound: None,
        };
        let made = make(&recipe).unwrap();
        assert!(made.moves && made.sound.is_none() && made.webp.len() <= MAX_MOVING);
        let back = show(&made.webp, 200).unwrap();
        assert_eq!((back.width, back.height, back.frames.len()), (200, 200, 5));
        assert!((450..=550).contains(&back.frames[4].until));
        // Above and below a wide picture nothing is drawn.
        let mut rgba = vec![0; 200 * 200 * 4];
        assert!(back.frames[0].unpack(&mut rgba));
        assert_eq!((rgba[3], rgba[(100 * 200 + 100) * 4 + 3]), (0, 255));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_photo_can_be_cut_round_and_stays_small() {
        let folder = folder("still");
        let from = folder.join("foto.png");
        // Noise is the hardest thing to make small.
        let mut seed = 7u32;
        let noise = RgbaImage::from_fn(900, 700, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [r, g, b, _] = seed.to_be_bytes();
            Rgba([r, g, b, 255])
        });
        noise.save(&from).unwrap();
        let recipe = Recipe {
            from: from.clone(),
            cut: Cut::Circle,
            sound: None,
        };
        let made = make(&recipe).unwrap();
        assert!(!made.moves && made.webp.len() <= MAX_STILL);
        let image = image::load_from_memory(&made.webp).unwrap().into_rgba8();
        assert_eq!(image.dimensions(), (SIDE, SIDE));
        assert_eq!(image.get_pixel(3, 3).0[3], 0, "a corner");
        assert_eq!(image.get_pixel(256, 256).0[3], 255);
        let small = preview(&recipe, 120).unwrap();
        assert_eq!((small.width, small.frames.len()), (120, 1));
        std::fs::write(&from, "bukan gambar").unwrap();
        assert!(make(&recipe).is_err() && load(&from, 100).is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_first_picture_comes_alone_and_photos_are_packed_small() {
        let folder = folder("first");
        let from = folder.join("gerak.webp");
        // Soft colours, as in a film, and a hole in the middle.
        let picture = |i: u32| {
            RgbaImage::from_fn(SIDE, SIDE, |x, y| {
                let wave = |v: u32| ((v as f32 / 37.).sin() * 100. + 120.) as u8;
                let inside = (200..300).contains(&x) && (200..300).contains(&y);
                let grain = (x * 7 + y * 13 + i * 5) % 9;
                let alpha = if inside { 0 } else { 255 };
                Rgba([wave(x + i * 9) + grain as u8, wave(y), wave(x + y), alpha])
            })
        };
        let frames: Vec<_> = (0..8).map(|i| (picture(i), (i + 1) * 66)).collect();
        std::fs::write(&from, encode(&frames, 80.).unwrap()).unwrap();
        let still = first(&from, 188).unwrap();
        assert!(still.more && still.frames.len() == 1);
        let whole = load(&from, 188).unwrap();
        assert!(!whole.more && whole.frames.len() >= 7);
        let size: usize = whole.frames.iter().map(Still::size).sum();
        assert!(size / whole.frames.len() < 188 * 188 * 4 / 8, "{size}");
        let mut rgba = vec![0; 188 * 188 * 4];
        assert!(whole.frames[3].unpack(&mut rgba));
        assert_eq!(rgba[(92 * 188 + 92) * 4..][..4], [0; 4]);
        assert!(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[..3].iter().all(|c| *c <= p[3]))
        );
        assert!(!whole.frames[3].unpack(&mut rgba[..100]));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn long_animations_lose_pictures_but_not_time() {
        let mut reel = Reel::<(RgbaImage, u32)>::new(100, 100 * 100 * 4 * 10);
        for _ in 0..200 {
            reel.push(RgbaImage::new(100, 100), 50);
        }
        assert!(reel.frames.len() <= 10 && reel.frames.len() > 4);
        assert_eq!(reel.frames.last().unwrap().1, 200 * 50);
        assert!(reel.frames.is_sorted_by_key(|f| f.1));
    }

    #[test]
    fn drawings_in_an_archive_are_drawn() {
        use std::io::Write;
        let circle = r#"{"v":"5.7.6","fr":25,"ip":0,"op":25,"w":100,"h":100,"layers":[
            {"ty":4,"ip":0,"op":25,"st":0,"ks":{"p":{"a":0,"k":[50,50]}},"shapes":[
              {"ty":"gr","it":[{"ty":"el","p":{"a":0,"k":[0,0]},"s":{"a":0,"k":[60,60]}},
                {"ty":"fl","c":{"a":0,"k":[1,0,0,1]},"o":{"a":0,"k":100}},{"ty":"tr"}]}]}]}"#;
        let mut archive = zip::ZipWriter::new(Cursor::new(vec![]));
        let plain = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        archive
            .start_file("animation/animation.json", plain)
            .unwrap();
        archive.write_all(circle.as_bytes()).unwrap();
        let bytes = archive.finish().unwrap().into_inner();
        let still = drawn(&bytes, 50, true).unwrap();
        assert!(still.more && still.frames.len() == 1);
        let found = drawn(&bytes, 50, false).unwrap();
        assert_eq!((found.width, found.height), (50, 50));
        assert!(found.frames.len() > 1);
        assert_eq!(found.frames.last().unwrap().until, 1000);
        let middle = (25 * 50 + 25) * 4;
        let mut rgba = vec![0; 50 * 50 * 4];
        found.frames[0].unpack(&mut rgba);
        assert_eq!(rgba[middle..middle + 4], [255, 0, 0, 255]);
        assert!(!found.more && drawn(&bytes[..40], 50, false).is_none());
    }

    #[test]
    fn hashes_are_written_as_whatsapp_does() {
        let empty = "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";
        assert_eq!(hash(b""), empty);
    }

    /// With a film and a sound that come with Windows.
    #[test]
    #[ignore = "needs files that not every Windows has"]
    fn a_film_becomes_a_moving_sticker_with_sound() {
        let film = r"C:\Windows\SystemApps\Microsoft.Windows.CloudExperienceHost_cw5n1h2txyewy\media\oobe-intro.mp4";
        let recipe = Recipe {
            from: film.into(),
            cut: Cut::Square,
            sound: Some(r"C:\Windows\Media\tada.wav".into()),
        };
        let started = Instant::now();
        let made = make(&recipe).unwrap();
        let sound = made.sound.unwrap();
        println!("{} kB in {:?}", made.webp.len() >> 10, started.elapsed());
        assert!(made.moves && sound.seconds > 0 && sound.ogg.starts_with(b"OggS"));
    }

    #[test]
    fn holes_are_found_whatever_the_header_says() {
        let whole = RgbaImage::from_pixel(SIDE, SIDE, Rgba([9, 9, 200, 255]));
        let mut holed = whole.clone();
        for (x, y) in (0..90).flat_map(|x| (0..90).map(move |y| (x, y))) {
            holed.put_pixel(x, y, Rgba([0; 4]));
        }
        let corner = |file: &[u8]| {
            let found = show(file, SIDE).unwrap();
            let mut rgba = vec![0; (SIDE * SIDE * 4) as usize];
            assert!(found.frames[0].unpack(&mut rgba));
            rgba[3]
        };
        let moving = [(holed.clone(), 100), (whole.clone(), 200)];
        for frames in [&moving[..], &moving[..1]] {
            let mut file = encode(frames, 80.).unwrap();
            assert_eq!((&file[12..16], file[20] & 0x10), (&b"VP8X"[..], 0x10));
            assert_eq!(corner(&file), 0);
            file[20] ^= 0x10;
            assert_eq!(corner(&file), 0, "{} pictures", frames.len());
        }
        // One without holes that claims to have some.
        let file = encode(&[(whole, 0)], 80.).unwrap();
        assert_eq!(&file[12..16], b"VP8 ");
        let mut claims = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x10\0\0\0".to_vec();
        claims.extend([0xff, 1, 0, 0xff, 1, 0]);
        claims.extend(&file[12..]);
        let size = claims.len() as u32 - 8;
        claims[4..8].copy_from_slice(&size.to_le_bytes());
        assert_eq!(corner(&claims), 255);
        for end in 0..60 {
            let _ = show(&claims[..end], SIDE);
        }
    }
}
