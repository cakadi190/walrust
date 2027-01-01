//! What the user does in the window.
use super::more::Ask;
use super::updates::replace;
use super::*;
use crate::lang::t;
use crate::say;
use image::{RgbaImage, imageops};

/// So long after the window was left.
const ALONE: std::time::Duration = std::time::Duration::from_secs(60);
/// Tenths of a second that are drawn while something is recorded.
const BARS: usize = 60;

/// Where the user wants to go from a chat with something in it that is not sent yet.
pub(super) enum Away {
    Chat(String, Option<Cursor>),
    Nowhere,
    Filter(i32),
    /// `None` for a new one.
    Account(Option<u32>),
}

/// Large profile photos: as WhatsApp keeps them.
pub(super) const FACE_SIDE: u32 = 640;

/// What a notification may say while the app is locked, or only the chat it is about.
pub(super) fn may_tell<'a>(
    (app, chat): (bool, bool),
    title: &'a str,
    body: &'a str,
) -> (&'a str, &'a str) {
    // Behind a password nothing is told but that there is something.
    match (app, chat) {
        (true, _) => ("Walrust", t("Pesan baru")),
        (_, true) => ("Walrust", t("Pesan baru di chat terkunci")),
        _ => (title, body),
    }
}

/// The lines of a change log or of release notes, for the window.
pub(super) fn drawn(blocks: Vec<(crate::changelog::Kind, String)>) -> ModelRc<ui::ChangeBlock> {
    let blocks = blocks.into_iter().map(|(kind, line)| ui::ChangeBlock {
        kind: kind as i32,
        text: slint::StyledText::from_markdown(&line)
            .unwrap_or_else(|_| slint::StyledText::from_plain_text(&line)),
    });
    ModelRc::new(VecModel::from_iter(blocks))
}

impl State {
    /// Changes something about the open chat.
    pub(super) fn act(&self, action: model::ChatAction) {
        self.send(Command::Chat {
            chat: self.current.clone(),
            action,
        });
    }

    pub(super) fn find_people(&mut self, query: &str) {
        self.finding += 1;
        self.send(Command::FindPeople {
            query: query.trim().into(),
        });
    }

    /// Waits for the last search: an older list could start a chat with the wrong person.
    pub(super) fn start_if_found(&mut self) {
        if self.finding > 0 {
            return;
        }
        let Some(text) = self.start_first.take() else {
            return;
        };
        let who = self.people.first().map(|p| p.address.clone());
        if !text.is_empty() || who.is_some() {
            self.send(Command::StartChat {
                who: who.unwrap_or(text),
            });
        }
    }

    pub(super) fn show_picking(&self) {
        self.bridge(|b| {
            let Some(p) = &self.picking else {
                b.set_pick_people(ModelRc::default());
                return b.set_pick_open(false);
            };
            let group = p.purpose.group().is_some();
            b.set_pick_waits(group && p.members.is_none());
            // More than fit into a call are chosen one by one.
            let all = |m: &Vec<Mention>| (1..=self.most_to_pick()).contains(&m.len());
            b.set_pick_all(match &p.members {
                Some(m) if all(m) => 1 + i32::from(p.picked.len() == m.len()),
                _ => 0,
            });
            let rows = p.found.iter().map(|m| ui::ForwardRow {
                id: m.address.as_str().into(),
                number: Some(view::number(&m.address))
                    .filter(|n| *n != m.name)
                    .unwrap_or_default()
                    .into(),
                name: m.name.as_str().into(),
                initials: view::face(&m.name).into(),
                tint: view::tint(&m.address),
                picked: p.picked.iter().any(|c| c.address == m.address),
            });
            replace(b.get_pick_people(), rows.collect(), |m| {
                b.set_pick_people(m)
            });
            let (title, action) = match p.purpose {
                Purpose::NewGroup => (t("Grup baru"), t("Buat grup")),
                Purpose::Branch(_) => (t("Grup baru di komunitas"), t("Buat grup")),
                Purpose::AddTo(_) => (t("Tambah anggota"), t("Tambah")),
                Purpose::Contacts(_) => (t("Kirim kontak"), t("Kirim")),
                Purpose::CallGroup(_, true) | Purpose::CallMany(true) => {
                    (t("Panggilan video ke siapa?"), t("Telepon"))
                }
                Purpose::CallGroup(..) | Purpose::CallMany(_) => {
                    (t("Telepon siapa?"), t("Telepon"))
                }
                Purpose::CallMore(_) => (t("Tambah ke panggilan"), t("Telepon")),
            };
            b.set_pick_title(title.into());
            b.set_pick_action(action.into());
            let naming = matches!(p.purpose, Purpose::NewGroup | Purpose::Branch(_));
            b.set_pick_naming(naming);
            b.set_pick_count(p.picked.len() as i32);
            b.set_pick_open(true);
        });
    }

    pub(super) fn show_emoji(&self, query: &str, tab: usize) {
        let rows = crate::emoji::rows(query, tab, &self.used_emoji);
        let rows = rows.into_iter().map(|row| ui::EmojiRow {
            items: ModelRc::new(VecModel::from_iter(row.into_iter().map(Into::into))),
        });
        let rows = ModelRc::new(VecModel::from_iter(rows));
        self.bridge(|b| b.set_emoji(rows));
    }

    pub(super) fn use_emoji(&mut self, emoji: &str) {
        self.used_emoji.retain(|e| e != emoji);
        self.used_emoji.insert(0, emoji.into());
        self.used_emoji.truncate(crate::emoji::ACROSS * 4);
        self.send(Command::UseEmoji(emoji.into()));
    }

    /// Everything about one chat that lies over the window.
    pub(super) fn close_pages(&mut self) {
        self.away = None;
        self.picking = None;
        (self.votes_of, self.reactions_of) = (None, None);
        self.camera = None;
        self.show_picking();
        self.show_votes();
        if self.maker.is_some() {
            self.close_maker();
        }
        self.stop_select();
        self.close_find();
        self.bridge(|b| {
            b.set_doubt(ui::Doubt::None);
            b.set_digest_open(false);
            b.set_emoji_open(false);
            b.set_info_open(false);
            b.set_shared_open(false);
            b.set_making_poll(false);
            b.set_placing(false);
            b.set_camera_open(false);
            b.set_making_community(false);
            b.set_community_sheet(false);
            b.set_making_event(false);
            b.set_members_open(false);
            b.set_asking(0);
        });
        self.asked = None;
    }

    pub(super) fn pick_image(&self, then: impl FnOnce(PathBuf) -> Command + 'static) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(&w.window().window_handle())
            .add_filter(t("Foto"), &["jpg", "jpeg", "png", "webp"]);
        let commands = self.commands.clone();
        let picking = slint::spawn_local(async move {
            if let Some(file) = dialog.pick_file().await {
                let _ = commands.send(then(file.path().to_owned()));
            }
        });
        if picking.is_err() {
            self.error("Pilihan file tidak bisa dibuka.");
        }
    }

    pub(super) fn start_picking(&mut self, purpose: Purpose) {
        let group = purpose.group().map(String::from);
        self.picking = Some(Picking {
            purpose,
            members: None,
            query: String::new(),
            found: vec![],
            picked: vec![],
        });
        self.bridge(|b| b.set_info_open(false));
        self.show_picking();
        match group {
            Some(chat) => self.send(Command::LoadMembers { chat }),
            None => self.find_people(""),
        }
    }

    /// How many can be chosen; `usize::MAX` if nothing limits that.
    pub(super) fn most_to_pick(&self) -> usize {
        match self.picking.as_ref().map(|p| &p.purpose) {
            Some(Purpose::CallGroup(..) | Purpose::CallMany(_)) => super::crowd::MOST,
            Some(Purpose::CallMore(_)) => self.room_in_call(),
            _ => usize::MAX,
        }
    }

    /// Those of a group who can be called, as far as they fit what was typed.
    pub(super) fn offer_members(&mut self, chat: &str, members: &[Mention]) {
        let about = |p: &Picking| p.purpose.group() == Some(chat);
        if !self.picking.as_ref().is_some_and(about) {
            return;
        }
        let can = |m: &&Mention| m.address != model::EVERYONE && !self.is_in_call(&m.address);
        let members: Vec<_> = members.iter().filter(can).cloned().collect();
        if let Some(p) = &mut self.picking {
            p.members = Some(members);
        }
        self.find_member(None);
    }

    pub(super) fn find_member(&mut self, query: Option<&str>) {
        if let Some(p) = &mut self.picking {
            if let Some(query) = query {
                p.query = query.trim().to_lowercase();
            }
            let digits = view::digits_in(&p.query);
            let fits = |m: &&Mention| {
                let by_number = |d: &String| m.address.contains(d.as_str());
                m.name.to_lowercase().contains(&p.query) || digits.as_ref().is_some_and(by_number)
            };
            let members = p.members.iter().flatten();
            p.found = members.filter(fits).cloned().collect();
        }
        self.show_picking();
    }

    /// Chooses all members of the group, or none of them.
    pub(super) fn pick_everybody(&mut self) {
        if let Some(p) = &mut self.picking {
            let all = p.members.clone().unwrap_or_default();
            p.picked = if p.picked.len() == all.len() {
                vec![]
            } else {
                all
            };
        }
        self.show_picking();
    }

    pub(super) fn pick_toggle(&mut self, id: &str) {
        let most = self.most_to_pick();
        let mut full = false;
        if let Some(p) = &mut self.picking {
            match p.picked.iter().position(|c| c.address == id) {
                Some(i) => drop(p.picked.remove(i)),
                None if p.picked.len() >= most => full = true,
                None => {
                    let person = p.found.iter().find(|m| m.address == id);
                    p.picked.extend(person.cloned());
                }
            }
        }
        if full {
            self.error("Paling banyak 31 orang dalam satu panggilan.");
        }
        self.show_picking();
    }

    pub(super) fn start_forward(&mut self, sources: Vec<MessageKey>) {
        self.forward = Some(Forward {
            sources,
            query: String::new(),
            picked: vec![],
        });
        self.show_forward();
    }

    /// The chosen messages, oldest first.
    pub(super) fn selected(&self) -> impl Iterator<Item = &Message> {
        let chosen = |m: &&Message| self.marks.selected.contains(&m.cursor.row);
        self.messages.iter().filter(chosen)
    }

    pub(super) fn toggle_select(&mut self, row: i32) {
        let ids: Vec<_> = self.all_at(row).iter().map(|m| m.cursor.row).collect();
        let all = ids.iter().all(|id| self.marks.selected.contains(id));
        for id in ids {
            match all {
                true => self.marks.selected.remove(&id),
                false => self.marks.selected.insert(id),
            };
        }
        self.show_messages();
        self.show_selecting();
    }

    pub(super) fn stop_select(&mut self) {
        if std::mem::take(&mut self.selecting) {
            self.marks.selected.clear();
            self.show_messages();
            self.show_selecting();
        }
    }

    pub(super) fn show_selecting(&self) {
        self.bridge(|b| {
            b.set_selecting(self.selecting);
            b.set_selected_count(self.selected().count() as i32);
        });
    }

    pub(super) fn close_find(&mut self) {
        self.find = None;
        self.found.clear();
        self.show_found();
    }

    pub(super) fn show_found(&self) {
        self.bridge(|b| {
            b.set_finding(self.find.is_some());
            b.set_found_count(self.found.len() as i32);
            b.set_found_at(self.found_at as i32);
        });
    }

    /// Goes to an older or newer message with the words looked for.
    pub(super) fn find_step(&mut self, delta: i32) {
        let count = self.found.len() as i32;
        if count > 0 {
            self.found_at = (self.found_at as i32 + delta).rem_euclid(count) as usize;
            self.show_find();
        }
    }

    pub(super) fn show_find(&mut self) {
        self.show_found();
        let Some(m) = self.found.get(self.found_at) else {
            return;
        };
        self.marks.focus = Some(m.cursor);
        self.older_blocked = true;
        self.send(Command::LoadFrom {
            chat: self.current.clone(),
            target: m.cursor,
        });
    }

    /// Whether the AI helper can be asked; if not, shows where its key goes.
    fn has_ai(&self) -> bool {
        if !self.ai_ready {
            self.bridge(|b| {
                b.set_settings_page(5);
                b.set_settings_open(true);
            });
            self.error("Terjemahan dan rangkuman butuh API key Google Gemini. Isi dulu di sini.");
        }
        self.ai_ready
    }

    pub(super) fn ask_ai(&mut self, row: i32, wish: model::Wish) {
        let Some(row) = self.at(row).map(|m| m.cursor.row) else {
            return;
        };
        if self.has_ai() {
            self.marks.answers.insert(row, None);
            self.send(Command::Ask { row, wish });
            self.show_messages();
        }
    }

    /// Nothing is sent before the user says of which messages.
    pub(super) fn open_digest(&self) {
        if !self.has_ai() {
            return;
        }
        let now = chrono::Local::now();
        let shown = |t: chrono::DateTime<chrono::Local>| {
            (
                t.format("%d/%m/%Y").to_string(),
                t.format("%H.%M").to_string(),
            )
        };
        let (from, to) = (shown(now - chrono::TimeDelta::days(1)), shown(now));
        self.bridge(|b| {
            b.set_digest_count(0);
            b.set_digest_text("".into());
            b.set_digesting(false);
            b.set_digest_from(from.0.into());
            b.set_digest_from_time(from.1.into());
            b.set_digest_to(to.0.into());
            b.set_digest_to_time(to.1.into());
            b.set_digest_open(true);
        });
    }

    pub(super) fn digest_between(&self, [from, at, to, until]: [&str; 4]) {
        let read = super::more::read_time;
        let (Some(from), Some(to)) = (read(from, at), read(to, until)) else {
            return self.error("Tulis tanggal seperti 31/12/2026 dan jam seperti 19.30.");
        };
        if from > to {
            return self.error("Waktu mulai harus sebelum waktu selesai.");
        }
        // The whole last minute.
        self.digest(-2, model::Span::Between(from, to + 59));
    }

    /// `count` says which choice is shown as taken. False if the AI helper has no key.
    pub(super) fn digest(&self, count: i32, span: model::Span) -> bool {
        if !self.has_ai() {
            return false;
        }
        self.bridge(|b| {
            b.set_digest_count(count);
            b.set_digest_text("".into());
            b.set_digesting(true);
            b.set_digest_open(true);
        });
        self.send(Command::Digest {
            chat: self.current.clone(),
            span,
        });
        true
    }

    pub(super) fn use_settings(&mut self, new: model::Settings) {
        self.settings = new;
        self.follow_settings();
        self.follow_ring();
        self.send(Command::SaveSettings(new));
    }

    /// Not for a page that was left since.
    pub(super) fn show_code(&self, id: &str, codes: &[String; 2]) {
        self.bridge(|b| {
            if b.get_code_id() != id {
                return;
            }
            let rows = |code: &String| {
                let rows = view::code_rows(code)
                    .into_iter()
                    .map(slint::SharedString::from);
                ModelRc::new(VecModel::from_iter(rows))
            };
            // The second only stands in where the first is missing.
            let [first, other] = match codes[0].is_empty() {
                true => [&codes[1], &codes[0]],
                false => [&codes[0], &codes[1]],
            };
            b.set_code_rows(rows(first));
            b.set_code_other(rows(other));
            b.set_code_state(if first.is_empty() { 2 } else { 1 });
        });
    }

    /// What is new in every version so far.
    pub(super) fn show_changes(&self) {
        let rows = crate::changelog::all().into_iter().map(|v| ui::ChangeRow {
            version: v.version.into(),
            date: v.date.into(),
            blocks: drawn(v.blocks),
        });
        let rows: Vec<_> = rows.collect();
        self.bridge(|b| b.set_changes(ModelRc::new(VecModel::from(rows))));
    }

    pub(super) fn open_settings(&mut self) {
        self.bridge(|b| {
            b.set_autostart(crate::autostart::is_on());
            b.set_settings_open(true);
        });
        self.send(Command::LoadPrivacy);
        self.load_me();
    }

    pub(super) fn follow_settings(&mut self) {
        self.speak();
        self.show_settings();
        self.apply_theme();
        self.draw_emoji();
        if let Some(tray) = self.tray.as_ref().and_then(|t| t.upgrade()) {
            tray.set_shown(self.settings.tray);
        }
        self.fit_zoom();
        // Colours and words change all over the window: draw it, without waiting for the mouse.
        if let Some(w) = self.window.upgrade() {
            w.window().request_redraw();
        }
    }

    /// Makes everything as large as chosen. Windows' own scale stays the base of it, so this
    /// has to be done again when the window comes to another screen.
    pub(super) fn fit_zoom(&self) {
        use slint::platform::WindowEvent;
        let zoom = self.settings.zoom;
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let w = window.window();
        if zoom == 100 && self.zoomed.get() == 100 {
            return;
        }
        let Some(own) = w.with_winit_window(|w| w.scale_factor() as f32) else {
            return;
        };
        self.zoomed.set(zoom);
        let scale_factor = own * zoom as f32 / 100.;
        if (w.scale_factor() - scale_factor).abs() > 0.001 {
            let size = w.size();
            w.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
            let size = size.to_logical(scale_factor);
            w.dispatch_event(WindowEvent::Resized { size });
        }
    }

    pub(super) fn play(&mut self, row: i32) {
        let Some(id) = self.at(row).map(|m| m.cursor.row) else {
            return;
        };
        match &self.player {
            Some((playing, player)) if *playing == id => {
                let _ = player.toggle();
            }
            _ => self.send(Command::PlayFile { row: id }),
        }
        self.show_playing();
    }

    /// Called several times a second while something is played or recorded.
    pub(super) fn show_playing(&mut self) {
        if self.player.as_ref().is_some_and(|(_, p)| p.failed()) {
            self.player = None;
            self.error(&crate::say!(
                "{platform} tidak bisa memutar suara ini. Simpan dulu, lalu buka di aplikasi lain.",
                platform = crate::lang::platform()
            ));
        }
        if self.player.as_ref().is_some_and(|(_, p)| p.ended()) {
            self.player = None;
        }
        if self.player.is_none() {
            self.stickers.borrow_mut().hear(None);
        }
        let playing = self
            .player
            .as_ref()
            .map(|(id, p)| (*id, p.paused(), p.progress()));
        let recorded = self.recorder.as_ref().map(|r| view::length(r.seconds()));
        let long = self.recorder.as_ref().is_some_and(|r| r.seconds() >= 5);
        let nothing = self.recorder.as_ref().is_some_and(Recorder::hears_nothing);
        let levels = self.recorder.as_ref().map(|r| r.levels(BARS));
        self.bridge(|b| {
            let (id, paused, (at, total)) = playing.unwrap_or((-1, true, (0., 0.)));
            b.set_playing_id(id as i32);
            b.set_paused(paused);
            b.set_played((at / total.max(0.1)).min(1.) as f32);
            b.set_played_time(view::length(at as u32).into());
            b.set_speed(format!("{}x", self.speed).replace('.', ",").into());
            b.set_recording(recorded.is_some());
            b.set_recorded_time(recorded.unwrap_or_default().into());
            b.set_recorded_nothing(nothing);
            b.set_recorded_long(long && !nothing);
            let levels = levels.unwrap_or_default();
            replace(b.get_recorded_levels(), levels, |m| {
                b.set_recorded_levels(m)
            });
        });
    }

    pub(super) fn send_voice(&mut self) {
        let voice = self.recorder.take().and_then(Recorder::finish);
        match voice {
            Some(voice) => {
                let quoted = match &self.compose {
                    Compose::Reply(q) => Some(q.clone()),
                    _ => None,
                };
                self.send(Command::SendVoice {
                    chat: self.current.clone(),
                    voice,
                    quoted,
                });
                self.scroll_to_end = true;
                self.leave_mode();
            }
            None => self.error("Rekaman terlalu pendek."),
        }
        self.show_playing();
        self.focus_back();
    }

    pub(super) fn send(&self, command: Command) {
        use Command as C;
        let ours = matches!(
            command,
            C::SendText { .. }
                | C::SendFiles { .. }
                | C::SendVoice { .. }
                | C::SendSticker { .. }
                | C::SendPlace { .. }
                | C::SendContacts { .. }
                | C::Forward { .. }
        );
        // Not in tests, which have no tray either.
        if ours && self.settings.sound && self.tray.is_some() {
            crate::chime::sent();
        }
        if self.commands.send(command).is_err() {
            self.error("Layanan chat berhenti. Buka ulang Walrust.");
        }
    }

    pub(super) fn bridge(&self, f: impl FnOnce(Bridge)) {
        if let Some(w) = self.window.upgrade() {
            f(w.global::<Bridge>());
        }
    }

    pub(super) fn error(&self, text: &str) {
        self.bridge(|b| b.set_error(t(text).into()));
    }

    pub(super) fn set_focus(&mut self, focused: bool) {
        self.focused = focused;
        self.bridge(|b| b.set_in_front(focused));
        let resting = std::mem::replace(&mut self.stickers.borrow_mut().resting, !focused);
        if resting && focused {
            // Asks for the stickers again, which starts them.
            self.bridge(|b| b.set_sticker_beat(b.get_sticker_beat().wrapping_add(1)));
        }
        // Fails only while closing.
        let _ = self.commands.send(Command::Focus(focused));
        self.visits = self.visits.wrapping_add(1);
        if !focused {
            // What comes while nobody looks gets a mark of its own.
            self.marks.unread = None;
            self.leave_hovered();
            let (queue, visit) = (self.queue.clone(), self.visits);
            slint::Timer::single_shot(ALONE, move || queue.send(UiUpdate::Alone(visit)));
        }
        self.mark_seen();
    }

    /// Gives back the memory of pictures that nobody looks at.
    pub(super) fn rest(&mut self) {
        self.close_folder();
        self.pictures.borrow_mut().rest();
        self.avatars.borrow_mut().rest();
        self.stickers.borrow_mut().rest();
        self.drawn.borrow_mut().rest();
        crate::memory::give_back();
    }

    /// Brings the window to the front, also from the tray.
    pub(super) fn show_window(&self) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        if w.show().is_ok() {
            w.window().with_winit_window(|w| {
                w.set_minimized(false);
                w.focus_window();
            });
        }
    }

    pub(super) fn arrived(&mut self, chat_name: &str, is_group: bool, m: &Message) {
        if self.focused && self.current == m.key.chat {
            return;
        }
        let mut body = if self.shows_words() {
            view::one_line(m.kind, &m.body)
        } else {
            t("Pesan baru").into()
        };
        if is_group && m.tags_me {
            body = match self.shows_words() {
                true => say!("{who} menyebut kamu: {body}", who = m.sender_name, body),
                false => say!("{who} menyebut kamu", who = m.sender_name),
            };
        } else if is_group {
            body = format!("{}: {body}", m.sender_name);
        }
        // Several unread messages of one chat share a notification.
        let chat = m.key.chat.clone();
        if !self.notified.contains_key(&chat) {
            self.lines.remove(&chat);
        }
        let (count, lines) = self.lines.entry(chat.clone()).or_default();
        *count += 1;
        lines.push(body.chars().take(70).collect());
        if lines.len() > 4 {
            lines.remove(0);
        }
        let (count, body) = (*count, lines.join("\n"));
        let title = match count {
            1 => chat_name.to_string(),
            _ => say!("{name} ({count} pesan)", name = chat_name, count),
        };
        self.notice(&chat, &title, &body);
    }

    /// The photo of a chat with our logo in its corner. One that has no photo, or whose
    /// photo is still on its way (it is asked for), gets the outline of a person.
    fn face_of(&self, chat: &str) -> Option<model::Face> {
        let image = self.avatars.borrow_mut().get(chat);
        let photo = image
            .to_rgba8()
            .and_then(|p| RgbaImage::from_raw(p.width(), p.height(), p.as_bytes().to_vec()));
        let picture = badged(photo)?;
        Some(model::Face {
            width: picture.width(),
            height: picture.height(),
            rgba: picture.into_raw(),
        })
    }

    pub(super) fn tapped(&mut self, chat: String, call: String, tap: model::Tap) {
        if self.guard.locked {
            return self.show_window();
        }
        match tap {
            model::Tap::Open => self.show_window(),
            model::Tap::Read => {
                self.take_back(&chat);
                self.send(Command::MarkRead { chat });
            }
            model::Tap::Answer => {
                let ringing = self.rings.last().filter(|(id, _)| *id == call);
                if let Some(video) = ringing.map(|(_, card)| card.video) {
                    self.show_window();
                    self.with_permission(Ask::Answer(call, video));
                }
            }
            model::Tap::Decline => {
                if self.rings.iter().any(|(id, _)| *id == call) {
                    self.stop_ringing(&call);
                    self.send(Command::DeclineCall(call));
                }
            }
        }
    }

    /// Whether notifications may say what was written.
    pub(super) fn shows_words(&self) -> bool {
        self.settings.preview && !self.guard.locked && !self.crowd.shares
    }

    /// Notifies about something in `chat`, or about the app if that is empty.
    pub(super) fn notice(&mut self, chat: &str, title: &str, body: &str) {
        if !self.settings.notify || self.focused && self.current == chat && !chat.is_empty() {
            return;
        }
        if self.settings.blink {
            self.call_attention(false);
        }
        // Do not disturb of Windows is asked here; on Linux it is where the sound is made.
        let hushed = cfg!(windows) && self.toasts.as_ref().and_then(Toasts::silence).is_some();
        if self.settings.sound && !hushed {
            crate::chime::play();
        }
        // Whoever sees our screen would read it too.
        let hidden = self.guard.locked || self.crowd.shares;
        let locked = (hidden, self.is_locked(chat));
        let (title, body) = may_tell(locked, title, body);
        let Some(toasts) = &self.toasts else {
            return self.plain_notice(false);
        };
        // Behind a password there is no photo and nothing to press.
        let about_chat = !locked.0 && !locked.1 && self.chats.iter().any(|c| c.id == chat);
        let face = about_chat.then(|| self.face_of(chat)).flatten();
        let taps: &[model::Tap] = match about_chat && chat != model::STATUS {
            true => &[model::Tap::Read],
            false => &[],
        };
        let (queue, target) = (self.queue.clone(), chat.to_string());
        let clicked = move |tap| {
            queue.send(match tap {
                model::Tap::Open => UiUpdate::Show(Some(target.clone()).filter(|c| !c.is_empty())),
                _ => UiUpdate::Tapped {
                    chat: target.clone(),
                    call: String::new(),
                    tap,
                },
            });
        };
        // Notifications can be turned off in Windows; the unread count still shows.
        let note = model::Note {
            title,
            body,
            face: face.as_ref(),
            taps,
        };
        if toasts.show(chat, note, clicked).is_ok() {
            self.notified.insert(chat.into(), false);
        }
    }

    /// Before Windows 10 there are no notifications like ours: a sound and the taskbar have
    /// to do.
    fn plain_notice(&self, urgent: bool) {
        // Not in tests, which have no tray either.
        if self.tray.is_some() {
            self.call_attention(urgent);
            // Walrust's own sounds have told of it, unless they are turned off.
            #[cfg(windows)]
            if urgent && !self.settings.sound {
                crate::plain::chime();
            }
        }
    }

    /// Lets the button in the taskbar blink until the window is used.
    fn call_attention(&self, urgent: bool) {
        use slint::winit_030::winit::window::UserAttentionType as Kind;
        // GNOME does not blink: it puts up "Walrust is ready" beside the notification.
        #[cfg(target_os = "linux")]
        if crate::tool::desktop_is("GNOME") {
            return;
        }
        if let (false, Some(w)) = (self.focused, self.window.upgrade()) {
            let kind = if urgent {
                Kind::Critical
            } else {
                Kind::Informational
            };
            w.window()
                .with_winit_window(|w| w.request_user_attention(Some(kind)));
        }
    }

    pub(super) fn show_call(&self, call: Option<ui::CallView>) {
        self.bridge(|b| {
            b.set_calling(call.is_some());
            b.set_call(call.unwrap_or_default());
        });
    }

    /// The one we take part in, or else one that still rings.
    pub(super) fn call_changed(&mut self, call: Option<model::Call>) {
        self.talking = call.is_some();
        crate::awake::during_call(call.as_ref().map(|c| c.video));
        if call.is_some() {
            // Not both into the same microphone.
            self.recorder = None;
            self.player = None;
            self.show_playing();
        }
        let was_alone = self.talking_to_one;
        self.talking_to_one = call.as_ref().is_some_and(|c| !c.group && !c.video);
        if was_alone && call.as_ref().is_some_and(|c| c.group) {
            // It grew while something else was on screen, so it does not cover that now.
            self.bridge(|b| b.set_call_small(true));
        }
        self.seen = call.as_ref().is_some_and(|c| c.camera || c.shares);
        self.crowd_changed(call.as_ref());
        if call.is_none() {
            self.call_faces = Default::default();
            self.bridge(|b| b.set_call_small(false));
        }
        // Nothing that was seen stays behind.
        self.bridge(|b| {
            if !self.seen {
                b.set_call_mine(slint::Image::default());
            }
            if !call.as_ref().is_some_and(|c| c.sees) {
                b.set_call_theirs(slint::Image::default());
            }
        });
        let shown = call.map(super::crowd::call_view);
        // Somebody else may have called meanwhile.
        self.show_call(shown.or_else(|| self.rings.last().map(|(_, card)| card.clone())));
        if !self.talking {
            self.bridge(|b| b.set_devices_open(false));
        }
        self.follow_ring();
        self.follow_mini();
    }

    /// New pictures of the call. Late ones of a camera that is off are not shown.
    pub(super) fn show_faces(&mut self) {
        self.show_crowd_faces();
        let (mine, theirs) = (self.call_faces.mine.take(), self.call_faces.theirs.take());
        self.bridge(|b| {
            if let Some(picture) = mine.filter(|_| self.seen) {
                b.set_call_mine(super::pictures::to_image(&picture));
            }
            if let Some(picture) = theirs.filter(|_| b.get_call().sees) {
                let image = super::pictures::to_image(&picture);
                self.show_mini_face(&image);
                b.set_call_theirs(image);
            }
        });
    }

    pub(super) fn end_call(&mut self) {
        if self.talking {
            self.send(Command::HangUp);
            // Gone from the screen at once, also while the engine of the call is busy.
            return self.call_changed(None);
        }
        if let Some((call, _)) = self.rings.pop() {
            self.follow_ring();
            self.show_call(self.rings.last().map(|(_, card)| card.clone()));
            self.send(Command::DeclineCall(call));
        }
    }

    /// Rings for as long as a call waits to be answered.
    pub(super) fn follow_ring(&self) {
        // Not in tests, which have no tray either.
        if self.tray.is_none() {
            return;
        }
        let now = chrono::Utc::now().timestamp();
        let heard = |card: &ui::CallView| {
            let muted = |c: &Chat| c.id == card.chat.as_str() && c.muted_until > now;
            !self.chats.iter().any(muted)
        };
        let wanted = self.settings.notify && self.settings.sound && !self.talking;
        // Do not disturb of Windows is asked here; on Linux it is where the sound is made.
        let hushed = cfg!(windows) && self.toasts.as_ref().and_then(Toasts::silence).is_some();
        crate::chime::ring(wanted && !hushed && self.rings.iter().any(|(_, c)| heard(c)));
    }

    pub(super) fn ring(
        &mut self,
        call: String,
        chat: String,
        name: &str,
        what: &str,
        can_answer: bool,
        video: bool,
    ) {
        let card = ui::CallView {
            chat: chat.as_str().into(),
            name: name.into(),
            initials: match self.is_group_chat(&chat) {
                true => view::GROUP.into(),
                false => view::face(name).into(),
            },
            tint: view::tint(&chat),
            what: what.into(),
            can_answer,
            video,
            ..Default::default()
        };
        // The same call may be told twice.
        self.rings.retain(|(id, _)| *id != call);
        self.rings.push((call.clone(), card.clone()));
        if !self.talking {
            self.show_call(Some(card));
        }
        self.follow_ring();
        let muted = |c: &Chat| c.id == chat && c.muted_until > chrono::Utc::now().timestamp();
        if !self.settings.notify || self.chats.iter().any(muted) {
            return;
        }
        self.call_attention(true);
        let Some(toasts) = &self.toasts else {
            return self.plain_notice(true);
        };
        let queue = self.queue.clone();
        // Nor do those learn it who see our screen.
        let hidden = self.guard.locked || self.crowd.shares;
        let locked = hidden || self.is_locked(&chat);
        let face = (!locked).then(|| self.face_of(&chat)).flatten();
        let taps: &[model::Tap] = match (self.guard.locked, can_answer) {
            (false, true) => &[model::Tap::Answer, model::Tap::Decline],
            _ => &[],
        };
        let id = call.clone();
        let clicked = move |tap| {
            queue.send(match tap {
                model::Tap::Open => UiUpdate::Show(Some(chat.clone())),
                _ => UiUpdate::Tapped {
                    chat: chat.clone(),
                    call: id.clone(),
                    tap,
                },
            });
        };
        let name = if hidden { "Walrust" } else { name };
        // With buttons there is nothing more to explain.
        let body = match can_answer {
            true if !taps.is_empty() => what.to_string(),
            true => say!("{what}\nBuka Walrust untuk mengangkat.", what),
            false => say!("{what}\nAngkat di HP kamu.", what),
        };
        let note = model::Note {
            title: name,
            body: &body,
            face: face.as_ref(),
            taps,
        };
        // Not both rings at once.
        toasts.leave_sound_to_us(self.settings.sound);
        if toasts.ring(&call, note, clicked).is_ok() {
            self.ringing.insert(call);
        }
    }

    pub(super) fn stop_ringing(&mut self, call: &str) {
        self.rings.retain(|(id, _)| id != call);
        self.follow_ring();
        if !self.talking {
            self.show_call(self.rings.last().map(|(_, card)| card.clone()));
        }
        if let (true, Some(toasts)) = (self.ringing.remove(call), &self.toasts) {
            toasts.remove(call);
        }
    }

    /// Tells in the settings what keeps notifications off the screen.
    pub(super) fn check_silence(&self) {
        let silence = self.toasts.as_ref().and_then(Toasts::silence);
        self.bridge(|b| {
            b.set_silence(match silence {
                None => 0,
                Some(crate::toast::Silence::DoNotDisturb) => 1,
                Some(crate::toast::Silence::Off) => 2,
            });
        });
    }

    pub(super) fn try_notification(&self) {
        self.check_silence();
        if self.settings.sound {
            crate::chime::play();
        }
        let shown = self.toasts.as_ref().map(|toasts| {
            let body = t("Kalau ini muncul di layar, notifikasi Walrust sudah jalan.");
            let note = model::Note {
                title: t("Tes notifikasi"),
                body,
                face: None,
                taps: &[],
            };
            toasts.show("tes", note, |_| {})
        });
        if !matches!(shown, Some(Ok(()))) {
            self.error(&crate::say!(
                "{platform} menolak notifikasi dari Walrust.",
                platform = crate::lang::platform()
            ));
        }
    }

    /// What the list on the left shows.
    pub(super) fn choose_filter(&mut self, filter: i32) {
        self.leave_hovered();
        // The updates of others take the place of the chat.
        let closes = view::Filter::from_index(filter) == view::Filter::Status;
        if closes && self.keeps_unsent(Away::Filter(filter)) {
            return;
        }
        self.filter = view::Filter::from_index(filter);
        if self.filter != view::Filter::Locked {
            self.close_folder();
        }
        self.results.clear();
        if self.filter != view::Filter::Starred {
            self.starred_in = None;
        }
        self.show_star_place();
        self.bridge(|b| {
            b.set_filter(filter);
            b.set_community_open(false);
        });
        match self.filter {
            view::Filter::Starred => self.send(Command::LoadStarred {
                chat: self.starred_in.clone(),
            }),
            view::Filter::Calls => {
                self.call_query.clear();
                self.send(Command::CallsSeen);
            }
            view::Filter::Channels => self.send(Command::LoadChannels),
            view::Filter::Status => {
                self.send(Command::LoadStatuses);
                // Beside the updates there is no chat.
                if !self.current.is_empty() {
                    self.close_chat();
                }
            }
            _ => {}
        }
        self.show_chats();
    }

    /// Takes back notifications of chats that were read, here or on the phone.
    pub(super) fn remove_read_notifications(&mut self) {
        let Some(toasts) = &self.toasts else { return };
        for id in read_since(&mut self.notified, &self.chats) {
            toasts.remove(&id);
        }
    }

    /// What it told about is on screen now.
    pub(super) fn take_back(&mut self, chat: &str) {
        if let (Some(_), Some(toasts)) = (self.notified.remove(chat), &self.toasts) {
            toasts.remove(chat);
        }
    }

    pub(super) fn pictures_changed(&self) {
        self.bridge(|b| b.set_picture_version(b.get_picture_version().wrapping_add(1)));
    }

    pub(super) fn view_photo(&mut self, m: &Message) {
        let row = m.cursor.row;
        self.viewing = Some(row);
        let small = self.pictures.borrow_mut().get(row as i32).image;
        self.bridge(|b| {
            b.set_viewer_image(small);
            b.set_viewer_caption(m.body.as_str().into());
            b.set_viewer_can_save(true);
            b.set_viewer_loading(true);
            b.set_viewer_shown(b.get_viewer_shown().wrapping_add(1));
            b.set_viewing(true);
        });
        self.viewer_sharp = false;
        if self.viewed().is_none() {
            self.gallery.push(m.clone());
        }
        self.viewer_marks();
        self.send(Command::LoadBeside {
            chat: m.key.chat.clone(),
            at: m.cursor,
        });
        self.send(Command::LoadPicture {
            row,
            side: self.longest_side(),
            full: true,
        });
    }

    /// Zoomed in, the photo in the size of the window is not enough.
    pub(super) fn sharpen_viewer(&mut self) {
        if let Some(row) = self.viewing
            && !std::mem::replace(&mut self.viewer_sharp, true)
        {
            self.send(Command::LoadPicture {
                row,
                side: self.longest_side().max(4000),
                full: true,
            });
        }
    }

    pub(super) fn longest_side(&self) -> u32 {
        let size = self.window.upgrade().map(|w| w.window().size());
        size.map_or(1080, |s| s.width.max(s.height).max(320))
    }

    /// Shows the profile photo of the open chat.
    pub(super) fn view_avatar(&mut self) {
        if let Some(name) = self.chat().map(|c| c.name.clone()) {
            self.view_photo_of(self.current.clone(), &name);
        }
    }

    /// Asks for our own photo in the size of the profile page, while that can be seen.
    pub(super) fn load_me(&self) {
        let open = |w: AppWindow| {
            let b = w.global::<Bridge>();
            b.get_settings_open() && b.get_connection() == Connection::Online
        };
        if !self.me.is_empty() && self.window.upgrade().is_some_and(open) {
            self.send(Command::ViewAvatar {
                id: self.me.clone(),
                side: FACE_SIDE,
            });
        }
    }

    pub(super) fn view_me(&mut self) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let b = w.global::<Bridge>();
        self.view_photo_of(b.get_me_id().into(), &b.get_me_name());
    }

    /// The large profile photo, if it was seen a moment ago.
    pub(super) fn face(&self, id: &str) -> Option<&model::Picture> {
        self.faces.iter().find(|(of, _)| of == id).map(|(_, p)| p)
    }

    pub(super) fn keep_face(&mut self, id: String, picture: model::Picture) {
        self.faces.retain(|(of, _)| *of != id);
        self.faces.insert(0, (id, picture));
        self.faces.truncate(4);
    }

    /// First the small one we have.
    pub(super) fn view_photo_of(&mut self, id: String, name: &str) {
        let known = self.face(&id).map(to_image);
        let loading = known.is_none();
        let small = known.unwrap_or_else(|| self.avatars.borrow().square(&id));
        if small.size().width == 0 {
            return;
        }
        self.viewing_avatar = Some(id.clone());
        self.bridge(|b| {
            b.set_viewer_image(small);
            b.set_viewer_caption(name.into());
            b.set_viewer_can_save(false);
            b.set_viewer_loading(loading);
            b.set_viewer_shown(b.get_viewer_shown().wrapping_add(1));
            b.set_viewing(true);
        });
        if loading {
            self.send(Command::ViewAvatar {
                id,
                side: FACE_SIDE,
            });
        }
    }

    /// Uses the language of the settings from now on.
    pub(super) fn speak(&mut self) {
        let Some(code) = crate::lang::choose(self.settings.shown_in) else {
            return;
        };
        #[cfg(windows)]
        crate::emoji::read_chinese(code == "zh_TW");
        // Bundled with the window, so it is always there.
        let _ = slint::select_bundled_translation(code);
        self.name_choices();
        self.show_accounts();
        self.show_chats();
        self.show_messages();
        self.show_subtitle();
        self.show_stories();
        self.send(Command::LoadPrivacy);
    }

    /// Colours and languages, by the names they have in the chosen language.
    pub(super) fn name_choices(&self) {
        let presets = crate::look::PRESETS.map(|(name, color)| ui::Preset {
            name: t(name).into(),
            color: self::color(color),
        });
        let languages = crate::ai::LANGUAGES.map(|l| t(l.0).into());
        self.bridge(|b| {
            b.set_presets(ModelRc::new(VecModel::from(presets.to_vec())));
            b.set_languages(ModelRc::new(VecModel::from(languages.to_vec())));
        });
    }

    pub(super) fn show_settings(&self) {
        let s = &self.settings;
        let shown = ui::Settings {
            theme: s.theme as i32,
            notify: s.notify,
            preview: s.preview,
            enter_sends: s.enter_sends,
            keep_running: s.keep_running,
            text_size: s.text_size as i32,
            wallpaper: s.wallpaper,
            doodles: s.doodles,
            accent: color(s.accent),
            language: s.language,
            shown_in: s.shown_in,
            lock_after: s.lock_after as i32,
            sidebar: s.sidebar as i32,
            font: s.font.clamp(0, extras::FONTS.len() as i32 - 1),
            check_updates: s.check_updates,
            own_emoji: s.own_emoji,
            tray: s.tray,
            blink: s.blink,
            zoom: s.zoom as i32,
            cards: s.cards,
            quality: s.quality,
            auto_photos: s.auto_photos,
            auto_audio: s.auto_audio,
            auto_videos: s.auto_videos,
            auto_documents: s.auto_documents,
            camera: s.camera,
            location: s.location,
            microphone: s.microphone,
            peek: s.peek,
            private_view: s.private_view,
            sound: s.sound,
            mic: s.mic,
            speaker: s.speaker,
            webcam: s.webcam,
            voice_calls: s.voice_calls,
            video_calls: s.video_calls,
            mini: s.mini,
            less_echo: s.less_echo,
        };
        let light = crate::look::look(s.accent, false);
        let dark = crate::look::look(s.accent, true);
        let look = ui::Look {
            light_accent: color(light.accent),
            light_on: color(light.on),
            light_mine: color(light.mine),
            dark_accent: color(dark.accent),
            dark_on: color(dark.on),
            dark_mine: color(dark.mine),
        };
        self.bridge(|b| {
            b.set_look(look);
            b.set_settings(shown);
        });
    }

    pub(super) fn apply_theme(&self) {
        use slint::language::ColorScheme;
        let scheme = match self.settings.theme {
            model::Theme::System => ColorScheme::Unknown,
            model::Theme::Light => ColorScheme::Light,
            model::Theme::Dark => ColorScheme::Dark,
        };
        if let Some(w) = self.window.upgrade() {
            w.global::<Palette>().set_color_scheme(scheme);
        }
    }

    /// Whether something here was not sent yet and leaving would throw it away. Then the
    /// user is asked first, and `away` happens if they do not want it anymore.
    pub(super) fn keeps_unsent(&mut self, away: Away) -> bool {
        let spoken = |r: &Recorder| r.seconds() >= 5 && !r.hears_nothing();
        let doubt = if !self.attachments.is_empty() {
            ui::Doubt::Files
        } else if self.recorder.as_ref().is_some_and(spoken) {
            ui::Doubt::Recording
        } else {
            return false;
        };
        self.away = Some(away);
        self.bridge(|b| b.set_doubt(doubt));
        true
    }

    /// It was thrown away: goes where the user wanted to go, if anywhere.
    pub(super) fn go_away(&mut self) {
        match self.away.take() {
            Some(Away::Chat(id, target)) => self.open(&id, target),
            Some(Away::Nowhere) => self.close_chat(),
            Some(Away::Filter(filter)) => self.choose_filter(filter),
            Some(Away::Account(id)) => self.change_account(id),
            None => {}
        }
    }

    pub(super) fn close_chat(&mut self) {
        self.recorder = None;
        self.player = None;
        self.show_playing();
        self.close_pages();
        self.current.clear();
        self.messages.clear();
        self.attachments.clear();
        self.show_attachments();
        self.compose = Compose::New;
        self.offer(vec![]);
        self.bridge(|b| {
            b.set_current_id("".into());
            b.set_mode(ComposerMode::New);
        });
        self.show_messages();
        self.focus_back();
    }

    /// Closes whatever lies over everything else; false if nothing does.
    pub(super) fn close_top(&mut self) -> bool {
        let Some(w) = self.window.upgrade() else {
            return false;
        };
        let b = w.global::<Bridge>();
        if b.get_doubt() != ui::Doubt::None {
            // Nothing is lost without an answer.
            b.set_doubt(ui::Doubt::None);
            self.away = None;
            self.focus_back();
        } else if b.get_viewing() {
            self.close_viewer();
        } else if b.get_film_open() {
            self.close_film();
        } else if b.get_paper_open() {
            self.close_paper();
        } else if self.story.is_some() {
            self.close_story();
        } else if self.peek.stays {
            self.close_peek();
        } else {
            return false;
        }
        true
    }

    /// Keys go to the open chat again, or nowhere.
    pub(super) fn focus_back(&self) {
        if let Some(w) = self.window.upgrade() {
            let theme = w.global::<ui::Theme>();
            // Only what lay over a page closed.
            let b = w.global::<Bridge>();
            let call = b.get_call();
            let large = b.get_calling() && (call.video || call.group) && !b.get_call_small();
            if b.get_info_open() || b.get_settings_open() || large && call.stage > 0 {
                theme.set_refocus(theme.get_refocus().wrapping_add(1));
            } else if self.current.is_empty() {
                w.invoke_focus_window();
            } else {
                w.invoke_focus_composer();
            }
        }
    }

    pub(super) fn written(&mut self, text: &str, cursor: i32) {
        if self.current.is_empty() {
            return;
        }
        // Text typed while editing is not a draft of a new message.
        if !matches!(self.compose, Compose::Edit(_)) {
            self.save_draft(text);
        }
        if !text.is_empty() {
            self.send(Command::Typing {
                chat: self.current.clone(),
            });
        }
        self.writing = (text.to_string(), cursor);
        self.offer_mentions(text, cursor);
        let url = match self.compose {
            // The card of a sent message stays as it is.
            Compose::Edit(_) => "",
            _ => view::first_link(text).unwrap_or_default(),
        };
        if url != self.linked {
            self.linked = url.into();
            self.bridge(|b| b.set_card_shape(0));
            self.send(Command::LookUp { url: url.into() });
        }
    }

    pub(super) fn show_card(&self, card: model::Preview) {
        if card.url != self.linked || self.current.is_empty() {
            return;
        }
        let photo = crate::media::load_card(0, &card.picture, 160);
        self.bridge(|b| {
            b.set_card_image(photo.map_or_else(Image::default, |p| super::pictures::to_image(&p)));
            b.set_card_title(card.title.as_str().into());
            b.set_card_text(card.text.as_str().into());
            b.set_card_site(crate::unfurl::site(&card.url).into());
            b.set_card_shape(view::link_shape(&card));
        });
    }

    pub(super) fn close_viewer(&mut self) {
        self.viewing = None;
        self.viewing_avatar = None;
        self.gallery.clear();
        self.bridge(|b| {
            b.set_viewing(false);
            b.set_viewer_older(false);
            b.set_viewer_newer(false);
            b.set_viewer_image(Image::default());
        });
        self.focus_back();
    }

    /// Photos and videos, or with `sounds` music and recordings.
    pub(super) fn pick_files(&self, shown: bool, sounds: bool) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(&w.window().window_handle());
        if shown {
            let types = ["jpg", "jpeg", "png", "webp", "mp4"];
            dialog = dialog.add_filter(t("Foto dan video"), &types);
        }
        if sounds {
            dialog = dialog.add_filter(t("Suara"), &media::SOUNDS);
        }
        let shown = shown || sounds;
        let (queue, chat) = (self.queue.clone(), self.current.clone());
        let picking = slint::spawn_local(async move {
            if let Some(files) = dialog.pick_files().await {
                let files = files.iter().map(|f| f.path().to_owned()).collect();
                queue.send(UiUpdate::Picked { chat, files, shown });
            }
        });
        if picking.is_err() {
            self.error("Pilihan file tidak bisa dibuka.");
        }
    }

    pub(super) fn save_as(&self, m: &Message) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let mut name = Self::file_name(m);
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(&w.window().window_handle());
        // A name that nothing in the folder for downloads has yet.
        if let Some(folder) = media::downloads() {
            let free = media::free_name(&folder, &name);
            name = media::file_name(&free);
            dialog = dialog.set_directory(folder);
        }
        let dialog = dialog.set_file_name(name);
        let (commands, row) = (self.commands.clone(), m.cursor.row);
        let _ = slint::spawn_local(async move {
            if let Some(to) = dialog.save_file().await {
                let to = to.path().to_owned();
                let _ = commands.send(Command::SaveFile { row, to });
            }
        });
    }

    /// Into the folder for downloads, without asking.
    pub(super) fn keep_files(&self, messages: &[Message]) {
        let Some(folder) = media::downloads() else {
            return self.error("Folder Unduhan tidak ditemukan.");
        };
        for m in messages.iter().filter(|m| m.media.is_some()) {
            self.send(Command::KeepFile {
                row: m.cursor.row,
                folder: folder.clone(),
                name: Self::file_name(m),
            });
        }
    }

    fn file_name(m: &Message) -> String {
        match &m.media {
            Some(f) if !f.name.is_empty() => media::safe_name(&f.name),
            _ => {
                let time = chrono::DateTime::from_timestamp(m.cursor.timestamp, 0);
                let time = time.unwrap_or_default().with_timezone(&chrono::Local);
                let end = match m.kind {
                    model::Kind::Video => "mp4",
                    model::Kind::Audio => "ogg",
                    model::Kind::Sticker => "webp",
                    _ => "jpeg",
                };
                let what = match m.kind {
                    model::Kind::Video => "Video",
                    model::Kind::Audio => "Audio",
                    model::Kind::Sticker => "Sticker",
                    _ => "Image",
                };
                let time = time.format("%Y-%m-%d at %H.%M.%S");
                format!("WhatsApp {what} {time}.{end}")
            }
        }
    }

    pub(super) fn dropped_file(&mut self, file: PathBuf) {
        // A folder cannot be sent.
        if !file.is_file() {
            return;
        }
        if self.current.is_empty() {
            self.dropped.push(file);
            self.error("Pilih chat untuk mengirim file.");
        } else {
            self.picked(vec![file], true);
        }
    }

    pub(super) fn picked(&mut self, files: Vec<PathBuf>, shown: bool) {
        let room = ATTACH_LIMIT.saturating_sub(self.attachments.len());
        if files.len() > room {
            self.error("Paling banyak 30 file sekali kirim.");
        }
        self.attachments
            .extend(files.into_iter().take(room).map(|f| {
                let kind = if shown {
                    media::shown_as(&f)
                } else {
                    model::Kind::Document
                };
                (f, kind)
            }));
        self.bridge(|b| b.set_emoji_open(false));
        self.show_attachments();
        self.load_previews();
        if let Some(w) = self.window.upgrade() {
            w.invoke_focus_composer();
        }
    }

    pub(super) fn show_attachments(&mut self) {
        let listed = &self.attachments;
        self.previews
            .retain(|file, _| listed.iter().any(|f| f.0 == *file));
        let rows = self.attachments.iter().map(|(f, kind)| {
            let size = std::fs::metadata(f).map_or(0, |m| m.len());
            ui::AttachRow {
                name: media::file_name(f).into(),
                detail: format!("{} · {}", view::one_line(*kind, ""), view::file_size(size)).into(),
                kind: view::sign(*kind),
                picture: self.previews.get(f).cloned().unwrap_or_default(),
            }
        });
        let rows: Vec<_> = rows.collect();
        self.bridge(|b| {
            let last = rows.len() as i32 - 1;
            b.set_attachment_at(b.get_attachment_at().clamp(0, last.max(0)));
            replace(b.get_attachments(), rows, |m| b.set_attachments(m));
        });
    }

    /// Marks the open chat read, but only while someone can actually see it.
    pub(super) fn mark_seen(&self) {
        // Locked, nobody has read anything.
        let seen = self.focused && !self.guard.locked;
        if seen && self.chat().is_some_and(|c| c.unread > 0) {
            self.send(Command::MarkRead {
                chat: self.current.clone(),
            });
        }
    }

    pub(super) fn offer(&mut self, members: Vec<Mention>) {
        self.offered = members;
        let rows = self.offered.iter().cloned().map(|m| {
            let everyone = m.address == model::EVERYONE;
            let mut row = super::connect::person_row(m);
            if everyone {
                row.number = t("Beri tahu semua anggota").into();
                row.initials = "@".into();
            }
            row
        });
        let rows: Vec<_> = rows.collect();
        self.bridge(|b| b.set_mentions(ModelRc::new(VecModel::from(rows))));
    }

    pub(super) fn offer_mentions(&mut self, text: &str, cursor: i32) {
        let range = view::mention_at(text, cursor as usize);
        let Some(range) = range.filter(|_| self.chat().is_some_and(|c| c.is_group)) else {
            if !self.offered.is_empty() {
                self.offer(vec![]);
            }
            return;
        };
        let query = &text[range.start + 1..range.end];
        // A finished "@Name " is not a search any more.
        let done = |m: &Mention| query.strip_prefix(m.name.as_str()) == Some(" ");
        match &self.members {
            _ if self.mentioned.iter().any(done) => self.offer(vec![]),
            Some(members) if !members.is_empty() || !query.is_empty() => {
                let found = view::matching_members(members, query);
                self.offer(found.into_iter().cloned().collect());
            }
            // Not known yet; with each new "@" they are asked for again.
            _ => {
                self.members = Some(vec![]);
                self.send(Command::LoadMembers {
                    chat: self.current.clone(),
                });
            }
        }
    }

    pub(super) fn pick_mention(&mut self, index: usize, text: &str, cursor: i32) {
        let range = view::mention_at(text, cursor as usize);
        let (Some(mut m), Some(range)) = (self.offered.get(index).cloned(), range) else {
            return;
        };
        m.name = crate::store::unused_name(m.name, &m.address, &self.mentioned);
        let name = format!("@{} ", m.name);
        let cursor = range.start + name.len();
        let mut text = text.to_string();
        text.replace_range(range, &name);
        self.mentioned.push(m);
        self.offer(vec![]);
        self.writing = Default::default();
        if let Some(w) = self.window.upgrade() {
            w.invoke_set_composer_at(text.as_str().into(), cursor as i32);
            w.invoke_focus_composer();
        }
        if !matches!(self.compose, Compose::Edit(_)) {
            self.save_draft(&text);
        }
    }

    pub(super) fn show_forward(&self) {
        let rows = self.forward.as_ref().map_or(vec![], |f| {
            view::forward_rows(&self.chats, &f.query, &f.picked)
        });
        self.bridge(|b| {
            b.set_forward_picked(self.forward.as_ref().map_or(0, |f| f.picked.len() as i32));
            replace(b.get_forward_chats(), rows, |m| b.set_forward_chats(m));
            b.set_forwarding(self.forward.is_some());
        });
    }

    /// The line under the chat's name.
    pub(super) fn show_subtitle(&self) {
        let Some(chat) = self.chat() else { return };
        let typing = self.typing.get(&chat.id);
        let text = match typing {
            Some(names) => view::typing_text(names, chat.is_group),
            None if chat.id == model::STATUS => t("Hilang sendiri setelah 24 jam").into(),
            None if view::is_channel(&chat.id) => t("Info saluran").into(),
            None if chat.is_group => match self.group_names.get(&chat.id) {
                Some(names) => format!("{names}, {}", t("Kamu")),
                None => t("Info grup").into(),
            },
            None => {
                let (online, seen) = self.presence.get(&chat.id).copied().unwrap_or_default();
                view::presence_text(online, seen, &chrono::Local::now())
            }
        };
        // Three say enough; the header counts them all.
        let typists: Vec<ui::Typist> = typing
            .into_iter()
            .flatten()
            .take(3)
            .map(|name| {
                // In a group their photo is found by who wrote under this name before.
                let id = match chat.is_group {
                    false => chat.id.clone(),
                    true => self.address_of(name),
                };
                ui::Typist {
                    initials: view::face(name).into(),
                    tint: view::tint(&id),
                    id: id.into(),
                    name: match chat.is_group {
                        true => name.as_str().into(),
                        false => "".into(),
                    },
                }
            })
            .collect();
        self.bridge(|b| {
            b.set_typists(ModelRc::new(VecModel::from(typists)));
            b.set_typing(typing.is_some());
            b.set_current_kind(text.into());
        });
    }

    /// The address of a member of the open group, or nothing: then initials are shown.
    fn address_of(&self, name: &str) -> String {
        let wrote = self.messages.iter().rev().find(|m| m.sender_name == name);
        let listed = || {
            let members = self.members.as_deref().unwrap_or_default();
            members.iter().find(|m| m.name == name)
        };
        wrote
            .map(|m| m.key.sender.clone())
            .or_else(|| listed().map(|m| m.address.clone()))
            .unwrap_or_default()
    }

    pub(super) fn at(&self, row: i32) -> Option<&Message> {
        self.all_at(row).first()
    }

    /// More than one for an album.
    pub(super) fn all_at(&self, row: i32) -> &[Message] {
        let row = usize::try_from(row).ok().and_then(|r| self.index.get(r));
        let range = row.cloned().flatten();
        range.and_then(|r| self.messages.get(r)).unwrap_or_default()
    }

    /// Shows the photos of an album as messages of their own.
    pub(super) fn unfold(&mut self, row: i32) {
        let ids: Vec<_> = self.all_at(row).iter().map(|m| m.cursor.row).collect();
        self.marks.unfolded.extend(ids);
        self.show_messages();
    }

    pub(super) fn open_item(&mut self, m: &Message) {
        match cinema::kind_of(m) {
            model::Kind::Image => self.view_photo(m),
            model::Kind::Video => self.open_film(m),
            model::Kind::Sticker => self.play_sticker(m.cursor.row),
            _ if Self::is_paper(m) => self.open_paper(m),
            _ => self.send(Command::OpenFile { row: m.cursor.row }),
        }
    }

    pub(super) fn chat(&self) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == self.current)
    }

    /// Opens the chat with a person, which may be new.
    pub(super) fn write_to(&mut self, id: &str) {
        self.start_for = 0;
        self.send(Command::StartChat { who: id.into() });
    }

    pub(super) fn open(&mut self, id: &str, target: Option<Cursor>) {
        if self.is_hidden(id) {
            return self.open_folder(Some((id.into(), target)));
        }
        // Closed for good: it would take the keys.
        self.peek.stays = false;
        self.leave_hovered();
        if !self.chats.iter().any(|c| c.id == id) {
            // Somebody who called, but with whom nobody wrote yet. What is open stays until
            // there is a chat: what is written must never go to another one than is shown.
            return match id.ends_with("@g.us") || view::is_channel(id) {
                true => self.error("Chat ini sudah tidak ada di Walrust."),
                false => self.write_to(id),
            };
        }
        let same = self.current == id;
        if !same && self.keeps_unsent(Away::Chat(id.into(), target)) {
            return;
        }
        if !same {
            // Neither belongs to the chat that is opened.
            self.recorder = None;
            self.player = None;
            self.show_playing();
            self.close_pages();
        }
        self.current = id.into();
        let Some(chat) = self.chat().cloned() else {
            return self.close_chat();
        };
        self.take_back(id);
        self.marks.focus = target;
        self.older_blocked = true;
        if !same {
            self.messages.clear();
            self.marks.answers.clear();
            self.marks.unread = None;
            self.opened_unread = if target.is_none() { chat.unread } else { 0 };
            self.show_messages();
            self.compose = Compose::New;
            self.attachments.clear();
            self.show_attachments();
            self.members = None;
            self.mentioned = chat.draft_mentions.clone();
            self.tags = chat.tags.clone();
            self.show_tags();
            self.writing = Default::default();
            self.offer(vec![]);
            self.show_subtitle();
            self.show_pinned();
            self.bridge(|b| {
                b.set_read_only(view::is_channel(id));
                b.set_silent(chat.quiet);
                let news = chat.community != model::Community::None;
                let group = chat.is_group && !news && !view::is_channel(id);
                let person = ["@s.whatsapp.net", "@lid"].iter().any(|s| id.ends_with(s));
                b.set_can_call(person || group);
                b.set_mode(ComposerMode::New);
                b.set_current_name(chat.name.as_str().into());
                b.set_current_initials(view::chat_face(&chat).into());
                b.set_current_community(chat.parent.as_str().into());
                b.set_current_tint(view::tint(&chat.id));
                b.set_current_id(id.into());
            });
            if let Some(w) = self.window.upgrade() {
                w.invoke_set_composer(chat.draft.as_str().into());
            }
        }
        if let Some(w) = self.window.upgrade() {
            w.invoke_focus_composer();
        }
        // Those dropped while no chat was open.
        if !self.dropped.is_empty() {
            let files = std::mem::take(&mut self.dropped);
            self.picked(files, true);
        }
        self.scroll_to_end = target.is_none();
        self.send(match target {
            Some(target) => Command::LoadFrom {
                chat: id.into(),
                target,
            },
            None => Command::LoadMessages {
                chat: id.into(),
                before: None,
            },
        });
        if chat.unread > 0 {
            self.send(Command::MarkRead { chat: id.into() });
        }
        if chat.marked {
            let action = model::ChatAction::Unread(false);
            self.send(Command::Chat {
                chat: id.into(),
                action,
            });
        }
    }

    pub(super) fn show_pinned(&self) {
        let pinned = self.chat().and_then(|c| c.pinned_message.as_ref());
        let text = pinned.map_or("", |p| &p.line);
        self.bridge(|b| b.set_pinned_text(text.into()));
    }

    pub(super) fn step(&mut self, delta: i32) {
        let chats: Vec<_> = self.chats.iter().filter(|c| !view::is_apart(c)).collect();
        let count = chats.len() as i32;
        if count == 0 {
            return;
        }
        let now = chats.iter().position(|c| c.id == self.current);
        let next = now.map_or(0, |i| (i as i32 + delta).rem_euclid(count));
        let id = chats[next as usize].id.clone();
        self.open(&id, None);
    }

    pub(super) fn save_draft(&mut self, text: &str) {
        let chat = self.current.clone();
        let mut mentions = self.mentioned.clone();
        mentions.retain(|m| text.contains(&format!("@{}", m.name)));
        // Kept here too, so switching away and back does not wait for the database.
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
            c.draft = text.into();
            c.draft_mentions = mentions.clone();
        }
        self.send(Command::SaveDraft {
            chat,
            text: text.into(),
            mentions,
        });
    }

    pub(super) fn show_tags(&self) {
        self.bridge(|b| b.set_tag_count(self.tags.len() as i32));
    }

    /// On to the next message that mentions us.
    pub(super) fn next_tag(&mut self) {
        if !self.tags.is_empty() {
            let next = self.tags.remove(0);
            self.show_tags();
            let chat = self.current.clone();
            self.open(&chat, Some(next));
        }
    }

    pub(super) fn submit(&mut self, text: &str) {
        let text = text.trim();
        let editing = matches!(self.compose, Compose::Edit(_));
        let files = match editing {
            true => vec![],
            false => std::mem::take(&mut self.attachments),
        };
        if (text.is_empty() && files.is_empty()) || self.current.is_empty() {
            return;
        }
        let chat = self.current.clone();
        let text = text.to_string();
        let mentions = std::mem::take(&mut self.mentioned);
        self.offer(vec![]);
        if !files.is_empty() {
            self.send_files(files, text, mentions);
            self.show_attachments();
            self.marks.unread = None;
            self.scroll_to_end = true;
            self.save_draft("");
            self.leave_mode();
            return;
        }
        self.send(match &self.compose {
            Compose::Edit(target) => Command::Edit {
                target: target.clone(),
                text,
                mentions,
            },
            Compose::Reply(q) => Command::SendText {
                chat,
                text,
                quoted: Some(q.clone()),
                mentions,
            },
            Compose::New => Command::SendText {
                chat,
                text,
                quoted: None,
                mentions,
            },
        });
        if !matches!(self.compose, Compose::Edit(_)) {
            // Whoever answers has read what was there.
            self.marks.unread = None;
            self.scroll_to_end = true;
            self.save_draft("");
        }
        self.leave_mode();
    }

    /// Photos first, then videos, documents and sounds; the text and the quote go with the
    /// first file.
    pub(super) fn send_files(
        &self,
        files: Vec<(PathBuf, model::Kind)>,
        text: String,
        mentions: Vec<Mention>,
    ) {
        let quoted = match &self.compose {
            Compose::Reply(q) => Some(q.clone()),
            _ => None,
        };
        let mut first = Some((text, quoted, mentions));
        for kind in [
            model::Kind::Image,
            model::Kind::Video,
            model::Kind::Document,
            model::Kind::Audio,
        ] {
            let same = files.iter().filter(|f| f.1 == kind);
            let files: Vec<_> = same.map(|f| f.0.clone()).collect();
            if files.is_empty() {
                continue;
            }
            let (mut caption, mut quoted, mut mentions) = first.take().unwrap_or_default();
            // Nothing can be written below a sound, so the words go on their own.
            if kind == model::Kind::Audio && !caption.is_empty() {
                self.send(Command::SendText {
                    chat: self.current.clone(),
                    text: std::mem::take(&mut caption),
                    quoted: quoted.take(),
                    mentions: std::mem::take(&mut mentions),
                });
            }
            self.send(Command::SendFiles {
                chat: self.current.clone(),
                files,
                kind,
                caption,
                quoted,
                mentions,
            });
        }
    }

    pub(super) fn edit(&mut self, m: &Message) {
        self.set_mode(Compose::Edit(m.key.clone()), t("Edit pesan"), &m.body);
        self.mentioned = m.mentions.clone();
        if let Some(w) = self.window.upgrade() {
            w.invoke_set_composer(m.body.as_str().into());
        }
    }

    pub(super) fn set_mode(&mut self, mode: Compose, title: &str, body: &str) {
        self.compose = mode;
        let mode = match self.compose {
            Compose::New => ComposerMode::New,
            Compose::Reply(_) => ComposerMode::Reply,
            Compose::Edit(_) => ComposerMode::Edit,
        };
        self.bridge(|b| {
            b.set_mode(mode);
            b.set_mode_title(title.into());
            b.set_mode_body(view::one_line(model::Kind::Text, body).into());
        });
        if let Some(w) = self.window.upgrade() {
            w.invoke_focus_composer();
        }
    }

    /// Back to a new message, with whatever draft the chat has.
    pub(super) fn leave_mode(&mut self) {
        self.writing = Default::default();
        self.linked.clear();
        self.bridge(|b| b.set_card_shape(0));
        self.offer(vec![]);
        self.set_mode(Compose::New, "", "");
        let (draft, mentions) = self.chat().map_or(Default::default(), |c| {
            (c.draft.clone(), c.draft_mentions.clone())
        });
        self.mentioned = mentions;
        if let Some(w) = self.window.upgrade() {
            w.invoke_set_composer(draft.into());
        }
    }
}

pub(super) fn color(rgb: u32) -> slint::Color {
    slint::Color::from_argb_encoded(0xff00_0000 | rgb)
}

/// The chats whose notification is out of date: they were unread and no longer are. A
/// reaction or a missed call leaves nothing unread, so those stay until the chat is opened.
pub(super) fn read_since(notified: &mut HashMap<String, bool>, chats: &[Chat]) -> Vec<String> {
    let mut read = vec![];
    notified.retain(|id, was_unread| {
        let unread = chats.iter().any(|c| c.id == *id && c.unread > 0);
        if *was_unread && !unread {
            read.push(id.clone());
            return false;
        }
        *was_unread |= unread;
        true
    });
    read
}

/// Side of the picture of a notification, and of the logo in its corner.
const FACE: u32 = 96;
const BADGE: u32 = 38;

fn badged(photo: Option<RgbaImage>) -> Option<RgbaImage> {
    let mut picture = match photo {
        Some(photo) => imageops::resize(&photo, FACE, FACE, imageops::FilterType::Triangle),
        None => nobody(),
    };
    let logo = image::load_from_memory(include_bytes!("../../assets/logo.png")).ok()?;
    let logo = imageops::resize(&logo, BADGE, BADGE, imageops::FilterType::Triangle);
    // Not quite in the corner: Windows cuts the picture round.
    let at = i64::from(FACE * 72 / 100 - BADGE / 2);
    imageops::overlay(&mut picture, &logo, at, at);
    Some(picture)
}

/// Head and shoulders, light on grey.
fn nobody() -> RgbaImage {
    let within = |x: u32, y: u32, cx: i64, cy: i64, r: i64| {
        (i64::from(x) - cx).pow(2) + (i64::from(y) - cy).pow(2) <= r * r
    };
    let middle = i64::from(FACE / 2);
    RgbaImage::from_fn(FACE, FACE, |x, y| {
        if !within(x, y, middle, middle, middle) {
            image::Rgba([0, 0, 0, 0])
        } else if within(x, y, middle, 36, 17) || within(x, y, middle, 92, 34) {
            image::Rgba([235, 238, 240, 255])
        } else {
            image::Rgba([135, 148, 156, 255])
        }
    })
}
