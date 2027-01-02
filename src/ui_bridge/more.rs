//! What needs a permission, calls that are over, the map, files before they are sent, and
//! what can be done with a photo in the viewer.
use super::connect::person_row;
use super::updates::replace;
use super::*;
use crate::lang::t;
use crate::model::{Kind, Meeting, Outcome, PastCall, Place, Spot};
use crate::say;
use chrono::{Local, NaiveDate, NaiveTime, TimeZone};

/// What the user wanted to do when asked for a permission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Ask {
    Camera,
    Place,
    Record,
    /// Whom, and whether with video.
    Call(String, bool),
    /// Which call, and whether with our camera.
    Answer(String, bool),
    /// Our camera in the call that goes on; `true` if they asked for video.
    Film(bool),
    /// The group, if there is one, whom of it, and whether with video.
    CallGroup(Option<String>, Vec<String>, bool),
    /// The link of a call, and whether with our camera.
    Join(String, bool),
}

/// The map on the page for places. What lies in its middle is sent.
#[derive(Default)]
pub(super) struct Map {
    middle: Option<Place>,
    zoom: u8,
    spots: Vec<Spot>,
    /// Maps that are not there yet: only the last one is shown.
    waiting: u32,
}

/// Size of the map on the page, in logical pixels.
const MAP: (f32, f32) = (412., 250.);

impl State {
    /// What still has to be allowed for this, as the number of its question; 0 for nothing.
    fn missing(&self, what: &Ask) -> i32 {
        let hears = !matches!(what, Ask::Camera | Ask::Place | Ask::Film(_));
        match what {
            Ask::Camera if !self.settings.camera => 1,
            Ask::Place if !self.settings.location => 2,
            _ if hears && !self.settings.microphone => 3,
            Ask::Call(_, true)
            | Ask::Answer(_, true)
            | Ask::Film(_)
            | Ask::CallGroup(.., true)
            | Ask::Join(_, true)
                if !self.settings.camera =>
            {
                4
            }
            _ => 0,
        }
    }

    /// Does it, after asking the first time.
    pub(super) fn with_permission(&mut self, what: Ask) {
        let kind = self.missing(&what);
        if kind == 0 {
            return self.permitted(what);
        }
        self.asked = Some(what);
        self.bridge(|b| {
            b.set_emoji_open(false);
            b.set_asking(kind);
        });
    }

    pub(super) fn answered(&mut self, yes: bool) {
        self.bridge(|b| b.set_asking(0));
        let Some(what) = self.asked.take() else {
            return;
        };
        if !yes {
            // A place can still be searched for by name.
            match what {
                Ask::Place => self.open_place(false),
                _ => self.focus_back(),
            }
            return;
        }
        let mut new = self.settings;
        match self.missing(&what) {
            1 | 4 => new.camera = true,
            2 => new.location = true,
            _ => new.microphone = true,
        }
        self.use_settings(new);
        // A video call needs two things, and each is asked for on its own.
        self.with_permission(what);
    }

    fn permitted(&mut self, what: Ask) {
        match what {
            Ask::Camera => self.open_camera(),
            Ask::Place => self.open_place(true),
            Ask::Record => self.start_recording(),
            Ask::Call(chat, video) => self.send(Command::StartCall { chat, video }),
            Ask::Answer(call, camera) => self.send(Command::AnswerCall { call, camera }),
            Ask::CallGroup(chat, people, video) => self.send(Command::StartGroupCall {
                chat,
                people,
                video,
            }),
            Ask::Join(url, camera) => self.send(Command::JoinCallLink { url, camera }),
            Ask::Film(true) => self.send(Command::AnswerVideo(Some(true))),
            Ask::Film(false) => self.send(Command::Film(true)),
        }
    }

    fn start_recording(&mut self) {
        // The microphone must not hear what is being played.
        self.player = None;
        self.recorder = Recorder::start(self.settings.mic);
        if self.recorder.is_none() {
            self.error(&crate::say!(
                "Mikrofon tidak bisa dipakai. Cek pengaturan mikrofon {platform}.",
                platform = crate::lang::platform()
            ));
        }
        self.show_playing();
    }

    /// Favourites first, then the calls; several of the same kind in a row are one line.
    pub(super) fn show_calls(&self) {
        let now = Local::now();
        let query = self.call_query.as_str();
        let fits = |id: &str, name: &str| {
            let digits: String = query.chars().filter(char::is_ascii_digit).collect();
            name.to_lowercase().contains(query) || !digits.is_empty() && id.contains(&digits)
        };
        let line = |kind: i32, name: &str| ui::CallRow {
            kind,
            name: name.into(),
            ..Default::default()
        };
        let mut rows = vec![];
        let favorites = self.favorites.iter().filter(|(id, name)| fits(id, name));
        let favorites = favorites.map(|(id, name)| ui::CallRow {
            chat: id.as_str().into(),
            initials: view::face(name).into(),
            tint: view::tint(id),
            ..line(3, name)
        });
        rows.extend(favorites);
        if query.is_empty() {
            rows.insert(0, line(1, t("Favorit")));
            rows.push(line(2, t("Tambah favorit")));
        }
        let calls: Vec<_> = self
            .calls
            .iter()
            .filter(|c| fits(&c.chat, &c.name))
            .collect();
        if query.is_empty() {
            let heading = match calls.is_empty() {
                true => t("Belum ada panggilan. Riwayat dari HP muncul di sini."),
                false => t("Terbaru"),
            };
            rows.push(line(1, heading));
        }
        let day = |c: &PastCall| view::day_of(c.started);
        let same = |a: &&PastCall, b: &&PastCall| {
            let kind = |c: &PastCall| (c.mine, c.video, c.outcome == Outcome::Missed);
            a.chat == b.chat && kind(a) == kind(b) && day(a) == day(b)
        };
        for alike in calls.chunk_by(same) {
            let c = alike[0];
            let missed = c.outcome == Outcome::Missed && !c.mine;
            let mut what = String::from(match (c.outcome, c.mine) {
                (Outcome::Missed, false) => t("Tak terjawab"),
                (Outcome::Declined, false) => t("Ditolak"),
                (_, true) => t("Panggilan keluar"),
                (_, false) => t("Panggilan masuk"),
            });
            if alike.len() > 1 {
                what += &format!(" ({})", alike.len());
            }
            let group = c.chat.ends_with("@g.us");
            rows.push(ui::CallRow {
                initials: match group {
                    true => view::GROUP.into(),
                    false => view::face(&c.name).into(),
                },
                tint: view::tint(&c.chat),
                chat: c.chat.as_str().into(),
                time: view::short_time(c.started, &now).into(),
                what: what.into(),
                mine: c.mine,
                video: c.video,
                missed,
                group,
                ..line(0, &c.name)
            });
        }
        self.bridge(|b| replace(b.get_calls(), rows, |m| b.set_calls(m)));
    }

    /// Lists everyone who can be written to; what the chosen one is for as `Bridge.start-for`.
    pub(super) fn open_start(&mut self, what: i32) {
        self.start_for = what;
        self.bridge(|b| {
            b.set_start_for(what);
            b.set_start_text("".into());
            b.set_start_open(true);
        });
        self.find_people("");
    }

    pub(super) fn use_speed(&mut self, speed: f64) {
        self.speed = speed;
        if let Some((_, player)) = &self.player {
            let _ = player.set_speed(speed);
        }
        self.show_playing();
    }

    /// Makes everything a step larger or smaller, or as usual with 0.
    pub(super) fn step_zoom(&mut self, by: i32) {
        let zoom = match by {
            0 => 100,
            // The sizes to choose from in the settings.
            _ => {
                let (now, sizes) = (self.settings.zoom, [80, 90, 100, 110, 125, 135, 150]);
                let next = match by > 0 {
                    true => sizes.iter().find(|s| **s > now),
                    false => sizes.iter().rev().find(|s| **s < now),
                };
                next.copied().unwrap_or(now)
            }
        };
        self.use_settings(crate::model::Settings {
            zoom,
            ..self.settings
        });
    }

    /// What a shortcut does with the open chat, or takes back.
    pub(super) fn quick(&mut self, name: &str) {
        let Some(c) = self.chat() else { return };
        let name = match name {
            "pin" if c.pinned => "unpin",
            "archive" if c.archived => "unarchive",
            "mute" if c.muted_until > chrono::Utc::now().timestamp() => "unmute",
            "mute" => "mute-always",
            name => name,
        };
        let unread = name == "unread";
        if let Some(action) = super::connect::chat_action(name) {
            self.send(Command::Chat {
                chat: self.current.clone(),
                action,
            });
        }
        // An open chat counts as read.
        if unread {
            self.close_chat();
        }
    }

    /// `locate` also asks Windows where this PC is.
    pub(super) fn open_place(&mut self, locate: bool) {
        self.map = Map::default();
        self.bridge(|b| {
            b.set_emoji_open(false);
            b.set_place_state(0);
            b.set_place_name("".into());
            b.set_place_words("".into());
            b.set_map_image(Image::default());
            b.set_map_loading(false);
            b.set_spots(Default::default());
            b.set_spot_state(0);
            b.set_placing(true);
        });
        if locate {
            self.find_place();
        }
    }

    pub(super) fn find_place(&self) {
        if self.settings.location {
            self.bridge(|b| b.set_place_state(1));
            self.send(Command::FindPlace);
        }
    }

    pub(super) fn close_place(&mut self) {
        self.map = Map::default();
        self.bridge(|b| {
            b.set_placing(false);
            b.set_map_image(Image::default());
        });
        self.focus_back();
    }

    /// Goes there on the map. `within` so many metres, if Windows found it.
    pub(super) fn go_to(&mut self, place: Place, name: &str, within: Option<u32>) {
        let open = |w: AppWindow| w.global::<Bridge>().get_placing();
        if !self.window.upgrade().is_some_and(open) {
            return;
        }
        self.map.middle = Some(place);
        self.map.zoom = self.map.zoom.max(16);
        self.bridge(|b| {
            b.set_place_name(name.into());
            b.set_place_state(2);
        });
        self.show_middle(within);
        self.load_map();
        if within.is_some() {
            self.near_place();
        }
    }

    fn show_middle(&self, within: Option<u32>) {
        let Some(place) = self.map.middle else { return };
        let (north, east) = crate::place::north_east(place);
        let at = format!("{north:.5}, {east:.5}");
        let words = match within {
            Some(metres) => say!("{at} (ketelitian {metres} m)", at, metres),
            None => at,
        };
        self.bridge(|b| b.set_place_words(words.into()));
    }

    fn load_map(&mut self) {
        let (Some(middle), Some(w)) = (self.map.middle, self.window.upgrade()) else {
            return;
        };
        // OpenStreetMap has no sharper pictures, so they are drawn in the size they come in.
        let scale = w.window().scale_factor().clamp(1., 2.);
        self.map.waiting += 1;
        self.bridge(|b| b.set_map_loading(true));
        self.send(Command::LoadMap {
            middle,
            zoom: self.map.zoom,
            width: (MAP.0 * scale) as u32,
            height: (MAP.1 * scale) as u32,
        });
    }

    pub(super) fn map_loaded(&mut self, map: Option<&model::Picture>) {
        self.map.waiting = self.map.waiting.saturating_sub(1);
        if self.map.waiting > 0 || self.map.middle.is_none() {
            return;
        }
        self.bridge(|b| {
            b.set_map_loading(false);
            // Dragged so far while it was loaded.
            b.set_map_moved(b.get_map_moved().wrapping_add(1));
            b.set_map_image(map.map(to_image).unwrap_or_default());
        });
        if map.is_none() {
            self.error("Peta tidak bisa dimuat. Cek internetnya.");
        }
    }

    /// Dragged by so many logical pixels.
    pub(super) fn drag_map(&mut self, right: f32, down: f32) {
        let Some(middle) = self.map.middle else {
            return;
        };
        let scale = self
            .window
            .upgrade()
            .map_or(1., |w| f64::from(w.window().scale_factor().clamp(1., 2.)));
        let (right, down) = (f64::from(right) * scale, f64::from(down) * scale);
        let moved = crate::map::moved(middle, self.map.zoom, -right, -down);
        self.map.middle = Some(moved);
        self.bridge(|b| b.set_place_name("".into()));
        self.show_middle(None);
        self.load_map();
    }

    pub(super) fn zoom_map(&mut self, delta: i32) {
        let zoom = i32::from(self.map.zoom) + delta;
        let zoom = zoom.clamp(crate::map::FARTHEST.into(), crate::map::CLOSEST.into()) as u8;
        if self.map.middle.is_some() && zoom != self.map.zoom {
            self.map.zoom = zoom;
            self.load_map();
        }
    }

    /// Numbers or a link lead there at once, words are looked up.
    pub(super) fn search_place(&mut self, text: &str) {
        let text = text.trim();
        if let Some(place) = crate::place::read(text) {
            self.go_to(place, "", None);
        } else if text.contains("://") {
            self.error("Link ini tidak berisi koordinat. Tulis nama tempatnya saja.");
        } else if !text.is_empty() {
            self.bridge(|b| b.set_spot_state(1));
            self.send(Command::SearchPlace(text.into()));
        }
    }

    pub(super) fn near_place(&self) {
        if let Some(middle) = self.map.middle {
            self.bridge(|b| b.set_spot_state(1));
            self.send(Command::Nearby(middle));
        }
    }

    pub(super) fn spots_found(&mut self, spots: Option<Vec<Spot>>) {
        let state = match &spots {
            None => 4,
            Some(s) if s.is_empty() => 3,
            Some(_) => 2,
        };
        self.map.spots = spots.unwrap_or_default();
        let rows = self.map.spots.iter().map(|s| ui::SpotRow {
            name: s.name.as_str().into(),
            address: s.address.as_str().into(),
        });
        let rows: Vec<_> = rows.collect();
        self.bridge(|b| {
            b.set_spot_state(state);
            b.set_spots(ModelRc::new(VecModel::from(rows)));
        });
    }

    pub(super) fn pick_spot(&mut self, index: usize) {
        if let Some(spot) = self.map.spots.get(index).cloned() {
            self.go_to(spot.place, &spot.name, None);
        }
    }

    pub(super) fn send_place(&mut self, name: &str) {
        if let Some(place) = self.map.middle {
            self.send(Command::SendPlace {
                chat: self.current.clone(),
                place,
                name: name.trim().into(),
            });
            self.scroll_to_end = true;
        }
        self.close_place();
    }

    pub(super) fn open_event(&self) {
        let soon = Local::now() + chrono::Duration::hours(1);
        self.bridge(|b| {
            b.set_event_date(soon.format("%d/%m/%Y").to_string().into());
            b.set_event_time(soon.format("%H.00").to_string().into());
            b.set_making_event(true);
        });
    }

    pub(super) fn make_event(&mut self, meeting: Meeting, date: &str, time: &str) {
        let Some(starts) = read_time(date, time) else {
            return self.error("Tanggal ditulis seperti 31/12/2026, jam seperti 19.30.");
        };
        if meeting.name.is_empty() {
            return self.error("Tulis dulu nama acaranya.");
        }
        self.send(Command::CreateEvent {
            chat: self.current.clone(),
            meeting: Meeting { starts, ..meeting },
        });
        self.bridge(|b| b.set_making_event(false));
        self.scroll_to_end = true;
        self.focus_back();
    }

    /// Loads small and large pictures of what is about to be sent.
    pub(super) fn load_previews(&self) {
        let shown = |f: &&(PathBuf, Kind)| matches!(f.1, Kind::Image | Kind::Video);
        let new = |f: &&(PathBuf, Kind)| !self.previews.contains_key(&f.0);
        let files: Vec<_> = self.attachments.iter().filter(shown).filter(new).collect();
        let files: Vec<_> = files.into_iter().cloned().collect();
        if files.is_empty() {
            return;
        }
        let (queue, side) = (self.queue.clone(), self.longest_side().min(1000));
        let loading = std::thread::Builder::new().name("preview".into());
        // Without a preview the name is shown.
        let _ = loading.spawn(move || {
            for (file, kind) in files {
                if let Some(picture) = media::preview(&file, kind, side) {
                    queue.send(UiUpdate::Preview(file, picture));
                }
            }
        });
    }

    pub(super) fn preview_loaded(&mut self, file: PathBuf, picture: &model::Picture) {
        // Not for one that was taken out or sent since.
        if self.attachments.iter().any(|f| f.0 == file) {
            self.previews.insert(file, to_image(picture));
            self.show_attachments();
        }
    }

    /// The message whose photo is in the viewer.
    pub(super) fn viewed(&self) -> Option<&Message> {
        let row = self.viewing?;
        let all = self
            .messages
            .iter()
            .chain(&self.shared)
            .chain(&self.results)
            .chain(&self.gallery);
        all.into_iter().find(|m| m.cursor.row == row)
    }

    pub(super) fn viewer_marks(&self) {
        let Some(m) = self.viewed() else { return };
        let pinned = self.pinned_in(&m.key.chat) == Some(&m.key);
        self.bridge(|b| {
            b.set_viewer_starred(m.starred);
            b.set_viewer_pinned(pinned);
            b.set_viewer_mine(m.key.from_me());
            let sent = m.status >= crate::model::Status::Sent;
            b.set_viewer_editable(m.key.from_me() && sent && !m.revoked);
            b.set_viewer_from(match m.key.from_me() {
                true => t("Kamu").into(),
                false => m.sender_name.as_str().into(),
            });
            let now = Local::now();
            b.set_viewer_time(view::day_and_time(m.cursor.timestamp, &now).into());
            b.set_viewer_usable(!view::is_channel(&m.key.chat));
        });
    }

    fn pinned_in(&self, chat: &str) -> Option<&MessageKey> {
        let chat = self.chats.iter().find(|c| c.id == chat)?;
        Some(&chat.pinned_message.as_ref()?.key)
    }

    pub(super) fn viewer_do(&mut self, action: &str) {
        let Some(m) = self.viewed().cloned() else {
            return;
        };
        let target = m.key.clone();
        if let Some(emoji) = action.strip_prefix("react:") {
            return self.send(Command::React {
                target,
                emoji: emoji.into(),
            });
        }
        match action {
            "copy" => self.send(Command::CopyImage { row: m.cursor.row }),
            "keep-file" => self.keep_files(std::slice::from_ref(&m)),
            "save-as" => self.save_as(&m),
            "star" => {
                self.send(Command::Star {
                    target,
                    on: !m.starred,
                });
                self.bridge(|b| b.set_viewer_starred(!m.starred));
            }
            "pin" => {
                let on = self.pinned_in(&target.chat) != Some(&target);
                self.send(Command::Pin { target, on });
                self.bridge(|b| b.set_viewer_pinned(on));
            }
            "older" | "newer" => {
                if let Some(next) = self.photo_beside(&m, action == "newer").cloned() {
                    self.view_photo(&next);
                }
            }
            "ask-delete" => {
                self.to_revoke = Some(target);
                self.close_viewer();
            }
            "forward" => {
                self.close_viewer();
                self.start_forward(vec![target]);
            }
            // The rest lead into the chat.
            _ => {
                self.close_viewer();
                self.bridge(|b| {
                    b.set_shared_open(false);
                    b.set_info_open(false);
                });
                if action == "show" || self.current != target.chat {
                    self.open(&target.chat, Some(m.cursor));
                }
                if self.current != target.chat {
                    // It asks something first. An answer must not end up in this chat.
                    return;
                }
                if action == "reply" {
                    self.reply_to(&m);
                } else if action == "edit" {
                    self.edit(&m);
                }
            }
        }
    }

    /// The photo before or after this one in its chat, as far as that is known here.
    pub(super) fn photo_beside(&self, now: &Message, newer: bool) -> Option<&Message> {
        // What the backend told comes first: the other lists end somewhere.
        let lists = [&self.gallery, &self.messages, &self.shared];
        lists.into_iter().find_map(|list| {
            list.iter().find(|m| m.cursor == now.cursor)?;
            let photos = list
                .iter()
                .filter(|m| m.kind == Kind::Image && !m.revoked && m.key.chat == now.key.chat);
            // Some lists have the newest first.
            match newer {
                true => photos
                    .filter(|m| m.cursor > now.cursor)
                    .min_by_key(|m| m.cursor),
                false => photos
                    .filter(|m| m.cursor < now.cursor)
                    .max_by_key(|m| m.cursor),
            }
        })
    }

    /// Whether there is anything to go to from the photo in the viewer.
    fn viewer_ends(&self) {
        let Some(m) = self.viewed() else { return };
        let (older, newer) = (self.photo_beside(m, false), self.photo_beside(m, true));
        self.bridge(|b| {
            b.set_viewer_older(older.is_some());
            b.set_viewer_newer(newer.is_some());
        });
    }

    /// Photos next to the one that was asked about.
    pub(super) fn beside_loaded(&mut self, at: Cursor, photos: Vec<Message>) {
        if self.viewing != Some(at.row) {
            return;
        }
        for photo in photos {
            // Their small pictures are there before anybody goes to them.
            self.pictures.borrow_mut().get(photo.cursor.row as i32);
            self.gallery.retain(|m| m.cursor != photo.cursor);
            self.gallery.push(photo);
        }
        self.viewer_ends();
    }

    pub(super) fn reply_to(&mut self, m: &Message) {
        let author = if m.key.from_me() {
            t("Kamu")
        } else {
            &m.sender_name
        };
        self.set_mode(
            Compose::Reply(m.key.clone()),
            &say!("Balas {author}", author),
            &view::one_line(m.kind, &m.body),
        );
    }

    /// The starred messages of one chat, or of all.
    pub(super) fn open_stars(&mut self, chat: &str) {
        // Also reachable from the page of a person in a group.
        if self.is_hidden(chat) {
            return self.open_folder(Some((chat.into(), None)));
        }
        self.starred_in = Some(chat.to_string()).filter(|c| !c.is_empty());
        self.close_info();
        self.choose_filter(4);
    }

    pub(super) fn show_star_place(&self) {
        let chat = self.starred_in.as_ref();
        let chat = chat.and_then(|id| self.chats.iter().find(|c| c.id == *id));
        let name = chat.map_or("", |c| &c.name);
        self.bridge(|b| b.set_stars_in(name.into()));
    }

    /// Everyone in the group, by name.
    pub(super) fn show_members(&self, query: &str) {
        let query = query.trim().to_lowercase();
        let digits = view::digits_in(&query);
        let fits = |m: &&model::Member| {
            let number = view::digits(&m.id).unwrap_or_default();
            m.name.to_lowercase().contains(&query)
                || digits.as_ref().is_some_and(|d| number.contains(d.as_str()))
        };
        let mut found: Vec<_> = self.info_members.iter().filter(fits).collect();
        // Those in the address book first; numbers and names people gave themselves last.
        found.sort_by_cached_key(|m| {
            let given = m.name.starts_with(['~', '+']);
            (!m.me, given, m.name.trim_start_matches('~').to_lowercase())
        });
        let mut last = String::new();
        let rows = found.into_iter().map(|m| {
            let letter = match m.name.chars().next() {
                _ if m.me => String::new(),
                Some(c) if c.is_alphabetic() => c.to_uppercase().collect(),
                Some('~' | '+') => "~".into(),
                _ => "#".into(),
            };
            let mut row = member_row(m);
            if letter != last {
                row.letter = letter.as_str().into();
                last = letter;
            }
            row
        });
        let rows: Vec<_> = rows.collect();
        self.bridge(|b| replace(b.get_member_list(), rows, |m| b.set_member_list(m)));
    }

    pub(super) fn open_branch(&mut self) {
        let id = self.window.upgrade();
        let id = id.map(|w| w.global::<Bridge>().get_community_id());
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            self.bridge(|b| b.set_community_sheet(false));
            self.start_picking(Purpose::Branch(id.into()));
        }
    }
}

pub(super) fn member_row(m: &model::Member) -> ui::MemberRow {
    let person = person_row(Mention {
        name: m.name.clone(),
        address: m.id.clone(),
    });
    ui::MemberRow {
        letter: "".into(),
        // Not twice, when the number stands in for the name.
        number: match m.me || m.number == m.name {
            true => "".into(),
            false => m.number.as_str().into(),
        },
        initials: person.initials,
        tint: person.tint,
        name: person.name,
        id: person.id,
        admin: m.admin,
        me: m.me,
    }
}

/// "31/12/2026" and "19.30", in the time of this PC.
pub(super) fn read_time(date: &str, time: &str) -> Option<i64> {
    let date = date.trim().replace(['-', '.'], "/");
    let date = NaiveDate::parse_from_str(&date, "%d/%m/%Y").ok()?;
    let time = time.trim().replace('.', ":");
    let time = NaiveTime::parse_from_str(&time, "%H:%M").ok()?;
    let at = Local.from_local_datetime(&date.and_time(time)).earliest()?;
    Some(at.timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_as_people_write_them() {
        let at = read_time("31/12/2026", "19.30").unwrap();
        let back = Local.timestamp_opt(at, 0).unwrap();
        assert_eq!(
            back.format("%Y-%m-%d %H:%M").to_string(),
            "2026-12-31 19:30"
        );
        assert_eq!(read_time(" 31-12-2026", "19:30 "), Some(at));
        for (date, time) in [
            ("31/02/2026", "10.00"),
            ("besok", "10.00"),
            ("1/1/2027", "25.00"),
        ] {
            assert_eq!(read_time(date, time), None, "{date} {time}");
        }
    }
}
