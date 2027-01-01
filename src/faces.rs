//! The pictures of a video call: our camera or screen on its way out, and the others on their
//! way to the window. None is ever written to a file.
use crate::camera::Camera;
use crate::film::Latest;
use crate::h264::{Decoder, Encoder, PACE, RATE, SCREEN_RATE};
use crate::model::{Picture, Target};
use crate::screen::{self, Capture};
use image::RgbImage;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use whatsapp_rust::async_channel::{Receiver, Sender, TrySendError, bounded};
use whatsapp_rust::voip::VideoFrame;

/// Longest side of what the camera sends.
const SIDE: u32 = 640;
/// Coded pictures that wait to be sent; more would only make them late.
const WAITING: usize = 4;
/// The same for those that came in.
const ARRIVING: usize = 60;

/// What the window shows of a call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Faces {
    pub mine: Latest,
    /// The other side, if there is only one.
    pub theirs: Latest,
    pub crowd: Crowd,
}

/// The pictures of a call with several people. Only those that somebody looks at are made:
/// the others would take as much work and memory for nothing.
#[derive(Clone, Default)]
pub struct Crowd(Arc<Mutex<HashMap<String, Latest>>>);

/// Two are equal if they are the same place.
impl PartialEq for Crowd {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Crowd {}

impl std::fmt::Debug for Crowd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Crowd")
    }
}

impl Crowd {
    fn places(&self) -> MutexGuard<'_, HashMap<String, Latest>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// These people are on the screen from now on, and nobody else.
    pub fn look_at(&self, who: &[String]) {
        let mut places = self.places();
        places.retain(|id, _| who.contains(id));
        for id in who {
            if !places.contains_key(id) {
                places.insert(id.clone(), Latest::default());
            }
        }
    }

    /// Where the pictures of somebody go, if they are looked at.
    pub fn place(&self, who: &str) -> Option<Latest> {
        self.places().get(who).cloned()
    }

    /// Everything new.
    pub fn take(&self) -> Vec<(String, Picture)> {
        let places = self.places();
        let new = places
            .iter()
            .map(|(id, latest)| Some((id.clone(), latest.take()?)));
        new.flatten().collect()
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// The other side needs a whole picture to go on.
    whole: AtomicBool,
    /// Something else is shown now: nothing of what was before is sent again.
    changed: AtomicBool,
}

/// What our side shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The one chosen in the settings.
    Webcam(i32),
    Screen(Target),
}

enum Source {
    Camera(Camera),
    Screen(Capture),
}

/// A picture to send.
struct Seen {
    picture: RgbImage,
    screen: bool,
}

impl Source {
    fn take(&self) -> Option<Seen> {
        let (picture, screen) = match self {
            Self::Camera(camera) => (camera.take(), false),
            Self::Screen(capture) => (capture.take(), true),
        };
        picture.map(|picture| Seen { picture, screen })
    }
}

type Slot = Arc<Mutex<Option<Source>>>;

fn held(slot: &Slot) -> MutexGuard<'_, Option<Source>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Our camera or screen, coded for the call. It turns off once this is dropped.
pub struct Eye {
    shared: Arc<Shared>,
    /// Changes when something else is chosen, while what is sent goes on.
    source: Slot,
    turn_on: Box<dyn Fn(View) -> Source + Send + Sync>,
}

impl Drop for Eye {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        *held(&self.source) = None;
    }
}

impl Eye {
    /// `tell` is called when `mine` has a new picture, and `failed` if there is nothing to show
    /// any more or Windows cannot code it; it gets whether that was our screen.
    pub fn open(
        view: View,
        mine: Latest,
        tell: impl Fn() + Send + Sync + Clone + 'static,
        failed: impl Fn(bool) + Send + Sync + Clone + 'static,
    ) -> (Self, Receiver<Vec<u8>>) {
        let without = failed.clone();
        let shares = Arc::new(AtomicBool::default());
        let own = shares.clone();
        let turn_on = move |view| {
            let screen = matches!(view, View::Screen(_));
            own.store(screen, Ordering::Relaxed);
            let (mine, tell, without) = (mine.clone(), tell.clone(), without.clone());
            let show = move |seen| match seen {
                Some(mut picture) => {
                    if !screen {
                        mirror(&mut picture);
                    }
                    if mine.put(picture) {
                        tell();
                    }
                }
                None => without(screen),
            };
            match view {
                View::Webcam(webcam) => Source::Camera(Camera::for_call(webcam, show)),
                View::Screen(target) => Source::Screen(Capture::start(target, show)),
            }
        };
        let source: Slot = Arc::new(Mutex::new(Some(turn_on(view))));
        let own = source.clone();
        let see = move || held(&own).as_ref().and_then(Source::take);
        let failed = move || failed(shares.load(Ordering::Relaxed));
        let (shared, coded) = Self::watch(see, failed);
        let eye = Self {
            shared,
            source,
            turn_on: Box::new(turn_on),
        };
        (eye, coded)
    }

    /// Something else from now on.
    pub fn see_with(&self, view: View) {
        let mut source = held(&self.source);
        // Off first: it could be the same one.
        *source = None;
        self.shared.changed.store(true, Ordering::Relaxed);
        *source = Some((self.turn_on)(view));
    }

    /// Separate from the camera, so that it can be tested without one.
    fn watch(
        see: impl Fn() -> Option<Seen> + Send + 'static,
        failed: impl Fn() + Send + 'static,
    ) -> (Arc<Shared>, Receiver<Vec<u8>>) {
        let shared = Arc::new(Shared::default());
        let (out, coded) = bounded(WAITING);
        let own = shared.clone();
        let started = std::thread::Builder::new()
            .name("eye".into())
            .spawn(move || {
                if send(&own, &see, &out).is_err() && !own.stop.load(Ordering::Relaxed) {
                    failed();
                }
            });
        // Without a thread the other side sees nothing; the call goes on.
        drop(started);
        (shared, coded)
    }

    pub fn whole_picture(&self) {
        self.shared.whole.store(true, Ordering::Relaxed);
    }
}

struct Coder {
    screen: bool,
    size: (u32, u32),
    encoder: Encoder,
}

fn send(
    shared: &Shared,
    see: &impl Fn() -> Option<Seen>,
    out: &Sender<Vec<u8>>,
) -> crate::h264::Result<()> {
    let each = Duration::from_secs(1) / PACE;
    let mut next = Instant::now();
    let mut coder: Option<Coder> = None;
    let mut latest = vec![];
    while !shared.stop.load(Ordering::Relaxed) {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        // The call counts pictures as time, so one that is late is not made up for.
        next = (next + each).max(Instant::now());
        if shared.changed.swap(false, Ordering::Relaxed) {
            coder = None;
        }
        if let Some(Seen { picture, screen }) = see() {
            let side = if screen { screen::SIDE } else { SIDE };
            let size = match &coder {
                // A camera keeps its size, but a window that is shown can change it.
                Some(known) if !known.screen && !screen => known.size,
                _ => coded_size(picture.dimensions(), side),
            };
            if !matches!(&coder, Some(known) if (known.screen, known.size) == (screen, size)) {
                // The old one goes first, so that there are never two.
                drop(coder.take());
                let rate = if screen { SCREEN_RATE } else { RATE };
                coder = Some(Coder {
                    screen,
                    size,
                    encoder: Encoder::new(size, rate)?,
                });
            }
            latest = pixels::nv12_of_rgb(&smaller(&picture, size), size);
        }
        // A camera that is slower than the call shows its last picture again.
        let Some(Coder { encoder, .. }) = &mut coder else {
            continue;
        };
        let whole = shared.whole.swap(false, Ordering::Relaxed);
        for unit in encoder.encode(&latest, whole)? {
            match out.try_send(unit) {
                Ok(()) => {}
                // Those after it build on this one.
                Err(TrySendError::Full(_)) => shared.whole.store(true, Ordering::Relaxed),
                Err(TrySendError::Closed(_)) => return Ok(()),
            }
        }
    }
    Ok(())
}

/// The same shape with both sides even, and none longer than `most`.
fn coded_size(from: (u32, u32), most: u32) -> (u32, u32) {
    let (width, height) = match from.0.max(from.1) > most {
        true => pixels::fitting(from, (most, most)),
        false => from,
    };
    ((width & !1).max(2), (height & !1).max(2))
}

fn smaller(image: &RgbImage, size: (u32, u32)) -> Vec<u8> {
    if image.dimensions() == size {
        return image.as_raw().clone();
    }
    let part = pixels::middle(image.dimensions(), size);
    pixels::draw_rgb(image, image.dimensions(), part, size)
}

/// People know themselves from the mirror. Only what they see of themselves is turned.
fn mirror(picture: &mut Picture) {
    let across = picture.width.max(1) as usize * 3;
    for line in picture.rgb.chunks_exact_mut(across) {
        line.as_chunks_mut::<3>().0.reverse();
    }
}

/// Says something to whoever opened a [`screen`].
type Word = Arc<dyn Fn() + Send + Sync>;

/// Where the call puts what it gets from the others. `tell` is called when `faces` has a new
/// picture, and `lost` when one is needed that does not build on others.
pub fn screen(
    faces: &Faces,
    tell: impl Fn() + Send + Sync + 'static,
    lost: impl Fn() + Send + Sync + 'static,
) -> Sender<VideoFrame> {
    let (coded, arriving) = bounded(ARRIVING);
    let (theirs, crowd) = (faces.theirs.clone(), faces.crowd.clone());
    let (tell, lost): (Word, Word) = (Arc::new(tell), Arc::new(lost));
    let started = std::thread::Builder::new()
        .name("face".into())
        .spawn(move || show_all(&arriving, theirs, &crowd, &tell, &lost));
    // Without a thread there is no picture, but still the sound.
    drop(started);
    coded
}

fn show_all(
    arriving: &Receiver<VideoFrame>,
    theirs: Latest,
    crowd: &Crowd,
    tell: &Word,
    lost: &Word,
) {
    let mut other = Screen::new(theirs, tell.clone(), lost.clone());
    // Each has a thread of its own, or a full call would be too much for one.
    let mut screens: HashMap<String, (Latest, Sender<VideoFrame>)> = HashMap::new();
    while let Ok(frame) = arriving.recv_blocking() {
        let Some(who) = frame.sender.as_ref().map(|who| who.to_non_ad_string()) else {
            // Late ones are only needed for those after them.
            if other.show(&frame, arriving.is_empty()).is_none() {
                return;
            }
            continue;
        };
        // Whoever is not looked at any more gives everything back.
        screens.retain(|who, (latest, _)| crowd.place(who).as_ref() == Some(latest));
        let Some(place) = crowd.place(&who) else {
            continue;
        };
        let (_, screen) = screens.entry(who.clone()).or_insert_with(|| {
            let (coded, arriving) = bounded::<VideoFrame>(ARRIVING);
            let (latest, tell, lost) = (place.clone(), tell.clone(), lost.clone());
            let thread = std::thread::Builder::new().name("face".into());
            drop(thread.spawn(move || {
                let mut screen = Screen::new(latest, tell, lost);
                while let Ok(frame) = arriving.recv_blocking() {
                    if screen.show(&frame, arriving.is_empty()).is_none() {
                        break;
                    }
                }
            }));
            (place, coded)
        });
        // This PC is too slow for them. The next ones build on what is missing now, so it
        // begins anew.
        if screen.try_send(frame).is_err() {
            screens.remove(&who);
        }
    }
}

/// Decodes the video of one person. It belongs to the thread that made its first picture.
struct Screen {
    latest: Latest,
    tell: Word,
    lost: Word,
    decoder: Option<Decoder>,
}

impl Screen {
    fn new(latest: Latest, tell: Word, lost: Word) -> Self {
        Self {
            latest,
            tell,
            lost,
            decoder: None,
        }
    }

    /// `None` if this PC cannot show videos. Without `seen` it is only remembered.
    fn show(&mut self, frame: &VideoFrame, seen: bool) -> Option<()> {
        if self.decoder.is_none() {
            if !frame.keyframe {
                (self.lost)();
                return Some(());
            }
            self.decoder = Decoder::new().ok();
        }
        // Clockwise; the call counts the other way.
        let turns = (4 - frame.orientation % 4) % 4;
        match self.decoder.as_mut()?.decode(&frame.data, turns, seen) {
            Ok(Some(((width, height), rgb))) => {
                let new = self.latest.put(Picture {
                    row: 0,
                    width,
                    height,
                    rgb,
                    preview: false,
                    full: true,
                });
                if new {
                    (self.tell)();
                }
            }
            Ok(None) => {}
            Err(_) => {
                self.decoder = None;
                (self.lost)();
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Tells = std::sync::mpsc::Receiver<()>;

    fn plain(size: (u32, u32), colour: [u8; 3], screen: bool) -> Seen {
        let picture = RgbImage::from_pixel(size.0, size.1, image::Rgb(colour));
        Seen { picture, screen }
    }

    /// One coded picture of this colour, from somebody in a group.
    fn coded(who: &str, colour: [u8; 3]) -> VideoFrame {
        let size = (320, 240);
        let picture = plain(size, colour, false).picture;
        let nv12 = pixels::nv12_of_rgb(&picture, size);
        let mut encoder = Encoder::new(size, RATE).unwrap();
        let unit = std::iter::repeat_with(|| encoder.encode(&nv12, true).unwrap());
        let unit = unit.take(5).flatten().next().unwrap();
        let frame = VideoFrame::builder().data(unit).orientation(0);
        let frame = frame.keyframe(true).timestamp(0).generation(0);
        frame.sender(who.parse().unwrap()).build()
    }

    fn close(a: u8, b: u8) -> bool {
        a.abs_diff(b) < 12
    }

    /// Sends pictures as a call does, one after the other, until `look` finds something.
    /// Now and then Windows gives the first one only after the second.
    fn once_seen<T>(tells: &Tells, send: impl Fn(), mut look: impl FnMut() -> Option<T>) -> T {
        for _ in 0..50 {
            send();
            let _ = tells.recv_timeout(Duration::from_millis(200));
            if let Some(seen) = look() {
                return seen;
            }
        }
        panic!("no picture came");
    }

    #[test]
    fn everybody_has_a_picture_of_their_own_and_only_while_looked_at() {
        if Encoder::new((64, 64), RATE).is_err() {
            return eprintln!("no H.264 here");
        }
        let faces = Faces::default();
        let (told, tells) = std::sync::mpsc::channel();
        let sink = screen(&faces, move || told.send(()).unwrap_or_default(), || {});
        let (rani, budi) = ("111@lid", "222@lid");
        let (red, blue) = (coded(rani, [200, 40, 60]), coded(budi, [40, 60, 200]));
        let send = || {
            sink.send_blocking(red.clone()).unwrap();
            sink.send_blocking(blue.clone()).unwrap();
        };
        faces.crowd.look_at(&[rani.into(), budi.into()]);
        let mut all = HashMap::new();
        let seen = once_seen(&tells, send, || {
            all.extend(faces.crowd.take());
            (all.len() == 2).then(|| std::mem::take(&mut all))
        });
        assert!(close(seen[rani].rgb[0], 200) && close(seen[rani].rgb[2], 60));
        assert!(close(seen[budi].rgb[0], 40) && close(seen[budi].rgb[2], 200));
        // On another page now: nothing is made for the first one.
        faces.crowd.look_at(&[budi.into()]);
        let seen = once_seen(&tells, send, || {
            Some(faces.crowd.take()).filter(|seen| !seen.is_empty())
        });
        assert_eq!((seen.len(), seen[0].0.as_str()), (1, budi));
        assert!(faces.theirs.take().is_none());
        // The threads end with the call.
        drop(sink);
        let mut end = std::iter::repeat_with(|| tells.recv_timeout(Duration::from_secs(5)));
        let end = end.find(|told| told.is_err());
        let over = std::sync::mpsc::RecvTimeoutError::Disconnected;
        assert_eq!(end, Some(Err(over)));
    }

    #[test]
    fn nothing_of_the_screen_is_sent_once_the_camera_is_back() {
        if Encoder::new((64, 64), RATE).is_err() {
            return eprintln!("no H.264 here");
        }
        // What is shown, and whether there is a picture of it.
        let shown = Arc::new(Mutex::new(Some(true)));
        let own = shared_view(&shown);
        let (eye, coded) = Eye::watch(own, || panic!("it works"));
        let wide = |unit: Vec<u8>| {
            let mut decoder = Decoder::new().unwrap();
            let mut seen = decoder.decode(&unit, 0, true).unwrap();
            // Some give the first picture only after the second.
            if seen.is_none() {
                seen = decoder.decode(&unit, 0, true).unwrap();
            }
            seen.map(|((width, _), _)| width)
        };
        assert_eq!(wide(coded.recv_blocking().unwrap()), Some(1280));
        *shown.lock().unwrap() = None;
        eye.changed.store(true, Ordering::Relaxed);
        // Those on their way may still come, then nothing. A slow or busy PC needs a
        // while for each, so wait for quiet instead of for a fixed time.
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut quiet = Instant::now();
        while quiet.elapsed() < Duration::from_secs(2) {
            if coded.try_recv().is_ok() {
                quiet = Instant::now();
            }
            assert!(Instant::now() < deadline, "the screen is still sent");
            std::thread::sleep(Duration::from_millis(20));
        }
        *shown.lock().unwrap() = Some(false);
        assert_eq!(wide(coded.recv_blocking().unwrap()), Some(320));
        eye.stop.store(true, Ordering::Relaxed);
    }

    fn shared_view(
        shown: &Arc<Mutex<Option<bool>>>,
    ) -> impl Fn() -> Option<Seen> + Send + 'static + use<> {
        let shown = shown.clone();
        move || {
            shown.lock().unwrap().map(|screen| {
                let size = if screen { (2560, 1440) } else { (320, 240) };
                plain(size, [90, 90, 90], screen)
            })
        }
    }

    #[test]
    fn what_the_camera_sees_arrives_on_the_other_side() {
        assert_eq!(coded_size((1280, 720), SIDE), (640, 360));
        assert_eq!(coded_size((321, 241), SIDE), (320, 240));
        assert_eq!(coded_size((1, 9000), SIDE), (2, 640));
        if Encoder::new((64, 64), RATE).is_err() {
            return eprintln!("no H.264 here");
        }
        let (eye, coded) = Eye::watch(
            || Some(plain((320, 240), [200, 40, 60], false)),
            || panic!("it works"),
        );
        let faces = Faces::default();
        let (told, tells) = std::sync::mpsc::channel();
        let (asked, asks) = std::sync::mpsc::channel();
        let sink = screen(
            &faces,
            move || told.send(()).unwrap_or_default(),
            move || asked.send(()).unwrap_or_default(),
        );
        let frame = |data, keyframe| {
            let frame = VideoFrame::builder().data(data).orientation(3);
            frame.keyframe(keyframe).timestamp(0).generation(0).build()
        };
        let first = coded.recv_blocking().unwrap();
        // In the middle of a video there is nothing to begin with.
        sink.send_blocking(frame(first.clone(), false)).unwrap();
        asks.recv_timeout(Duration::from_secs(5)).unwrap();
        let send = || sink.send_blocking(frame(first.clone(), true)).unwrap();
        let seen = once_seen(&tells, send, || faces.theirs.take());
        assert_eq!((seen.width, seen.height), (240, 320));
        assert!(seen.rgb[0].abs_diff(200) < 8 && seen.rgb[1].abs_diff(40) < 8);
        // One is asked for in the middle, and comes.
        while coded.try_recv().is_ok() {}
        eye.whole.store(true, Ordering::Relaxed);
        let whole = |unit: &Vec<u8>| {
            unit.windows(4)
                .any(|w| w[..3] == [0, 0, 1] && w[3] & 31 == 5)
        };
        assert!((0..15).any(|_| whole(&coded.recv_blocking().unwrap())));
        // Nothing more once it is to stop.
        eye.stop.store(true, Ordering::Relaxed);
        while coded.recv_blocking().is_ok() {}
    }

    #[test]
    fn a_mirror_turns_left_and_right() {
        let mut picture = Picture {
            row: 0,
            width: 2,
            height: 1,
            rgb: vec![1, 2, 3, 4, 5, 6],
            preview: false,
            full: true,
        };
        mirror(&mut picture);
        assert_eq!(picture.rgb, [4, 5, 6, 1, 2, 3]);
    }
}
