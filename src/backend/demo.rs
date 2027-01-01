//! Fake data, no network: for UI work, tests, benchmarks and screenshots.
use super::{Backend, Updates, handle_local};
use crate::model::{
    Audience, Branch, Business, Call, Caller, ChatAction, Command, Community, Connection, Frame,
    Info, Kind, LinkedCall, Media, Member, Mention, MessageKey, Moving, NewMessage, Open, Outcome,
    Paper, PastCall, Picture, Place, Presence, PrivacyItem, Release, Rules, STATUS, Spot, Stage,
    Status, Sticker, Target, UiUpdate, Update, Wish,
};
use crate::say;
use crate::store::Store;
use crate::story::PAPERS;
use crate::view;
use rusqlite::Result;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc::UnboundedReceiver;

const CHATS: [(&str, bool); 8] = [
    ("Keluarga", true),
    ("Dina", false),
    ("Panitia Acara", true),
    ("Bagas", false),
    ("Kelas Pagi", true),
    ("Sari", false),
    ("Tim Futsal", true),
    ("Pak Joko", false),
];
const LINES: [&str; 6] = [
    "Oke 👍",
    "Besok jadi kumpul jam 7?",
    "Jangan lupa bawa laptop sama charger ya 😂",
    "Aku baru sampai, tadi hujannya deras banget jadi neduh dulu di dekat stasiun. Kalian mulai saja duluan.",
    "Daftarnya:\n1. Air minum\n2. Kabel\n3. Spidol",
    "Siap, *makasih* ya! Lokasinya di https://example.com/peta",
];
const PEOPLE: [&str; 4] = ["Rani", "Bagas", "Dina", "Yoga"];
/// Not in the address book. A number that nobody can have.
const YOGA: &str = "6280012345678@s.whatsapp.net";
/// Fixed so that screenshots and benchmarks are repeatable (2026-01-01 UTC).
const EPOCH: i64 = 1_767_225_600;

/// A made-up landscape, so the demo needs no photos of anyone.
/// Every other link has a wide picture.
fn card_of(url: &str) -> crate::model::Preview {
    let wide = url.len().is_multiple_of(2);
    crate::model::Preview {
        title: "Peta kegiatan warga".into(),
        text: "Lokasi kumpul, parkir, dan jalur kerja bakti minggu ini. Titik kumpul pindah ke balai warga kalau hujan.".into(),
        url: url.into(),
        width: if wide { 800 } else { 160 },
        height: if wide { 420 } else { 160 },
        ..Default::default()
    }
}

/// One of the chats is with a business.
fn garage() -> Business {
    let mut open: Vec<_> = (0..5).map(|day| (day, Open::Between(480, 1020))).collect();
    open.push((5, Open::Between(480, 720)));
    Business {
        kind: "Bengkel motor".into(),
        about: "Servis, ganti oli, dan suku cadang. Bisa dijemput untuk sekitar sini.".into(),
        address: "Jl. Contoh No. 12, dekat balai warga".into(),
        email: "halo@example.com".into(),
        sites: vec!["https://example.com/bengkel".into()],
        hours: view::hours(&open),
        // A number that nobody can have.
        catalog: "https://wa.me/c/6280012345678".into(),
    }
}

/// Made up: the demo asks nothing on the internet.
fn streets(middle: Place, zoom: u8, width: u32, height: u32) -> Picture {
    let street = |x: u32, y: u32| (x + y / 3) % 140 < 9 || (y + x / 5) % 110 < 7;
    let shade = (middle.east as u32 / 1000 + u32::from(zoom)) % 12;
    let dots = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
    let rgb = dots.flat_map(|(x, y)| match street(x + shade * 20, y) {
        true => [250, 250, 246],
        false => [214, 224, 210],
    });
    Picture {
        row: 0,
        width,
        height,
        rgb: rgb.collect(),
        preview: false,
        full: false,
    }
}

fn landscape(row: i64, width: u32, height: u32) -> Picture {
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    let (w, h) = (width as f32, height as f32);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (x as f32 / w, y as f32 / h);
            let hills = |base: f32, size: f32, waves: f32| base + size * (u * waves).sin();
            let sun = ((u - 0.72) * w / h).hypot(v - 0.3) < 0.09;
            let color = if v > hills(0.8, 0.05, 9.) {
                [38, 70, 83]
            } else if v > hills(0.64, 0.09, 5.) {
                [42, 111, 118]
            } else if sun {
                [255, 236, 179]
            } else {
                [244, (150. + 70. * v) as u8, (97. + 60. * v) as u8]
            };
            rgb.extend(color);
        }
    }
    Picture {
        row,
        width,
        height,
        rgb,
        preview: false,
        full: false,
    }
}

/// Names the file that is played instead of any other.
const FILM: &str = "WALRUST_DEMO_FILM";

/// A sticker drawn here: a face that hops if it moves.
fn face(side: u32, hash: &str, moves: bool) -> Moving {
    let colors = [
        [250, 204, 21],
        [74, 222, 128],
        [96, 165, 250],
        [251, 113, 133],
    ];
    let color: [u8; 3] = colors[hash.bytes().map(usize::from).sum::<usize>() % 4];
    let count = if moves { 12 } else { 1 };
    let frame = |i: u32| {
        let turn = i as f32 / count as f32 * std::f32::consts::TAU;
        let middle = 0.55 - 0.08 * turn.sin().abs();
        let mut rgba = Vec::with_capacity((side * side * 4) as usize);
        for p in 0..side * side {
            let (x, y) = (p % side, p / side);
            let x = (x as f32 + 0.5) / side as f32 - 0.5;
            let y = (y as f32 + 0.5) / side as f32 - middle;
            let eye = (x.abs() - 0.13).hypot(y + 0.08) < 0.045;
            let mouth = y > 0.05 && (x.hypot(y - 0.03) - 0.17).abs() < 0.025;
            let cover = ((0.4 - x.hypot(y)) * side as f32).clamp(0., 1.);
            let shown = if eye || mouth { [40, 30, 20] } else { color };
            rgba.extend(shown.map(|c| (f32::from(c) * cover) as u8));
            rgba.push((255. * cover) as u8);
        }
        Frame::new(&rgba, side, (i + 1) * 80)
    };
    Moving {
        width: side,
        height: side,
        frames: (0..count).map(frame).collect(),
        more: false,
    }
}

/// Someone in the groups.
fn member(i: usize) -> String {
    match i {
        3 => YOGA.into(),
        _ => format!("demo-person-{i}"),
    }
}

/// Groups have several senders; a direct chat only its peer.
fn person(chat: usize, is_group: bool, i: i64) -> String {
    if is_group {
        member((i % 4) as usize)
    } else {
        format!("demo-peer-{chat}")
    }
}

/// Somebody in front of a wall, as a camera would see them.
pub fn portrait((width, height): (u32, u32), wall: [u8; 3]) -> Picture {
    let (w, h) = (width as f32, height as f32);
    let round = |x: f32, y: f32, at: (f32, f32), size: (f32, f32)| {
        ((x - at.0) / size.0).powi(2) + ((y - at.1) / size.1).powi(2) < 1.
    };
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x as f32 / w, y as f32 / h)));
    let rgb = pixels.flat_map(|(x, y)| {
        let light = 0.75 + 0.25 * (1. - y);
        match (x, y) {
            _ if round(x, y, (0.5, 0.42), (0.13, 0.22)) => [232, 190, 160],
            _ if round(x, y, (0.5, 0.36), (0.16, 0.24)) => [60, 44, 40],
            _ if round(x, y, (0.5, 1.05), (0.32, 0.4)) => [52, 92, 120],
            _ => wall.map(|c| (f32::from(c) * light) as u8),
        }
    });
    Picture {
        row: 0,
        width,
        height,
        rgb: rgb.collect(),
        preview: false,
        full: true,
    }
}

/// Walls behind those who are in a call.
const WALLS: [[u8; 3]; 6] = [
    [196, 160, 120],
    [120, 168, 150],
    [150, 140, 190],
    [196, 130, 130],
    [130, 160, 196],
    [180, 176, 120],
];

/// Shows everybody in a call for as long as it is kept.
struct Filmed(Arc<AtomicBool>);

impl Drop for Filmed {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Filmed {
    fn start(faces: crate::faces::Faces, people: Vec<String>, updates: Updates) -> Self {
        let over = Arc::new(AtomicBool::default());
        let stop = over.clone();
        std::thread::spawn(move || {
            let mut shown: Vec<(String, crate::film::Latest)> = vec![];
            while !stop.load(Ordering::Relaxed) {
                shown.retain(|(who, place)| faces.crowd.place(who).as_ref() == Some(place));
                for (i, who) in people.iter().enumerate() {
                    let known = shown.iter().any(|(id, _)| id == who);
                    if let (false, Some(place)) = (known, faces.crowd.place(who)) {
                        place.put(portrait((640, 480), WALLS[i % WALLS.len()]));
                        shown.push((who.clone(), place));
                        updates(UiUpdate::Seen);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
        Self(over)
    }
}

pub struct DemoBackend {
    store: Store,
    clock: i64,
    call: Option<Call>,
    /// Ends the pictures of the others in a call.
    filmed: Option<Filmed>,
    /// The link whose card is shown while writing.
    looked: String,
}

impl DemoBackend {
    pub fn new(messages_per_chat: i64) -> Result<Self> {
        let mut store = Store::in_memory()?;
        store.batch(|s| {
            for (i, name) in PEOPLE.iter().enumerate().take(3) {
                s.set_person(&member(i), name)?;
            }
            s.set_push_name(YOGA, PEOPLE[3])?;
            s.set_me(&["demo-me".into()]);
            for (i, name) in ["Ayu", "Bima", "Citra"].iter().enumerate() {
                s.set_person(&format!("62800000{i}00@s.whatsapp.net"), name)?;
            }
            for (c, (name, is_group)) in CHATS.iter().enumerate() {
                let chat = format!("demo-{c}");
                s.upsert_chat(&chat, name, *is_group)?;
                s.set_person(&format!("demo-peer-{c}"), name)?;
                for i in 0..messages_per_chat {
                    let mine = i % 3 == 0;
                    s.insert_message(&NewMessage {
                        key: MessageKey {
                            chat: chat.clone(),
                            sender: if mine {
                                String::new()
                            } else {
                                person(c, *is_group, i)
                            },
                            id: i.to_string(),
                        },
                        timestamp: EPOCH - (messages_per_chat - i) * 60 - c as i64 * 3600,
                        kind: Kind::Text,
                        body: LINES[(i as usize + c) % LINES.len()].into(),
                        quoted_id: (i % 11 == 5).then(|| (i - 1).to_string()),
                        status: Status::Read,
                        address: String::new(),
                        mentions: vec![],
                        forwarded: false,
                        expires_at: None,
                        media: None,
                    })?;
                }
                let last = messages_per_chat - 2;
                let sender = if last % 3 == 0 {
                    String::new()
                } else {
                    person(c, *is_group, last)
                };
                let target = MessageKey {
                    chat: chat.clone(),
                    sender,
                    id: last.to_string(),
                };
                let file = |i, body: &str, kind, media| NewMessage {
                    key: MessageKey {
                        chat: chat.clone(),
                        sender: person(c, *is_group, 1),
                        id: format!("file-{i}"),
                    },
                    timestamp: EPOCH - 200 - c as i64 * 3600 + i,
                    kind,
                    body: body.into(),
                    quoted_id: None,
                    status: Status::Read,
                    address: String::new(),
                    mentions: vec![],
                    forwarded: false,
                    expires_at: None,
                    media: Some(media),
                };
                if c == 5 {
                    let missed = "Panggilan video tak terjawab";
                    let mut call = file(9, missed, Kind::Call, Media::default());
                    call.media = None;
                    s.insert_message(&call)?;
                }
                let photo = Media {
                    width: 1600,
                    height: 1000,
                    size: 240_000,
                    ..Media::default()
                };
                let document = Media {
                    name: "Susunan acara.pdf".into(),
                    size: 1_240_000,
                    seconds: 5,
                    ..Media::default()
                };
                s.insert_message(&file(0, "Tempatnya kayak gini", Kind::Image, photo))?;
                s.insert_message(&file(1, &document.name.clone(), Kind::Document, document))?;
                // Sent together: they are shown as one.
                let together = match c {
                    5 => 7,
                    6 => 2,
                    7 => 3,
                    _ => 0,
                };
                for i in 10..10 + together {
                    let photo = Media {
                        width: 1200,
                        height: 1600,
                        size: 310_000,
                        ..Media::default()
                    };
                    s.insert_message(&file(i, "", Kind::Image, photo))?;
                }
                let of = |mime: &str, seconds, width, height| Media {
                    mime: mime.into(),
                    size: 3_400_000,
                    seconds,
                    width,
                    height,
                    ..Media::default()
                };
                // In one chat only: the others stay short.
                if c == 2 {
                    let video = of("video/mp4", 83, 1280, 720);
                    let voice = of("audio/ogg", 14, 0, 0);
                    let mut sticker = of("image/webp", 0, 512, 512);
                    sticker.source = b"demo".to_vec();
                    let named = |hash: &str, moves, sounds| Media {
                        sticker: Sticker {
                            hash: hash.into(),
                            moves,
                            sounds,
                            sound: String::new(),
                            feel: if moves { "😂" } else { "❤" }.into(),
                        },
                        ..sticker.clone()
                    };
                    for (i, (hash, moves, sounds)) in
                        [("a", true, true), ("b", false, false), ("c", true, false)]
                            .into_iter()
                            .enumerate()
                    {
                        s.save_sticker(named(hash, moves, sounds), EPOCH + i as i64)?;
                    }
                    let sticker = named("d", true, true);
                    s.insert_message(&file(2, "Gladi bersih kemarin", Kind::Video, video))?;
                    s.insert_message(&file(3, "", Kind::Audio, voice))?;
                    s.insert_message(&file(4, "", Kind::Sticker, sticker))?;
                    let place = "Balai Warga\nJl. Melati 5";
                    let mut place = file(5, place, Kind::Place, Media::default());
                    place.media = None;
                    s.insert_message(&place)?;
                    let at = Place {
                        north: -6_175_392,
                        east: 106_827_153,
                    };
                    s.set_place(&place.key, at)?;
                    let mut poll = file(6, "Kumpul di mana?", Kind::Poll, Media::default());
                    poll.media = None;
                    s.insert_message(&poll)?;
                    let options = ["Balai warga", "Rumah Rani", "Kafe dekat stasiun"];
                    let options = options.map(String::from);
                    s.add_poll(&poll.key, &options, false, b"demo")?;
                    s.vote(&poll.key, "demo-person-0", &options[1..2], 1)?;
                    s.vote(&poll.key, "demo-person-2", &options[..1], 1)?;
                    s.vote(&poll.key, YOGA, &options[..1], 1)?;
                    s.set_pinned_message(&chat, "file-1")?;
                }
                s.react(&target, "demo-person-0", "👍")?;
                s.react(&target, "demo-person-1", "👍")?;
                s.set_unread(&chat, if c % 3 == 0 { c as u32 + 2 } else { 0 })?;
            }
            s.upsert_chat(STATUS, "Status", true)?;
            // Sender, words, colour, font, whether it was seen and whether it is a photo.
            let updates = [
                ("demo-person-0", "Akhirnya libur!", 3, 0, true, false),
                ("demo-person-0", "Pagi dari puncak", 0, 0, false, true),
                (
                    "demo-person-1",
                    "Ada yang jual sepeda bekas?",
                    7,
                    6,
                    false,
                    false,
                ),
                ("demo-person-2", "Latihan jam 5 ya", 2, 0, true, true),
                ("", "Kopi dulu ☕", 0, 10, true, false),
            ];
            for (i, (sender, text, paper, font, seen, photo)) in updates.into_iter().enumerate() {
                let key = MessageKey {
                    chat: STATUS.into(),
                    sender: sender.into(),
                    id: format!("status-{i}"),
                };
                s.insert_message(&NewMessage {
                    key: key.clone(),
                    timestamp: EPOCH - 900 + i as i64,
                    kind: match photo {
                        true if sender == "demo-person-2" => Kind::Video,
                        true => Kind::Image,
                        false => Kind::Text,
                    },
                    body: text.into(),
                    quoted_id: None,
                    status: if seen {
                        Status::Read
                    } else {
                        Status::Delivered
                    },
                    address: String::new(),
                    mentions: vec![],
                    forwarded: false,
                    expires_at: None,
                    media: photo.then(|| Media {
                        width: 1000,
                        height: 1400,
                        size: 240_000,
                        ..Media::default()
                    }),
                })?;
                if !photo {
                    let paper = PAPERS[paper];
                    s.set_paper(&key, Paper { font, ..paper })?;
                }
                if sender.is_empty() {
                    for who in ["demo-person-0", YOGA] {
                        s.group_receipt(&key.id, who, Status::Read)?;
                    }
                }
            }
            s.upsert_chat("demo@newsletter", "Info Cuaca", true)?;
            s.upsert_chat("demo-warga", "Warga RT 05", true)?;
            s.set_community("demo-warga", "", Community::Itself)?;
            for (chat, community) in [("demo-2", Community::None), ("demo-4", Community::News)] {
                s.set_community(chat, "demo-warga", community)?;
            }
            for (i, _) in CHATS.iter().enumerate().filter(|(_, c)| c.1) {
                // The third one is large, to see what becomes of a long list.
                let more = if i == 2 { 40 } else { 0 };
                let others = (0..more).map(|n| format!("62800555{n:04}@s.whatsapp.net"));
                let known = (0..PEOPLE.len()).map(member);
                let members = known.chain(["demo-me".into()]).chain(others);
                let members = members.enumerate().map(|(n, id)| Member {
                    id,
                    // One group is only written to by others.
                    admin: n == 0 || n == 4 && i != 4,
                    ..Default::default()
                });
                s.set_member_list(&format!("demo-{i}"), &members.collect::<Vec<_>>())?;
                let rules = Rules {
                    quiet: i == 4,
                    approval: i == 2,
                    ..Default::default()
                };
                s.set_rules(&format!("demo-{i}"), rules)?;
            }
            let minute = 60;
            for (n, (who, mine, video, seconds, outcome)) in [
                (member(0), false, false, 0, Outcome::Missed),
                (member(1), true, false, 312, Outcome::Answered),
                (YOGA.into(), false, true, 95, Outcome::Answered),
                (member(2), true, false, 0, Outcome::Missed),
                ("demo-2".into(), false, false, 0, Outcome::Declined),
            ]
            .into_iter()
            .enumerate()
            {
                s.add_call(&PastCall {
                    id: format!("demo-call-{n}"),
                    chat: who,
                    name: String::new(),
                    mine,
                    video,
                    started: EPOCH - (n as i64 * 500 + 20) * minute,
                    seconds,
                    outcome,
                })?;
            }

            s.set_favorite(&member(1), true)?;
            for (i, emoji) in ["😂", "🙏", "👍", "❤️"].iter().enumerate() {
                s.use_emoji(emoji, -(i as i64))?;
            }
            s.set_pinned("demo-0", 1)?;
            s.set_muted("demo-6", i64::MAX)?;
            s.set_archived("demo-7", true)
        })?;
        for m in store.messages("demo-2", None, 9)?.iter().step_by(4) {
            store.set_starred(&m.key, true)?;
        }
        for chat in ["demo-0", "demo-2"] {
            for m in store.messages(chat, None, 40)? {
                if let Some(url) = crate::view::first_link(&m.body) {
                    store.set_preview(&m.key, &card_of(url))?;
                }
            }
        }
        Ok(Self {
            store,
            clock: EPOCH,
            call: None,
            filmed: None,
            looked: String::new(),
        })
    }

    /// Puts people into the call. All but the last have answered.
    fn gather(&mut self, people: Vec<String>, updates: &Updates) -> Result<()> {
        let mut names = vec![];
        for id in &people {
            names.push(self.store.person_name(id)?);
        }
        let Some(call) = &mut self.call else {
            return Ok(());
        };
        let (last, before) = (people.len().max(2) - 1, call.people.len());
        for (i, (id, name)) in people.into_iter().zip(names).enumerate() {
            call.people.retain(|p| p.id != id);
            call.people.push(Caller {
                person: id.clone(),
                id,
                name,
                presence: match i == last || before > 0 {
                    true => Presence::Ringing,
                    false => Presence::Here,
                },
                muted: i == 1,
                sees: call.video,
                volume: 100,
                ..Caller::default()
            });
        }
        updates(UiUpdate::Call(self.call.clone()));
        let call = self.call.iter().filter(|c| c.video);
        let there = call.flat_map(|c| &c.people);
        let there = there.filter(|p| p.presence == Presence::Here);
        let there: Vec<_> = there.map(|p| p.id.clone()).collect();
        if !there.is_empty() {
            let faces = crate::faces::Faces::default();
            faces.mine.put(portrait((480, 360), [110, 150, 190]));
            updates(UiUpdate::Faces(faces.clone()));
            updates(UiUpdate::Seen);
            // Told again: the pictures are of this call from now on.
            updates(UiUpdate::Call(self.call.clone()));
            self.filmed = Some(Filmed::start(faces, there, updates.clone()));
        }
        Ok(())
    }

    fn person(&mut self, who: &str, change: impl FnOnce(&mut Caller)) {
        let mut people = self.call.iter_mut().flat_map(|c| &mut c.people);
        if let Some(p) = people.find(|p| p.id == who) {
            change(p);
        }
    }

    fn send(
        &mut self,
        chat: &str,
        body: String,
        quoted_id: Option<String>,
        forwarded: bool,
        file: Option<(Kind, Media)>,
    ) -> Result<()> {
        let (kind, media) = file.map_or((Kind::Text, None), |(kind, media)| (kind, Some(media)));
        self.clock += 1;
        self.store.insert_message(&NewMessage {
            key: MessageKey {
                chat: chat.into(),
                sender: String::new(),
                id: format!("sent-{}", self.clock),
            },
            timestamp: self.clock,
            kind,
            body,
            quoted_id,
            status: Status::Sent,
            address: String::new(),
            mentions: vec![],
            forwarded,
            expires_at: None,
            media,
        })?;
        Ok(())
    }

    fn show_stickers(&self, updates: &Updates) -> Result<()> {
        updates(UiUpdate::Stickers {
            saved: self.store.saved_stickers()?,
            used: self.store.used_stickers()?,
            received: self.store.received_stickers(0)?,
        });
        Ok(())
    }

    fn handle(&mut self, command: Command, updates: &Updates) -> Result<()> {
        if handle_local(&self.store, &command, updates)? {
            return Ok(());
        }
        let chat = match command {
            Command::SendText {
                chat, text, quoted, ..
            } => {
                let url = crate::view::first_link(&text)
                    .unwrap_or_default()
                    .to_string();
                self.send(&chat, text, quoted.map(|q| q.id), false, None)?;
                if !url.is_empty() && std::mem::take(&mut self.looked) == url {
                    let key = MessageKey {
                        chat: chat.clone(),
                        sender: String::new(),
                        id: format!("sent-{}", self.clock),
                    };
                    self.store.set_preview(&key, &card_of(&url))?;
                }
                updates(UiUpdate::Typing {
                    chat: chat.clone(),
                    names: vec![],
                });
                chat
            }
            Command::Forward { sources, chats } => {
                for source in sources {
                    let Some(m) = self.store.message(&source)? else {
                        continue;
                    };
                    for chat in &chats {
                        let media = self.store.media(m.cursor.row)?.map(|f| (m.kind, f));
                        self.send(chat, m.body.clone(), None, true, media)?;
                    }
                }
                updates(UiUpdate::ChatsChanged(chats));
                return Ok(());
            }
            Command::LoadMembers { chat } => {
                let members = super::wa::groups::to_mention(self.store.member_list(&chat)?);
                updates(UiUpdate::Members { chat, members });
                return Ok(());
            }
            // Someone answers at the same time, to show what that looks like.
            Command::Typing { chat } => {
                updates(UiUpdate::Typing {
                    chat,
                    names: vec![PEOPLE[0].into()],
                });
                return Ok(());
            }
            // `file` is the original's own path here: nothing is copied or deleted.
            Command::SendFiles {
                chat,
                files,
                kind,
                mut caption,
                ..
            } => {
                for file in files {
                    let size = std::fs::metadata(&file).map_or(0, |m| m.len());
                    let shown = crate::media::load(0, &file, 1600).filter(|_| kind == Kind::Image);
                    let name = match kind {
                        Kind::Document => crate::media::file_name(&file),
                        _ => String::new(),
                    };
                    let caption = std::mem::take(&mut caption);
                    let body = match (name.as_str(), caption.as_str()) {
                        ("", _) => caption,
                        (_, "") => name.clone(),
                        _ => format!("{name}\n{caption}"),
                    };
                    let media = Media {
                        name,
                        size,
                        width: shown.as_ref().map_or(0, |p| p.width),
                        height: shown.as_ref().map_or(0, |p| p.height),
                        file: file.display().to_string(),
                        ..Media::default()
                    };
                    self.send(&chat, body, None, false, Some((kind, media)))?;
                }
                chat
            }
            // Made up here: the demo never uses the network.
            Command::LookUp { url } => {
                if !url.is_empty() {
                    updates(UiUpdate::Card(card_of(&url)));
                }
                self.looked = url;
                return Ok(());
            }
            Command::DropCard => {
                self.looked.clear();
                return Ok(());
            }
            Command::LoadPicture { row, side, full } => {
                let Some(media) = self.store.media(row)? else {
                    if let Some(map) = self.store.map(row)? {
                        updates(match crate::media::load_card(row, &map, side * 2) {
                            Some(map) => UiUpdate::Picture(map),
                            None => UiUpdate::PictureFailed(row),
                        });
                        return Ok(());
                    }
                    let card = self.store.preview(row)?.filter(|c| c.width > 0);
                    updates(match card {
                        Some(c) => {
                            UiUpdate::Picture(landscape(row, side, side * c.height / c.width))
                        }
                        None => UiUpdate::PictureFailed(row),
                    });
                    return Ok(());
                };
                if !media.sticker.hash.is_empty() {
                    let moving = face(side.min(240), &media.sticker.hash, media.sticker.moves);
                    updates(UiUpdate::Sticker { row, side, moving });
                    return Ok(());
                }
                let picture = if media.mime.starts_with("video/") && !media.file.is_empty() {
                    Some(crate::media::dark(row))
                } else if media.file.is_empty() {
                    Some(landscape(
                        row,
                        side,
                        side * media.height / media.width.max(1),
                    ))
                } else {
                    crate::media::load(row, Path::new(&media.file), side)
                };
                updates(match picture {
                    Some(p) => UiUpdate::Picture(Picture { full, ..p }),
                    None => UiUpdate::PictureFailed(row),
                });
                return Ok(());
            }
            Command::LoadAvatar { id } => {
                // Some have a photo, the others show their initials.
                let has = ["demo-0", "demo-2", "demo-5", "demo-me", "demo-person-1"]
                    .contains(&id.as_str());
                let picture = has.then(|| landscape(0, 96, 96));
                updates(UiUpdate::Avatar { id, picture });
                return Ok(());
            }
            Command::ViewAvatar { id, side } => {
                let picture = Some(landscape(0, side.min(640), side.min(640)));
                updates(UiUpdate::AvatarFull { id, picture });
                return Ok(());
            }
            Command::SendVoice { chat, voice, .. } => {
                let media = Media {
                    mime: "audio/ogg".into(),
                    seconds: voice.seconds,
                    ..Media::default()
                };
                self.send(
                    &chat,
                    String::new(),
                    None,
                    false,
                    Some((Kind::Audio, media)),
                )?;
                chat
            }
            Command::Chat { chat, action } => {
                match action {
                    ChatAction::Pin(on) => {
                        self.store.set_pinned(&chat, i64::from(on) * self.clock)?
                    }
                    ChatAction::Archive(on) => self.store.set_archived(&chat, on)?,
                    ChatAction::Lock(on) => self.store.set_chat_locked(&chat, on)?,
                    ChatAction::Mute(until) => self.store.set_muted(&chat, until)?,
                    ChatAction::Unread(on) => {
                        self.store.set_marked(&chat, on)?;
                    }
                    ChatAction::Block(blocked) => updates(UiUpdate::Blocked {
                        id: chat.clone(),
                        blocked,
                    }),
                    ChatAction::Delete => self.store.delete_chat(&chat)?,
                    ChatAction::Clear => self.store.clear_chat(&chat)?,
                    ChatAction::Timer(seconds) => self.store.set_expiration(&chat, seconds)?,
                    ChatAction::Rename(name) => self.store.upsert_chat(&chat, &name, true)?,
                    ChatAction::Rule(rule, on) => {
                        let mut rules = self.store.rules(&chat)?;
                        rules.set(rule, on);
                        self.store.set_rules(&chat, rules)?;
                        self.handle(Command::LoadInfo { id: chat.clone() }, updates)?;
                    }
                    ChatAction::Leave
                    | ChatAction::Admit(..)
                    | ChatAction::Describe(_)
                    | ChatAction::Add(_)
                    | ChatAction::Remove(_)
                    | ChatAction::Admin(..) => {
                        updates(UiUpdate::Error("Anggota di mode demo cuma contoh.".into()));
                    }
                }
                chat
            }
            Command::Star { target, on } => {
                self.store.set_starred(&target, on)?;
                target.chat
            }
            Command::DeleteForMe { target } => {
                self.store.delete_message(&target)?;
                target.chat
            }
            Command::LoadInfo { id } => {
                let is_group = CHATS
                    .iter()
                    .enumerate()
                    .any(|(i, c)| c.1 && id == format!("demo-{i}"));
                let members = self.store.member_list(&id)?;
                let timer = self.store.expiration(&id)?;
                let rules = self.store.rules(&id)?;
                if rules.approval {
                    let asks = |id: &str, name: &str| Member {
                        id: id.into(),
                        name: name.into(),
                        number: view::number(id),
                        ..Default::default()
                    };
                    updates(UiUpdate::Requests {
                        chat: id.clone(),
                        people: vec![
                            asks("6280011112222@s.whatsapp.net", "~Laras"),
                            asks("6280033334444@s.whatsapp.net", "~Hendra"),
                        ],
                    });
                }
                let about = "Info kegiatan warga. Tolong tidak kirim iklan.\n\nJadwal: https://example.com/jadwal\n1. Kerja bakti tiap Minggu pagi, kumpul di balai warga jam 6.\n2. Iuran dibayar sebelum tanggal 10.\n3. Rapat bulanan di minggu pertama.\n4. Titip kunci balai ke Rani.\n5. Lapor lampu jalan mati di sini.";
                updates(UiUpdate::Info(Info {
                    name: self.store.chat_name(&id)?,
                    saved: self.store.is_saved(&id)?,
                    about: if is_group {
                        about.into()
                    } else {
                        "Sibuk, chat dulu ya".into()
                    },
                    members,
                    common: self.store.common_groups(&id)?,
                    timer,
                    rules,
                    business: (id == "demo-7").then(garage),
                    id,
                    blocked: false,
                }));
                return Ok(());
            }
            Command::CreatePoll {
                chat,
                question,
                options,
                many,
            } => {
                self.send(&chat, question, None, false, None)?;
                let id = format!("sent-{}", self.clock);
                self.store.make(&chat, &id, Kind::Poll)?;
                let sender = String::new();
                let key = MessageKey {
                    chat: chat.clone(),
                    sender,
                    id,
                };
                self.store.add_poll(&key, &options, many, b"demo")?;
                chat
            }
            Command::Vote { target, options } => {
                self.store.vote(&target, "", &options, i64::MAX)?;
                target.chat
            }
            Command::Pin { target, on } => {
                if on {
                    self.store.set_pinned_message(&target.chat, &target.id)?;
                } else {
                    self.store.unpin_message(&target.chat, &target.id)?;
                }
                target.chat
            }
            Command::CreateGroup { name, .. } => {
                let id = format!("demo-group-{}", self.clock);
                self.store.upsert_chat(&id, &name, true)?;
                updates(UiUpdate::Started(id.clone()));
                id
            }
            Command::LoadInvite { .. } => {
                updates(UiUpdate::Invite("https://chat.whatsapp.com/contoh".into()));
                return Ok(());
            }
            Command::LoadPrivacy | Command::SetPrivacy(..) => {
                let shown = |item| match item {
                    PrivacyItem::LastSeen => Audience::Contacts,
                    PrivacyItem::Photo => Audience::Except,
                    _ => Audience::Everyone,
                };
                updates(UiUpdate::Profile {
                    about: None,
                    username: Some("contoh.akun".into()),
                });
                updates(UiUpdate::Privacy {
                    about: "Sibuk, chat dulu ya".into(),
                    items: PrivacyItem::ALL.map(|i| (i, shown(i))).into(),
                    blocked: vec![Mention {
                        address: "6280000@s.whatsapp.net".into(),
                        name: "Penjual pulsa".into(),
                    }],
                });
                return Ok(());
            }
            Command::SaveContact {
                who, first, last, ..
            } => {
                let name = format!("{first} {last}").trim().to_string();
                let id = match who.contains('@') {
                    true => who,
                    false => format!("{who}@s.whatsapp.net"),
                };
                self.store.set_person(&id, &name)?;
                updates(UiUpdate::ContactSaved);
                return Ok(());
            }
            Command::SecurityCode(id) => {
                // Made up, and plainly so.
                let codes = ["1234567890".repeat(6), "0987654321".repeat(6)];
                updates(UiUpdate::SecurityCode { id, codes });
                return Ok(());
            }
            Command::ForgetContact(id) => {
                self.store.set_person(&id, "")?;
                updates(UiUpdate::ContactSaved);
                return Ok(());
            }
            Command::StartCall { chat, video } => {
                let known = self.store.chats()?.into_iter().find(|c| c.id == chat);
                self.call = Some(Call {
                    name: known.map_or_else(String::new, |c| c.name),
                    chat,
                    stage: Stage::Active,
                    video,
                    camera: video,
                    sees: video,
                    ..Call::default()
                });
                updates(UiUpdate::Call(self.call.clone()));
                if video {
                    let faces = crate::faces::Faces::default();
                    faces.theirs.put(portrait((640, 480), [196, 160, 120]));
                    faces.mine.put(portrait((480, 360), [110, 150, 190]));
                    updates(UiUpdate::Faces(faces));
                    updates(UiUpdate::Seen);
                }
                return Ok(());
            }
            Command::StartGroupCall {
                chat,
                people,
                video,
            } => {
                let mut call = Call {
                    group: true,
                    apart: true,
                    stage: Stage::Active,
                    video,
                    camera: video,
                    ..Call::default()
                };
                let known = self.store.chats()?;
                let group = known.into_iter().find(|c| Some(&c.id) == chat.as_ref());
                call.name = group.map_or_else(|| "Panggilan grup".into(), |c| c.name);
                call.chat = chat.unwrap_or_default();
                self.call = Some(call);
                return self.gather(people, updates);
            }
            Command::CallMore(people) => return self.gather(people, updates),
            Command::MakeCallLink { video } => {
                let kind = if video { "video" } else { "voice" };
                let link = format!("https://call.whatsapp.com/{kind}/contoh");
                updates(UiUpdate::CallLink(link));
                return Ok(());
            }
            Command::LookAtCallLink(url) => {
                updates(UiUpdate::LinkedCall(LinkedCall {
                    video: url.contains("/video/"),
                    url,
                    name: PEOPLE[0].into(),
                    waits: false,
                }));
                return Ok(());
            }
            Command::JoinCallLink { url, camera } => {
                self.call = Some(Call {
                    group: true,
                    apart: true,
                    stage: Stage::Connecting,
                    name: "Panggilan lewat link".into(),
                    video: url.contains("/video/"),
                    camera,
                    link: url,
                    approval: Some(false),
                    ..Call::default()
                });
                return self.gather(vec![], updates);
            }
            Command::RingAgain(who) => {
                self.person(&who, |p| p.presence = Presence::Ringing);
                updates(UiUpdate::Call(self.call.clone()));
                return Ok(());
            }
            Command::Volume { who, percent } => {
                self.person(&who, |p| p.volume = percent);
                updates(UiUpdate::Call(self.call.clone()));
                return Ok(());
            }
            // Made up: what is open on this PC is nobody's business in a demo.
            Command::LookForScreens => {
                let source = |target, name: &str, tint| crate::screen::Source {
                    target,
                    name: name.into(),
                    picture: Some(landscape(tint, 320, 180)),
                };
                updates(UiUpdate::Screens(vec![
                    source(Target::Screen(1), "1", 3),
                    source(Target::Screen(2), "2", 4),
                    source(Target::Window(3), "Jadwal kegiatan.xlsx", 5),
                    source(Target::Window(4), "Presentasi", 6),
                ]));
                return Ok(());
            }
            Command::RaiseHand(_)
            | Command::ReactInCall(_)
            | Command::Admit { .. }
            | Command::Approval(_)
            | Command::ShareScreen(_) => {
                if let Some(call) = &mut self.call {
                    match command {
                        Command::RaiseHand(up) => call.hand = up,
                        Command::ReactInCall(emoji) => call.reaction = emoji,
                        Command::Admit { who, .. } => call.waiting.retain(|(id, _)| *id != who),
                        Command::Approval(on) => call.approval = Some(on),
                        Command::ShareScreen(target) => call.shares = target.is_some(),
                        _ => {}
                    }
                }
                updates(UiUpdate::Call(self.call.clone()));
                return Ok(());
            }
            Command::MuteCall(on) => {
                if let Some(call) = &mut self.call {
                    call.muted = on;
                }
                updates(UiUpdate::Call(self.call.clone()));
                return Ok(());
            }
            Command::Film(on) => {
                if let Some(call) = &mut self.call {
                    call.camera = on;
                    call.video |= on;
                }
                updates(UiUpdate::Call(self.call.clone()));
                return Ok(());
            }
            Command::HangUp => {
                (self.call, self.filmed) = (None, None);
                updates(UiUpdate::Call(None));
                return Ok(());
            }
            Command::StartMeta => {
                let id = "demo-meta".to_string();
                self.store.upsert_chat(&id, "Meta AI", false)?;
                updates(UiUpdate::Started(id.clone()));
                id
            }
            Command::PostStatus { text, paper } => {
                self.send(STATUS, text, None, false, None)?;
                let key = MessageKey {
                    chat: STATUS.into(),
                    sender: String::new(),
                    id: format!("sent-{}", self.clock),
                };
                self.store.set_paper(&key, paper)?;
                STATUS.into()
            }
            Command::SeeStatus { target } => {
                self.store.see_status(&target.id)?;
                target.chat
            }
            Command::SaveName(name) => {
                let id = "demo-me".into();
                updates(UiUpdate::Me { id, name });
                return Ok(());
            }
            Command::SaveAbout(_) | Command::SavePhoto { .. } | Command::LoadChannels => {
                return Ok(());
            }
            Command::Wallpaper(file) => {
                let found = file.and_then(|f| crate::media::load(0, &f, 1600));
                if let Some(p) = found {
                    updates(UiUpdate::Wallpaper(p));
                }
                return Ok(());
            }
            // Asked once, when the window opens.
            Command::LoadAi => {
                updates(UiUpdate::Ai(true));
                for (i, _) in CHATS.iter().enumerate().filter(|(_, c)| c.1) {
                    let chat = format!("demo-{i}");
                    self.handle(Command::LoadMembers { chat }, updates)?;
                }
                return Ok(());
            }
            Command::SaveAiKey(key) => {
                updates(UiUpdate::Ai(!key.0.is_empty()));
                return Ok(());
            }
            // Made up here: the demo never uses the network.
            Command::Ask { row, wish } => {
                let text = match wish {
                    Wish::Translate => "Contoh terjemahan. Yang asli dibuat Gemini.",
                    Wish::Shorten => "Contoh rangkuman. Yang asli dibuat Gemini.",
                    Wish::Transcribe => {
                        "Contoh transkrip: aku sudah di depan, tolong bukakan pintunya ya."
                    }
                };
                let text = Some(text.into());
                updates(UiUpdate::Answer { row, text });
                return Ok(());
            }
            Command::Digest { chat, .. } => {
                let text = "• Kumpul Jumat jam 7 di balai warga.\n• Dina bawa kabel dan air minum.\n• Rani masih menunggu jawabanmu soal spidol.";
                let text = Some(text.into());
                updates(UiUpdate::Digest { chat, text });
                return Ok(());
            }
            Command::SendSticker { chat, row, quoted } => {
                let sticker = self.store.media(row)?.map(|m| (Kind::Sticker, m));
                self.send(&chat, String::new(), quoted.map(|q| q.id), false, sticker)?;
                self.show_stickers(updates)?;
                chat
            }
            Command::LoadStickers => return self.show_stickers(updates),
            Command::KeepSticker { row, on } => {
                if let Some(media) = self.store.media(row)? {
                    self.clock += 1;
                    match on {
                        true => {
                            self.store.save_sticker(media, self.clock)?;
                        }
                        false => {
                            self.store.forget_sticker(&media.sticker.hash)?;
                        }
                    }
                }
                return self.show_stickers(updates);
            }
            Command::TrySticker(recipe) => {
                let tried = crate::sticker::preview(&recipe, 240);
                updates(UiUpdate::StickerTried(tried.ok()));
                return Ok(());
            }
            Command::MakeSticker { .. } => {
                updates(UiUpdate::StickerMade(true));
                return Ok(());
            }
            // Nothing is asked for: the demo never uses the network.
            Command::LookForUpdate => {
                updates(UiUpdate::Update(Update::Found(Release {
                    version: "9.9.9".into(),
                    notes: "Contoh catatan rilis.\n- Stiker bergerak\n- Pilihan font".into(),
                    ..Release::default()
                })));
                return Ok(());
            }
            Command::InstallUpdate(_) => {
                updates(UiUpdate::Update(Update::Installed));
                return Ok(());
            }
            Command::FindPlace => {
                let place = Place {
                    north: -6_175_392,
                    east: 106_827_153,
                };
                updates(UiUpdate::Found(Some((place, 35))));
                return Ok(());
            }
            // Nothing is asked for on the internet here: a grey map with some streets.
            Command::LoadMap {
                middle,
                zoom,
                width,
                height,
            } => {
                updates(UiUpdate::Map(Some(streets(middle, zoom, width, height))));
                return Ok(());
            }
            Command::DrawPlace { row } => {
                if let Some(place) = self.store.place(row)? {
                    let map = streets(place, 16, 660, 340);
                    let jpeg = crate::media::map_photo(map.clone()).unwrap_or_default();
                    self.store.set_map(row, &jpeg)?;
                    updates(UiUpdate::Picture(Picture { row, ..map }));
                }
                return Ok(());
            }
            Command::SearchPlace(_) | Command::Nearby(_) => {
                let spot = |name: &str, address: &str, north| Spot {
                    place: Place {
                        north,
                        east: 106_827_153,
                    },
                    name: name.into(),
                    address: address.into(),
                };
                updates(UiUpdate::Spots(Some(vec![
                    spot("Monas", "Gambir, Jakarta Pusat", -6_175_392),
                    spot("Warung Sinar", "Jalan Merdeka 4", -6_176_100),
                    spot("Taman Kota", "", -6_174_200),
                ])));
                return Ok(());
            }
            Command::CreateEvent { chat, meeting } => {
                let words = format!("Acara: {}\n{}", meeting.name, meeting.place);
                self.send(&chat, words, None, false, None)?;
                chat
            }
            Command::SendPlace { chat, place, name } => {
                self.send(&chat, name, None, false, None)?;
                let id = format!("sent-{}", self.clock);
                self.store.make(&chat, &id, Kind::Place)?;
                let sender = String::new();
                let key = MessageKey {
                    chat: chat.clone(),
                    sender,
                    id,
                };
                self.store.set_place(&key, place)?;
                if let Some(row) = self.store.row_of(&key)? {
                    let map = crate::media::map_photo(streets(place, 16, 660, 340));
                    self.store.set_map(row, &map.unwrap_or_default())?;
                }
                chat
            }
            Command::LoadCommunity { id } => {
                let chats = self.store.chats()?.into_iter();
                let joined = chats.filter(|c| c.parent == id).map(|c| Branch {
                    id: c.id,
                    name: c.name,
                    members: 24,
                    joined: true,
                    news: c.community == Community::News,
                });
                let other = Branch {
                    id: "demo-other".into(),
                    name: "Ronda Malam".into(),
                    members: 11,
                    ..Branch::default()
                };
                let groups = joined.chain([other]).collect();
                updates(UiUpdate::Community {
                    name: self.store.chat_name(&id)?,
                    id,
                    about: "Semua kegiatan warga di satu tempat.".into(),
                    groups,
                });
                return Ok(());
            }
            Command::AddBranch {
                community, name, ..
            } => {
                let id = format!("demo-branch-{}", self.clock);
                self.store.upsert_chat(&id, &name, true)?;
                self.store.set_community(&id, &community, Community::None)?;
                id
            }
            Command::CreateCommunity { name, .. } => {
                let id = format!("demo-community-{}", self.clock);
                self.store.upsert_chat(&id, &name, true)?;
                self.store.set_community(&id, "", Community::Itself)?;
                id
            }
            Command::SendContacts { chat, people } => {
                for p in people {
                    let number = crate::view::number(&p.address);
                    let body = say!("Kontak: {name}\n{number}", name = p.name, number);
                    self.send(&chat, body, None, false, None)?;
                }
                chat
            }
            Command::StartChat { who } => {
                let id = if who.contains('@') || who.starts_with("demo-") {
                    who
                } else {
                    format!("{who}@s.whatsapp.net")
                };
                self.store.start_chat(&id)?;
                updates(UiUpdate::Started(id.clone()));
                id
            }
            // Something to read, the same in every document.
            Command::PlayFile { row }
                if self
                    .store
                    .message_at(row)?
                    .is_some_and(|m| m.kind == Kind::Document) =>
            {
                let path = std::env::temp_dir().join("walrust-demo.pdf");
                let _ = std::fs::write(&path, crate::pdf::sample(5));
                updates(UiUpdate::Play { row, path });
                return Ok(());
            }
            // A real video for the window test, where there is one.
            Command::PlayFile { row } if std::env::var_os(FILM).is_some() => {
                let path = std::env::var_os(FILM).unwrap_or_default().into();
                updates(UiUpdate::Play { row, path });
                return Ok(());
            }
            Command::PlayFile { .. }
            | Command::OpenFile { .. }
            | Command::CopyImage { .. }
            | Command::SaveFile { .. }
            | Command::KeepFile { .. } => {
                updates(UiUpdate::Error("File di mode demo cuma contoh.".into()));
                return Ok(());
            }
            Command::LoadPack { row } => {
                let mut stickers = self.store.saved_stickers()?;
                stickers.extend(self.store.used_stickers()?);
                let pack = Some(crate::model::Pack {
                    name: "Kucing Oranye".into(),
                    maker: "Rani Wijaya".into(),
                    stickers,
                });
                updates(UiUpdate::Pack { row, pack });
                return Ok(());
            }
            Command::PlaySticker { .. } | Command::EmojiFont(_) | Command::JoinBranch { .. } => {
                return Ok(());
            }
            Command::Focus(_) | Command::NewQr | Command::Retry { .. } => return Ok(()),
            Command::LinkNumber(_) => {
                updates(UiUpdate::LinkCode("DEMO1234".into()));
                return Ok(());
            }
            Command::MarkRead { chat } => {
                self.store.set_unread(&chat, 0)?;
                chat
            }
            Command::React { target, emoji } => {
                self.store.react(&target, "", &emoji)?;
                target.chat
            }
            Command::Edit { target, text, .. } if target.from_me() => {
                self.store.edit_message(&target, &text, &[])?;
                target.chat
            }
            Command::Revoke { target } if target.from_me() => {
                self.store.revoke_message(&target)?;
                target.chat
            }
            Command::LogOut => {
                self.store.wipe()?;
                updates(UiUpdate::Connection(Connection::LoggedOut));
                return Ok(());
            }
            Command::Edit { .. } | Command::Revoke { .. } => {
                updates(UiUpdate::Error(
                    "Hanya pesan sendiri yang bisa diubah.".into(),
                ));
                return Ok(());
            }
            // Of no use here.
            _ => return Ok(()),
        };
        updates(UiUpdate::ChatsChanged(vec![chat]));
        Ok(())
    }
}

impl Backend for DemoBackend {
    fn run(mut self: Box<Self>, mut commands: UnboundedReceiver<Command>, updates: Updates) {
        updates(UiUpdate::Connection(Connection::Online));
        updates(UiUpdate::Me {
            id: "demo-me".into(),
            name: "Akun contoh".into(),
        });
        while let Some(command) = commands.blocking_recv() {
            if let Err(e) = self.handle(command, &updates) {
                updates(UiUpdate::Error(format!("Database error: {e}")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// Sends commands through the real thread boundary and collects every update.
    fn drive(commands: Vec<Command>) -> Vec<UiUpdate> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (out, updates) = mpsc::channel();
        let backend = Box::new(DemoBackend::new(250).unwrap());
        let thread = std::thread::spawn(move || {
            backend.run(rx, std::sync::Arc::new(move |u| out.send(u).unwrap()));
        });
        for c in commands {
            tx.send(c).unwrap();
        }
        drop(tx);
        thread.join().unwrap();
        // Always the same: connected, and whose account it is.
        updates.into_iter().skip(2).collect()
    }

    #[test]
    fn sent_text_is_echoed_and_leads_the_chat_list() {
        let updates = drive(vec![
            Command::SendText {
                chat: "demo-5".into(),
                text: "tes".into(),
                quoted: None,
                mentions: vec![],
            },
            Command::LoadChats,
            Command::LoadMessages {
                chat: "demo-5".into(),
                before: None,
            },
        ]);
        assert_eq!(updates[1], UiUpdate::ChatsChanged(vec!["demo-5".into()]));
        let UiUpdate::Chats(chats) = &updates[2] else {
            panic!("{:?}", updates[2])
        };
        // Below the one that is pinned.
        assert_eq!((chats.len(), chats[1].last_body.as_str()), (11, "tes"));
        let UiUpdate::Messages { messages, .. } = &updates[3] else {
            panic!("{:?}", updates[3])
        };
        assert_eq!((messages.len(), messages[99].body.as_str()), (100, "tes"));
    }

    #[test]
    fn cannot_edit_someone_elses_message() {
        let target = MessageKey {
            chat: "demo-0".into(),
            sender: "demo-person-1".into(),
            id: "1".into(),
        };
        let updates = drive(vec![Command::Edit {
            target,
            text: "x".into(),
            mentions: vec![],
        }]);
        assert!(matches!(updates[0], UiUpdate::Error(_)));
    }

    #[test]
    fn logout_wipes_everything() {
        let updates = drive(vec![Command::LogOut, Command::LoadChats]);
        assert_eq!(updates[0], UiUpdate::Connection(Connection::LoggedOut));
        assert_eq!(updates[1], UiUpdate::Chats(vec![]));
    }
}
