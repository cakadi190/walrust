//! What the backend reports, and showing it.
use super::connect::person_row;
use super::*;
use crate::say;
use std::time::{Duration, Instant};

/// How long updates are applied before the window gets its turn.
const TURN: Duration = Duration::from_millis(12);

impl State {
    /// Works for a moment at most, then lets the window draw and answer: while history
    /// arrives there is always something more to do.
    pub(super) fn drain(&mut self) {
        // Before looking, or one that arrives right now would wait for the next.
        self.queue.told.store(false, Ordering::Release);
        let began = Instant::now();
        while let Ok(update) = self.updates.try_recv() {
            self.apply(update);
            self.follow_link();
            if began.elapsed() > TURN {
                self.queue.told.store(true, Ordering::Release);
                let window = self.window.clone();
                slint::Timer::single_shot(Duration::from_millis(1), move || {
                    if let Some(w) = window.upgrade() {
                        w.global::<Bridge>().invoke_wake();
                    }
                });
                break;
            }
        }
    }

    pub(super) fn apply(&mut self, update: UiUpdate) {
        match update {
            UiUpdate::Connection(c) => {
                self.online = c == model::Connection::Online;
                self.logged_out = c == model::Connection::LoggedOut;
                if self.logged_out && std::mem::take(&mut self.hidden) {
                    self.show_window();
                }
                if c == model::Connection::Online {
                    // What could not be loaded before may work now.
                    let mut pictures = self.pictures.borrow_mut();
                    let mut stickers = self.stickers.borrow_mut();
                    let retry = !pictures.failed.is_empty() || !stickers.failed.is_empty();
                    pictures.failed.clear();
                    stickers.failed.clear();
                    drop(stickers);
                    drop(pictures);
                    if retry {
                        self.pictures_changed();
                    }
                }
                if self.logged_out {
                    media::forget_pasted();
                    self.recorder = None;
                    self.player = None;
                    self.show_playing();
                    self.close_pages();
                    self.bridge(|b| b.set_start_open(false));
                    self.shared.clear();
                    self.lock_known(false);
                    self.avatars.borrow_mut().clear();
                    self.bridge(|b| b.set_settings_open(false));
                    self.pictures.borrow_mut().clear();
                    self.stickers.borrow_mut().clear();
                    self.used_emoji.clear();
                    self.marks = Default::default();
                    self.presence.clear();
                    self.group_names.clear();
                    self.updates_seen.clear();
                    self.posting = Default::default();
                    self.close_story();
                    self.show_stories();
                    self.ringing.clear();
                    self.bridge(|b| {
                        b.set_story_files(0);
                        b.set_story_writing(false);
                        b.set_stickers(Default::default());
                        b.set_sticker_lines(Default::default());
                        b.set_wallpaper(Image::default());
                    });
                    // Deleted with everything else.
                    self.apply(UiUpdate::Ai(false));
                    (self.calls, self.favorites) = (vec![], vec![]);
                    self.show_calls();
                    self.info_members.clear();
                    self.show_members("");
                    self.starred_in = None;
                    self.me.clear();
                    self.bridge(|b| {
                        b.set_me_about("".into());
                        b.set_me_username("".into());
                    });
                    self.attachments.clear();
                    self.show_attachments();
                    self.close_viewer();
                    self.close_paper();
                    self.close_film();
                    self.notified.clear();
                    if let Some(toasts) = &self.toasts {
                        toasts.clear();
                    }
                    (self.messages, self.chats, self.results) = (vec![], vec![], vec![]);
                    self.current.clear();
                    self.typing.clear();
                    self.forward = None;
                    self.show_forward();
                    self.show_chats();
                    self.show_messages();
                }
                let c = match c {
                    model::Connection::Connecting => Connection::Connecting,
                    model::Connection::Online => Connection::Online,
                    model::Connection::Offline(why) => {
                        self.bridge(|b| b.set_trouble(begin::trouble(why).into()));
                        Connection::Offline
                    }
                    model::Connection::LoggedOut => Connection::LoggedOut,
                };
                self.bridge(|b| {
                    b.set_connection(c);
                    b.set_qr_expired(false);
                    b.set_qr_trouble("".into());
                    if c == Connection::LoggedOut {
                        b.set_current_id("".into());
                    } else {
                        b.set_has_qr(false);
                    }
                });
            }
            UiUpdate::PairingQr(code) => match qr_image(&code) {
                Ok(image) => {
                    self.bridge(|b| {
                        b.set_qr(image);
                        b.set_qr_expired(false);
                        b.set_qr_trouble("".into());
                        b.set_has_qr(true);
                    });
                    self.arrive();
                }
                Err(e) => self.error(&say!("Kode QR gagal dibuat: {e}", e)),
            },
            UiUpdate::PairingExpired => self.bridge(|b| b.set_qr_expired(true)),
            UiUpdate::NotStarted(why) => self.not_started(&why),
            UiUpdate::NoCode(why) => self.no_code(why),
            UiUpdate::LinkCode(code) => self.link_code(&code),
            UiUpdate::LinkCodeFailed(why) => self.link_code_failed(&why),
            UiUpdate::Linked => self.linked(),
            UiUpdate::History(part) => self.history_told(part),
            UiUpdate::Chats(mut chats) => {
                // What is being written here is newer than what was stored when asked.
                if let Some(open) = self.chat()
                    && let Some(c) = chats.iter_mut().find(|c| c.id == open.id)
                {
                    c.draft = open.draft.clone();
                }
                self.chats = chats;
                self.remove_read_notifications();
                self.show_chats();
                self.show_current();
                self.show_info_marks();
                self.show_peek_mark();
                self.show_pinned();
                self.mark_seen();
                let listed = |id: &String| self.chats.iter().any(|c| c.id == *id);
                if let Some(id) = self.to_open.take().filter(listed) {
                    self.open(&id, None);
                    self.write_link_text();
                }
                self.chats_there();
            }
            UiUpdate::ChatMoved { from, to } => {
                if self.current == from {
                    self.current = to.clone();
                    self.messages.clear();
                    self.bridge(|b| b.set_current_id(to.as_str().into()));
                    self.send(Command::LoadMessages {
                        chat: to,
                        before: None,
                    });
                }
                self.send(Command::LoadChats);
            }
            UiUpdate::Typing { chat, names } => {
                if names.is_empty() {
                    self.typing.remove(&chat);
                } else {
                    self.typing.insert(chat, names);
                }
                self.show_chats();
                self.show_subtitle();
            }
            UiUpdate::Members { chat, members } => {
                self.offer_members(&chat, &members);
                let people = members.iter().filter(|m| m.address != model::EVERYONE);
                let mut names: Vec<_> = people.map(|m| m.name.as_str()).collect();
                if !names.is_empty() {
                    // The line has no room for more anyway.
                    names.sort_by_cached_key(|n| crate::store::by_name(n));
                    names.truncate(40);
                    self.group_names.insert(chat.clone(), names.join(", "));
                    self.show_subtitle();
                }
                if chat == self.current {
                    self.members = Some(members);
                    let (text, cursor) = self.writing.clone();
                    self.offer_mentions(&text, cursor);
                }
            }
            UiUpdate::Messages {
                chat,
                before,
                focus,
                since,
                messages,
            } if chat == self.current => {
                self.add_messages(before, focus, since, messages);
            }
            UiUpdate::SearchResults {
                chat: None,
                query,
                messages,
            } if query == self.query => {
                self.results = messages;
                self.show_chats();
            }
            UiUpdate::SearchResults {
                chat: Some(chat),
                query,
                messages,
            } if chat == self.current && self.find.as_ref() == Some(&query) => {
                self.found = messages;
                self.found_at = 0;
                self.show_find();
            }
            // Answers to a chat or search the user has already left.
            UiUpdate::Messages { .. } | UiUpdate::SearchResults { .. } => {}
            UiUpdate::Peeked {
                chat,
                before,
                messages,
            } => self.peeked(&chat, before, messages),
            UiUpdate::Rested(turn) => self.rested(turn),
            UiUpdate::Alone(visit) if visit == self.visits && !self.focused => self.rest(),
            UiUpdate::Alone(_) => {}
            UiUpdate::ChatsChanged(chats) => {
                self.refresh_peek(&chats);
                self.send(Command::LoadChats);
                if self.filter == view::Filter::Starred {
                    self.send(Command::LoadStarred {
                        chat: self.starred_in.clone(),
                    });
                }
                if chats.iter().any(|c| c == model::STATUS) {
                    self.send(Command::LoadStatuses);
                }
                // Also when the name of somebody who wrote here changed.
                let concerns = |c: &String| {
                    *c == self.current || self.messages.iter().any(|m| m.key.sender == *c)
                };
                if chats.iter().any(concerns) {
                    self.reload();
                }
            }
            UiUpdate::Film => {
                let picture = self.frames.take();
                // One may still be on its way after the film was closed.
                if let (Some(picture), Some(_)) = (picture, &self.film) {
                    self.bridge(|b| b.set_viewer_image(to_image(&picture)));
                }
            }
            UiUpdate::Play { row, path } if self.is_story(row) => self.start_film(&path),
            UiUpdate::Play { row, path } if self.is_watching(row) => self.film_here(&path),
            UiUpdate::Play { row, path } if self.is_reading(row) => self.paper_here(row, &path),
            UiUpdate::Paper { row, told } => {
                if self.is_watching(row) {
                    self.film_failed();
                } else if self.is_reading(row) {
                    self.paper_told(told);
                }
            }
            UiUpdate::Play { row, path } => {
                let message = self.messages.iter().find(|m| m.cursor.row == row);
                // Those in the panel are of no message here. Only speech is played faster.
                let sticker = message.is_none_or(|m| m.kind == model::Kind::Sticker);
                let shown = message.is_some() || self.has_sticker(row);
                let speed = if sticker { 1. } else { self.speed };
                // Closed before its file was here: a video is not to be heard only.
                let heard = message
                    .is_none_or(|m| matches!(m.kind, model::Kind::Audio | model::Kind::Sticker));
                if shown && heard && self.recorder.is_none() {
                    // The one before must be silent first.
                    self.player = None;
                    match Player::play(&path, speed) {
                        Ok(player) => {
                            let clock = player.clock().filter(|_| sticker);
                            let heard = clock.map(|c| (row as i32, c));
                            self.stickers.borrow_mut().hear(heard);
                            self.player = Some((row, player));
                        }
                        Err(e) => self.error(&say!("Suara tidak bisa diputar: {e}", e)),
                    }
                    self.show_playing();
                }
            }
            UiUpdate::Info(info) => self.info_loaded(info),
            UiUpdate::Requests { chat, people } => self.requests_loaded(&chat, &people),
            UiUpdate::Blocked { id, blocked } => self.blocked(&id, blocked),
            UiUpdate::Tick => {
                self.look_ready();
                self.lock_if_unused();
            }
            UiUpdate::Lock(set) => self.lock_known(set),
            UiUpdate::Unlocked(right) => self.unlocked(right),
            UiUpdate::LockRefused { wrong, why } => self.lock_refused(wrong, &why),
            UiUpdate::ContactSaved => self.contact_saved(),
            UiUpdate::Invite(link) => {
                if let Some(w) = self.window.upgrade() {
                    w.invoke_copy(link.into());
                }
                self.error("Link undangan disalin. Siapa pun yang punya link bisa bergabung.");
            }
            UiUpdate::Shared(messages) => self.shared_loaded(messages),
            UiUpdate::Profile { about, username } => self.bridge(|b| {
                if let Some(about) = about {
                    b.set_me_about(about.into());
                }
                if let Some(username) = username {
                    b.set_me_username(username.into());
                }
            }),
            UiUpdate::Devices(found) => self.show_devices(found),
            UiUpdate::LeaveMini => self.leave_mini(),
            UiUpdate::CloseMini => self.dismiss_mini(),
            UiUpdate::Moved(seen) => self.moved(seen),
            UiUpdate::Arrive => self.arrive(),
            UiUpdate::Beside { at, photos } => self.beside_loaded(at, photos),
            UiUpdate::Privacy {
                about,
                items,
                blocked,
            } => {
                self.privacy = items.iter().map(|i| i.0).collect();
                let rows = items.into_iter().map(|(item, who)| ui::PrivacyRow {
                    title: view::privacy_title(item).into(),
                    audience: who as i32,
                });
                let rows: Vec<_> = rows.collect();
                let blocked = blocked.into_iter().map(person_row);
                let blocked: Vec<_> = blocked.collect();
                self.bridge(|b| {
                    b.set_me_about(about.into());
                    b.set_privacy(ModelRc::new(VecModel::from(rows)));
                    b.set_blocked(ModelRc::new(VecModel::from(blocked)));
                });
            }
            UiUpdate::People(people) if self.picking.is_some() => {
                self.finding = self.finding.saturating_sub(1);
                let calls = |p: &Picking| matches!(p.purpose, Purpose::CallMore(_));
                let calls = self.picking.as_ref().is_some_and(calls);
                let mut people = people;
                if calls {
                    people.retain(|m| !self.is_in_call(&m.address));
                }
                // Those asked for before a group was chosen from can still come.
                if let Some(p) = self
                    .picking
                    .as_mut()
                    .filter(|p| p.purpose.group().is_none())
                {
                    p.found = people;
                    self.show_picking();
                }
            }
            UiUpdate::People(people) => {
                self.finding = self.finding.saturating_sub(1);
                let rows = people.iter().cloned().map(person_row);
                let rows: Vec<_> = rows.collect();
                self.bridge(|b| b.set_people(ModelRc::new(VecModel::from(rows))));
                self.people = people;
                self.start_if_found();
            }
            UiUpdate::Started(id) => {
                self.bridge(|b| b.set_start_open(false));
                match std::mem::take(&mut self.start_for) {
                    1 => self.with_permission(super::more::Ask::Call(id, false)),
                    2 => self.send(Command::Favorite { chat: id, on: true }),
                    _ => self.to_open = Some(id),
                }
                self.send(Command::LoadChats);
            }
            UiUpdate::Starred {
                chat,
                messages,
                elsewhere,
            } => {
                let shown = self.filter == view::Filter::Starred && self.query.is_empty();
                if shown && chat == self.starred_in {
                    self.results = messages;
                    self.bridge(|b| b.set_stars_elsewhere(elsewhere as i32));
                    self.show_chats();
                }
            }
            UiUpdate::Calls {
                calls,
                favorites,
                missed,
            } => {
                (self.calls, self.favorites) = (calls, favorites);
                self.bridge(|b| b.set_missed_calls(missed as i32));
                self.show_calls();
                self.show_info_marks();
            }
            UiUpdate::CallsChanged => self.send(match self.filter {
                view::Filter::Calls => Command::CallsSeen,
                _ => Command::LoadCalls,
            }),
            UiUpdate::Map(map) => self.map_loaded(map.as_ref()),
            UiUpdate::Spots(spots) => self.spots_found(spots),
            UiUpdate::Preview(file, picture) => self.preview_loaded(file, &picture),
            UiUpdate::Settings(settings) => {
                self.settings = settings;
                self.follow_settings();
                self.follow_ring();
                // Without the icon there would be no way to the window.
                if !settings.tray && std::mem::take(&mut self.hidden) {
                    self.show_window();
                }
            }
            UiUpdate::Me { id, name } => {
                self.me = id.clone();
                self.bridge(|b| {
                    let number = view::number(&id);
                    b.set_me_initials(view::initials(&name).into());
                    b.set_me_tint(view::tint(&id));
                    b.set_me_name(name.into());
                    b.set_me_number(number.into());
                    b.set_me_id(id.into());
                });
                self.show_accounts();
            }
            UiUpdate::Avatar { id, picture } => {
                if id == self.me {
                    self.bridge(|b| b.set_me_photo(Image::default()));
                    self.load_me();
                    // Its photo is in the menu of the accounts too.
                    self.show_accounts();
                }
                self.faces.retain(|(of, _)| *of != id);
                self.avatars.borrow_mut().add(id, picture.as_ref());
                self.bridge(|b| b.set_avatar_version(b.get_avatar_version().wrapping_add(1)));
            }
            UiUpdate::AvatarFull { id, picture } => {
                if let Some(p) = picture.as_ref().filter(|_| id == self.me) {
                    self.bridge(|b| b.set_me_photo(round_image(p)));
                }
                if let Some(p) = picture.as_ref().filter(|_| id == self.info_id()) {
                    self.bridge(|b| b.set_info_photo(round_image(p)));
                }
                if self.viewing_avatar.as_ref() == Some(&id) {
                    self.bridge(|b| {
                        b.set_viewer_loading(false);
                        if let Some(p) = &picture {
                            b.set_viewer_image(to_image(p));
                        }
                    });
                    if picture.is_none() {
                        self.error("Foto profil ukuran penuh tidak bisa dimuat.");
                    }
                }
                if let Some(p) = picture {
                    self.keep_face(id, p);
                }
            }
            UiUpdate::Picture(p) if p.full => {
                if self.pictures.borrow_mut().sharpen(p.row as i32) {
                    self.pictures_changed();
                }
                if self.viewing == Some(p.row) {
                    self.bridge(|b| {
                        b.set_viewer_loading(false);
                        // The larger one asked for when zooming can be there already.
                        if p.width >= b.get_viewer_image().size().width {
                            b.set_viewer_image(to_image(&p));
                        }
                    });
                }
            }
            UiUpdate::Picture(p) => {
                self.pictures.borrow_mut().add(p);
                self.pictures_changed();
            }
            UiUpdate::PictureFailed(row) => {
                if self.viewing == Some(row) {
                    self.bridge(|b| b.set_viewer_loading(false));
                }
                self.pictures.borrow_mut().fail(row as i32);
                self.stickers.borrow_mut().fail(row as i32);
                self.pictures_changed();
            }
            UiUpdate::Busy { row, busy } => {
                let changed = if busy {
                    self.marks.busy.insert(row)
                } else {
                    self.marks.busy.remove(&row)
                };
                if changed {
                    self.show_messages();
                }
            }
            UiUpdate::Arrived {
                chat_name,
                is_group,
                message,
            } => self.arrived(&chat_name, is_group, &message),
            UiUpdate::Show(chat) if chat.as_deref() == Some(model::STATUS) => {
                self.show_window();
                self.take_back(model::STATUS);
                self.bridge(|b| b.invoke_wake());
                if !self.guard.locked {
                    self.choose_filter(6);
                }
            }
            UiUpdate::Tapped { chat, call, tap } => self.tapped(chat, call, tap),
            UiUpdate::Link(link) => self.take_link(&link),
            UiUpdate::Show(chat) => {
                self.show_window();
                let chat = chat.filter(|_| !self.guard.locked);
                if let Some(chat) = chat.filter(|id| self.chats.iter().any(|c| c.id == *id)) {
                    self.open(&chat, None);
                }
            }
            UiUpdate::Picked { chat, files, shown } => {
                if chat == self.current {
                    self.picked(files, shown);
                }
            }
            UiUpdate::Presence {
                chat,
                online,
                last_seen,
            } => {
                self.presence.insert(chat, (online, last_seen));
                self.show_subtitle();
            }
            UiUpdate::Statuses(updates) => self.stories_changed(updates),
            UiUpdate::StatusAudience(told) => {
                self.bridge(|b| b.set_story_audience(told.into()));
            }
            UiUpdate::Viewers { row, people } => self.show_viewers(row, people),
            UiUpdate::Reactions { row, people } => self.show_reactions(row, &people),
            UiUpdate::Pack { row, pack } => self.pack_found(row, pack),
            UiUpdate::StatusFiles(files) => self.add_story_files(files),
            UiUpdate::StatusPreview(file, picture) => self.show_preview(&file, picture.as_ref()),
            UiUpdate::Notice {
                chat,
                title,
                body,
                discreet,
            } => {
                let body = if self.settings.preview {
                    body
                } else {
                    discreet
                };
                self.notice(&chat, &title, &body);
            }
            UiUpdate::Ringing {
                call,
                chat,
                name,
                what,
                can_answer,
                video,
            } => self.ring(call, chat, &name, &what, can_answer, video),
            UiUpdate::Faces(faces) => self.call_faces = faces,
            UiUpdate::Seen => self.show_faces(),
            UiUpdate::Speaking(who) => self.speaking(who),
            UiUpdate::CallLink(url) => self.call_link_made(url),
            UiUpdate::SecurityCode { id, codes } => self.show_code(&id, &codes),
            UiUpdate::LinkedCall(link) => self.ask_to_join(link),
            UiUpdate::Screens(found) => self.show_screens(found),
            UiUpdate::Call(call) => self.call_changed(call),
            UiUpdate::RingingOver(call) => self.stop_ringing(&call),
            UiUpdate::Stickers {
                saved,
                used,
                received,
            } => self.show_stickers(saved, used, received),
            UiUpdate::Sticker { row, side, moving } => {
                self.stickers.borrow_mut().add(row as i32, side, moving);
                self.pictures_changed();
            }
            UiUpdate::Camera(seen) => self.show_camera(seen.as_ref()),
            UiUpdate::ForSticker(file, sound) => self.picked_for_maker(file, sound),
            UiUpdate::StickerTried(moving) => self.sticker_tried(moving),
            UiUpdate::StickerMade(worked) => self.sticker_made(worked),
            UiUpdate::Update(update) => self.update_told(update),
            UiUpdate::Emoji(used) => self.used_emoji = used,
            UiUpdate::EmojiFont(font, picked) => self.emoji_font_there(font, picked),
            UiUpdate::Found(Some((place, within))) => self.go_to(place, "", Some(within)),
            UiUpdate::Found(None) => self.bridge(|b| b.set_place_state(3)),
            UiUpdate::Community {
                id,
                name,
                about,
                groups,
            } => self.show_community(&id, &name, &about, &groups),
            UiUpdate::Wallpaper(p) => {
                self.bridge(|b| b.set_wallpaper(to_image(&p)));
                if std::mem::take(&mut self.new_wallpaper) {
                    self.use_settings(model::Settings {
                        wallpaper: 5,
                        ..self.settings
                    });
                }
            }
            UiUpdate::Ai(ready) => {
                self.ai_ready = ready;
                self.bridge(|b| b.set_ai_ready(ready));
            }
            UiUpdate::Answer { row, text } => {
                // Asked in a chat that was left since: nothing waits for it.
                if let Some(answer) = self.marks.answers.get_mut(&row) {
                    match text {
                        Some(text) => *answer = Some(text),
                        None => {
                            self.marks.answers.remove(&row);
                        }
                    }
                    self.show_messages();
                }
            }
            UiUpdate::Digest { chat, text } if chat == self.current => self.bridge(|b| {
                b.set_digesting(false);
                b.set_digest_text(text.unwrap_or_default().into());
            }),
            UiUpdate::Digest { .. } => {}
            UiUpdate::Card(card) => self.show_card(card),
            UiUpdate::Error(e) => {
                // The file of the status may be what is missing.
                self.film_missing();
                // Or the link of a call.
                self.bridge(|b| {
                    if b.get_link_sheet() == 2 {
                        b.set_link_sheet(1);
                    }
                });
                self.error(&e);
            }
        }
    }

    /// Asks for everything on screen again: older messages change too, for example when
    /// someone reacts to one.
    pub(super) fn reload(&mut self) {
        let chat = self.current.clone();
        if std::mem::take(&mut self.complete) {
            // More history can have arrived since.
            self.older_blocked = false;
        }
        self.send(match self.messages.first() {
            Some(first) if self.messages.len() >= crate::store::PAGE as usize => Command::Reload {
                chat,
                from: first.cursor,
            },
            _ => Command::LoadMessages { chat, before: None },
        });
    }

    pub(super) fn add_messages(
        &mut self,
        before: Option<Cursor>,
        focus: Option<Cursor>,
        since: Option<Cursor>,
        page: Vec<Message>,
    ) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let end = self.scroll_to_end || window.get_at_bottom();
        let more = page.len() >= crate::store::PAGE as usize;
        let mut unseen = false;
        if before.is_some() {
            self.older_blocked = !more;
            self.complete = !more;
            self.marks.from_start = !more && !view::is_channel(&self.current);
            let mut page = page;
            page.append(&mut self.messages);
            self.messages = page;
        } else if focus.is_some() || self.messages.is_empty() {
            self.older_blocked = !more;
            self.complete = !more;
            self.marks.from_start = !more && !view::is_channel(&self.current);
            self.messages = page;
        } else {
            let last = self.messages.last().map(|m| m.cursor);
            merge_newest(&mut self.messages, since, page);
            // Nobody looks: mark where what is new begins, and stay there.
            if !self.focused {
                let new = self.messages.iter();
                let new = new.filter(|m| !m.key.from_me() && last.is_some_and(|l| m.cursor > l));
                let new: Vec<_> = new.map(|m| m.cursor).collect();
                if let Some(&first) = new.first() {
                    match &mut self.marks.unread {
                        Some((_, count)) => *count += new.len() as u32,
                        None => {
                            self.marks.unread = Some((first, new.len() as u32));
                            unseen = end;
                        }
                    }
                }
            }
            if !end {
                let new = self.messages.iter().rev();
                let new = new.take_while(|m| last.is_some_and(|l| m.cursor > l));
                let mut new: Vec<_> = new.filter(|m| m.tags_me).map(|m| m.cursor).collect();
                new.reverse();
                self.tags.extend(new);
                self.show_tags();
            }
        }
        let fresh = std::mem::take(&mut self.opened_unread);
        if fresh > 0 && before.is_none() {
            let others = self.messages.iter().rev().filter(|m| !m.key.from_me());
            let first = others.take(fresh as usize).last();
            self.marks.unread = first.map(|m| (m.cursor, fresh));
        }
        self.show_messages();
        let mark = self.marks.unread.filter(|_| fresh > 0 || unseen);
        let focus_is_match = focus.is_some();
        if let Some(focus) = focus.or(mark.map(|m| m.0)) {
            let shows =
                |r: &Range<usize>| self.messages[r.clone()].iter().any(|m| m.cursor == focus);
            let is_target = |r: &Option<Range<usize>>| r.as_ref().is_some_and(shows);
            if let Some(row) = self.index.iter().position(is_target) {
                // A few rows of context above a match; what is new starts with its mark.
                let above = if focus_is_match { 3 } else { 1 };
                window.invoke_scroll_to_top(row.saturating_sub(above) as i32);
                self.scroll_to_end = false;
            }
        } else if before.is_none() && end {
            self.scroll_to_end = false;
            window.invoke_scroll_to_end();
        }
    }

    /// The open chat can be renamed or deleted from the phone.
    pub(super) fn show_current(&mut self) {
        if self.current.is_empty() {
            return;
        }
        // Locked on the phone while it was open here.
        if self.is_hidden(&self.current) {
            return self.close_chat();
        }
        match self.chat() {
            Some(chat) => {
                let (name, initials) = (chat.name.clone(), view::chat_face(chat));
                let (parent, quiet) = (chat.parent.clone(), chat.quiet);
                self.bridge(|b| {
                    b.set_silent(quiet);
                    b.set_current_name(name.into());
                    b.set_current_initials(initials.into());
                    b.set_current_community(parent.into());
                });
            }
            None => self.close_chat(),
        }
    }

    pub(super) fn show_chats(&self) {
        let now = chrono::Local::now();
        let mut chats = view::chat_rows(&self.chats, &self.typing, &self.query, self.filter, &now);
        // Search results stay flat, and so do the lists that are not for reading along.
        use view::Filter::{All, Communities, Groups, Unread};
        if self.filter == Communities
            || (self.query.is_empty() && matches!(self.filter, All | Unread | Groups))
        {
            let open = &self.open_communities;
            chats = view::nest(&self.chats, chats, open, &self.typing, &now);
        }
        let results = view::result_rows(&self.results, &self.chats, &now);
        let waiting = |c: &&Chat| (c.unread > 0 || c.marked) && !c.archived && !view::is_apart(c);
        let groups = self.chats.iter().filter(|c| waiting(c) && c.is_group);
        let groups = groups.count() as i32;
        let archived = |c: &&Chat| c.unread > 0 && c.archived && !view::is_apart(c);
        let archived = self.chats.iter().filter(archived).count() as i32;
        let waiting = self.chats.iter().filter(waiting).count();
        let locked = self.chats.iter().filter(|c| c.locked).count() as i32;
        let new = |c: &&Chat| c.locked && (c.unread > 0 || c.marked);
        let unread_locked = self.chats.iter().filter(new).count() as i32;
        self.bridge(|b| {
            let community = b.get_community_id();
            let ours = view::branch_rows(&self.chats, &self.typing, &community, &now);
            replace(b.get_community_chats(), ours, |m| b.set_community_chats(m));
            // One that was just joined moves up.
            let others = b.get_community_groups();
            let others: Vec<_> = others
                .iter()
                .filter(|g| self.chats.iter().all(|c| c.id != g.id.as_str()))
                .collect();
            replace(b.get_community_groups(), others, |m| {
                b.set_community_groups(m)
            });
            b.set_unread_groups(groups);
            b.set_unread_archived(archived);
            b.set_locked_chats(locked);
            b.set_unread_locked(unread_locked);
            b.set_unread_chats(waiting as i32);
            // As tall as `ChatItem`: beside messages that were found, the list takes only
            // the room it needs.
            let tall = |c: &ui::ChatRow| if c.parent.is_empty() { 76. } else { 92. };
            b.set_chats_height(chats.iter().map(tall).sum());
            replace(b.get_chats(), chats, |m| b.set_chats(m));
            replace(b.get_results(), results, |m| b.set_results(m));
        });
        if let Some(tray) = self.tray.as_ref().and_then(|t| t.upgrade()) {
            tray.set_unread(waiting as i32);
        }
    }

    pub(super) fn show_messages(&mut self) {
        let group = self.chat().is_some_and(|c| c.is_group);
        let now = chrono::Local::now();
        let (mut rows, index) = view::message_rows(&self.messages, group, &self.marks, &now);
        self.index = index;
        let mut stickers = self.stickers.borrow_mut();
        for m in &self.messages {
            if let Some(media) = &m.media {
                stickers.name(m.cursor.row as i32, &media.hash);
            }
        }
        drop(stickers);
        self.bridge(|b| {
            keep_lists(&b.get_rows(), &mut rows);
            replace(b.get_rows(), rows, |m| b.set_rows(m));
        });
        if self.votes_of.is_some() {
            self.show_votes();
        }
        self.load_reactions();
    }

    /// Whether the panel lists this one.
    fn has_sticker(&self, row: i64) -> bool {
        self.shelf.has(row)
    }
}

/// Two lists are never equal to Slint, whatever they hold. A row whose list says the same as
/// before gets the old one back, so that it is not drawn again with every change in the chat.
pub(super) fn keep_lists(old: &ModelRc<ui::MessageRow>, rows: &mut [ui::MessageRow]) {
    let lists = |r: &ui::MessageRow| r.album.row_count() + r.poll_options.row_count() > 0;
    if !rows.iter().any(lists) {
        return;
    }
    let before: HashMap<i32, ui::MessageRow> =
        old.iter().filter(lists).map(|r| (r.media_id, r)).collect();
    for row in rows.iter_mut().filter(|r| lists(r)) {
        let Some(old) = before.get(&row.media_id) else {
            continue;
        };
        if old.album.iter().eq(row.album.iter()) {
            row.album = old.album.clone();
        }
        let told = |p: ui::PollRow| (p.name, p.votes, p.mine, p.part, p.lines);
        let same = |(a, b): (ui::PollRow, ui::PollRow)| {
            a.voters.iter().eq(b.voters.iter()) && told(a) == told(b)
        };
        let (options, new) = (&old.poll_options, &row.poll_options);
        if options.row_count() == new.row_count() && options.iter().zip(new.iter()).all(same) {
            row.poll_options = old.poll_options.clone();
        }
    }
}

/// Changes only the rows that differ: a list keeps its scroll position when rows are
/// inserted above the view, but not when the whole model is replaced.
pub(super) fn replace<T: Clone + PartialEq + 'static>(
    model: ModelRc<T>,
    rows: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    let Some(old) = model.as_any().downcast_ref::<VecModel<T>>() else {
        return set(ModelRc::new(VecModel::from(rows)));
    };
    let shorter = old.row_count().min(rows.len());
    let same = |i: usize, j: usize| old.row_data(i).as_ref() == Some(&rows[j]);
    let head = (0..shorter).take_while(|&i| same(i, i)).count();
    let (old_len, new_len) = (old.row_count(), rows.len());
    let tail = (1..=shorter - head)
        .take_while(|&k| same(old_len - k, new_len - k))
        .count();
    let (removed, added) = (old_len - head - tail, new_len - head - tail);
    let changed = removed.min(added);
    // Changed rows sit next to the kept tail, so rows added on top go in above them.
    for _ in changed..removed {
        old.remove(head);
    }
    for (i, row) in rows[head..head + added - changed].iter().enumerate() {
        old.insert(head + i, row.clone());
    }
    for (i, row) in rows
        .into_iter()
        .enumerate()
        .take(head + added)
        .skip(head + added - changed)
    {
        old.set_row_data(i, row);
    }
}

/// Replaces the newest part of `messages` with a fresh `page`, keeping older pages.
/// The page covers everything from `since`, or else from its own first message.
pub(super) fn merge_newest(messages: &mut Vec<Message>, since: Option<Cursor>, page: Vec<Message>) {
    let whole = page.len() < crate::store::MOST as usize;
    let first = page.first().map(|m| m.cursor);
    let Some(first) = since.filter(|_| whole).or(first) else {
        // The chat was cleared.
        messages.clear();
        return;
    };
    messages.retain(|m| m.cursor < first);
    messages.extend(page);
}

/// One pixel for each square. A screen has neither dirt nor tears, so the squares are as few,
/// and as large, as they can be.
pub(super) fn qr_image(code: &str) -> Result<Image, qrcode::types::QrError> {
    let qr = qrcode::QrCode::with_error_correction_level(code, qrcode::EcLevel::L)?;
    let width = qr.width() as u32;
    let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(width, width);
    for (pixel, color) in pixels.make_mut_slice().iter_mut().zip(qr.to_colors()) {
        *pixel = color.select(Rgb8Pixel::new(0, 0, 0), Rgb8Pixel::new(255, 255, 255));
    }
    Ok(Image::from_rgb8(pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_always_ends_with_the_new_rows() {
        let cases: [(&[i32], &[i32]); 9] = [
            (&[], &[1, 2]),
            (&[1, 2], &[]),
            (&[3, 4], &[1, 2, 3, 4]),
            (&[1, 2], &[1, 2, 3]),
            (&[9, 3, 4], &[1, 2, 8, 3, 4]),
            (&[1, 2, 3, 4], &[1, 4]),
            (&[1, 1, 1], &[1, 1]),
            (&[1, 2, 3], &[4, 5]),
            (&[1, 2], &[1, 2]),
        ];
        for (old, new) in cases {
            let model = ModelRc::new(VecModel::from(old.to_vec()));
            replace(model.clone(), new.to_vec(), |_| {
                panic!("model should be reused")
            });
            assert_eq!(model.iter().collect::<Vec<_>>(), new, "{old:?} -> {new:?}");
        }
    }

    #[test]
    fn only_what_was_read_takes_its_notification_back() {
        let chat = |unread| Chat {
            id: "a".into(),
            unread,
            ..Default::default()
        };
        let mut told = HashMap::from([("a".to_string(), false)]);
        // A reaction: nothing was ever unread.
        assert!(actions::read_since(&mut told, &[chat(0)]).is_empty());
        assert!(actions::read_since(&mut told, &[chat(2)]).is_empty());
        assert_eq!(actions::read_since(&mut told, &[chat(0)]), ["a"]);
        assert!(told.is_empty());
    }

    #[test]
    fn a_notification_about_something_locked_says_neither_who_nor_what() {
        let told = |locked| actions::may_tell(locked, "Rani", "rahasia");
        assert_eq!(told((false, false)), ("Rani", "rahasia"));
        for locked in [(true, false), (false, true), (true, true)] {
            let (title, body) = told(locked);
            assert!(
                title == "Walrust" && !body.contains("rahasia"),
                "{locked:?}"
            );
        }
    }

    #[test]
    fn a_reload_replaces_what_it_covers_and_keeps_older_pages() {
        let message = |row: i64, body: &str| Message {
            cursor: Cursor {
                timestamp: row,
                row,
            },
            key: MessageKey {
                chat: "a".into(),
                sender: String::new(),
                id: row.to_string(),
            },
            sender_name: String::new(),
            stranger: false,
            tags_me: false,
            address: String::new(),
            kind: model::Kind::Text,
            media: None,
            body: body.into(),
            mentions: vec![],
            quote: None,
            status: model::Status::Sent,
            forwarded: false,
            edited: false,
            revoked: false,
            starred: false,
            poll: None,
            place: None,
            link: None,
            paper: None,
            reactions: vec![],
        };
        let mut shown: Vec<_> = (1..=5).map(|i| message(i, "lama")).collect();
        let since = shown[1].cursor;
        // Number 2, where the reload began, was deleted meanwhile.
        let page = vec![message(3, "baru"), message(4, "baru"), message(5, "baru")];
        merge_newest(&mut shown, Some(since), page);
        let rows: Vec<_> = shown.iter().map(|m| (m.cursor.row, &*m.body)).collect();
        assert_eq!(rows, [(1, "lama"), (3, "baru"), (4, "baru"), (5, "baru")]);
    }
}
