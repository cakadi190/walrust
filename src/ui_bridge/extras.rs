//! Newer versions, places, communities, votes and the fonts.
use super::*;
use crate::lang::t;
use crate::model::{Branch, Update};
use crate::say;
use slint::{Timer, TimerMode};
use std::time::Duration;

/// Fonts that most Linux desktops have. One that is missing looks like the default.
#[cfg(target_os = "linux")]
pub(super) const FONTS: [&str; 9] = [
    "Noto Sans",
    "DejaVu Sans",
    "Ubuntu",
    "Cantarell",
    "Liberation Sans",
    "DejaVu Serif",
    "Liberation Serif",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
];

/// Fonts that come with Windows. The first is that of Windows itself.
#[cfg(windows)]
pub(super) const FONTS: [&str; 9] = [
    "Segoe UI",
    "Segoe UI Variable Text",
    "Calibri",
    "Verdana",
    "Georgia",
    "Trebuchet MS",
    "Comic Sans MS",
    "Bahnschrift",
    "Consolas",
];

impl State {
    /// `asked` by the user, who then wants to know the outcome in any case.
    pub(super) fn look_for_update(&mut self, asked: bool) {
        self.update_asked = asked;
        // Neither while one is installed nor after that.
        let busy = |b: &Bridge| matches!(b.get_update_state(), 1 | 4 | 5);
        if self
            .window
            .upgrade()
            .is_none_or(|w| busy(&w.global::<Bridge>()))
        {
            return;
        }
        if asked {
            self.bridge(|b| b.set_update_state(1));
        }
        self.send(Command::LookForUpdate);
    }

    pub(super) fn update_told(&mut self, update: Update) {
        let asked = std::mem::take(&mut self.update_asked);
        self.bridge(|b| match update {
            Update::Newest => b.set_update_state(if asked { 2 } else { 0 }),
            Update::Found(release) => {
                // Whoever asked reads the answer where they asked. The demo has no accounts,
                // and nothing to update.
                if !asked && crate::accounts::root().is_some() {
                    b.set_update_popup(true);
                }
                b.set_update_version(release.version.as_str().into());
                b.set_update_notes(super::actions::drawn(crate::changelog::notes(
                    &release.notes,
                )));
                b.set_update_state(3);
                self.release.replace(Some(release));
            }
            Update::Installed => b.set_update_state(5),
            // Without internet at the daily look there is nothing to tell.
            Update::Failed(problem) => {
                let installing = b.get_update_state() == 4;
                if asked || installing {
                    b.set_update_problem(problem.into());
                    b.set_update_state(6);
                }
            }
        });
    }

    pub(super) fn install_update(&self) {
        if let Some(release) = self.release.borrow().clone() {
            self.bridge(|b| b.set_update_state(4));
            self.send(Command::InstallUpdate(release));
        }
    }

    pub(super) fn open_camera(&mut self) {
        self.bridge(|b| {
            b.set_camera_state(0);
            b.set_camera_open(true);
        });
        let queue = self.queue.clone();
        let show = move |seen| queue.send(UiUpdate::Camera(seen));
        self.camera = Some(crate::camera::Camera::open(self.settings.webcam, show));
    }

    pub(super) fn close_camera(&mut self) {
        self.camera = None;
        self.bridge(|b| {
            b.set_camera_open(false);
            b.set_camera_image(Image::default());
        });
        self.focus_back();
    }

    pub(super) fn show_camera(&self, seen: Option<&model::Picture>) {
        // One may still be on its way after the page was closed.
        if self.camera.is_some() {
            self.bridge(|b| {
                if let Some(picture) = seen {
                    b.set_camera_image(pictures::to_image(picture));
                }
                b.set_camera_state(if seen.is_some() { 1 } else { 2 });
            });
        }
    }

    pub(super) fn take_photo(&mut self) {
        let Some(photo) = self.camera.as_ref().and_then(|c| c.take()) else {
            return;
        };
        self.close_camera();
        match media::keep_shot(&photo) {
            Some(file) => self.picked(vec![file], true),
            None => self.error("Foto tidak bisa disimpan."),
        }
    }

    /// In the place of the chat list.
    pub(super) fn open_community(&mut self, id: &str) {
        if self.load_community(id) {
            self.bridge(|b| {
                b.set_info_open(false);
                b.set_community_sheet(false);
                b.set_community_open(true);
            });
        }
    }

    /// Over the open chat.
    pub(super) fn open_community_sheet(&mut self, id: &str) {
        if self.load_community(id) {
            self.bridge(|b| {
                b.set_info_open(false);
                b.set_emoji_open(false);
                b.set_community_sheet(true);
            });
        }
    }

    fn load_community(&mut self, id: &str) -> bool {
        let Some(chat) = self.chats.iter().find(|c| c.id == id) else {
            return false;
        };
        self.bridge(|b| {
            if b.get_community_id() == id {
                return;
            }
            b.set_community_id(id.into());
            b.set_community_name(chat.name.as_str().into());
            b.set_community_initials(view::COMMUNITY.into());
            b.set_community_tint(view::tint(id));
            b.set_community_about("".into());
            b.set_community_groups(Default::default());
            b.set_community_loading(true);
        });
        self.show_chats();
        self.send(Command::LoadCommunity { id: id.into() });
        true
    }

    pub(super) fn show_community(&self, id: &str, name: &str, about: &str, groups: &[Branch]) {
        self.bridge(|b| {
            if b.get_community_id() != id {
                return;
            }
            // Those we are in are listed with their messages.
            let others = groups.iter().filter(|g| !g.joined);
            let rows = others.map(|g| ui::BranchRow {
                id: g.id.as_str().into(),
                name: match g.news {
                    true => t("Pengumuman").into(),
                    false => g.name.as_str().into(),
                },
                detail: match g.members {
                    0 => "".into(),
                    count => say!("{count} anggota", count).into(),
                },
                initials: if g.news { view::NEWS } else { view::GROUP }.into(),
                tint: view::tint(&g.id),
            });
            replace(b.get_community_groups(), rows.collect(), |m| {
                b.set_community_groups(m);
            });
            b.set_community_name(name.into());
            b.set_community_about(about.into());
            b.set_community_loading(false);
        });
    }

    /// Votes with one click, as on the phone; again takes it back.
    pub(super) fn vote(&self, row: i32, option: i32) {
        let Some((key, poll)) = self
            .at(row)
            .and_then(|m| Some((m.key.clone(), m.poll.as_ref()?)))
        else {
            return;
        };
        let options = poll.options.iter().enumerate();
        let options = options.filter(|(i, o)| match *i as i32 == option {
            true => !o.mine,
            false => o.mine && poll.many,
        });
        self.send(Command::Vote {
            target: key,
            options: options.map(|(_, o)| o.name.clone()).collect(),
        });
    }

    pub(super) fn open_votes(&mut self, row: i32) {
        self.votes_of = self.at(row).map(|m| m.key.clone());
        self.show_votes();
    }

    /// Also while votes come in.
    pub(super) fn show_votes(&self) {
        let of = |m: &&Message| Some(&m.key) == self.votes_of.as_ref();
        let found = self.messages.iter().find(of);
        let poll = found.and_then(|m| Some((m, m.poll.as_ref()?)));
        self.bridge(|b| {
            let Some((message, poll)) = poll else {
                return b.set_votes_open(false);
            };
            let rows = view::vote_rows(poll, &self.me);
            replace(b.get_votes(), rows, |m| b.set_votes(m));
            b.set_vote_question(message.body.as_str().into());
            b.set_votes_reactions(false);
            b.set_votes_open(true);
        });
    }

    pub(super) fn open_reactions(&mut self, row: i32) {
        self.reactions_of = self.at(row).map(|m| (m.key.clone(), m.cursor.row));
        self.load_reactions();
    }

    /// Also when one comes or goes.
    pub(super) fn load_reactions(&self) {
        if let Some((_, row)) = self.reactions_of {
            self.send(Command::LoadReactions { row });
        }
    }

    pub(super) fn show_reactions(&mut self, row: i64, people: &[(String, model::Mention)]) {
        if self.reactions_of.as_ref().is_none_or(|(_, of)| *of != row) {
            return;
        }
        if people.is_empty() {
            self.reactions_of = None;
        }
        self.bridge(|b| {
            let rows = view::reaction_rows(people, &self.me);
            replace(b.get_votes(), rows, |m| b.set_votes(m));
            b.set_vote_question("".into());
            b.set_votes_reactions(true);
            b.set_votes_open(!people.is_empty());
        });
    }

    pub(super) fn pick_emoji_font(&self) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        // The one people mostly mean may be on this PC already.
        if let Some(found) = crate::emoji::apple_font()
            && self.emoji_font.is_none()
        {
            return self.send(Command::EmojiFont(found));
        }
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(&w.window().window_handle())
            .add_filter("Font", &["ttf", "ttc", "otf"]);
        let commands = self.commands.clone();
        let _ = slint::spawn_local(async move {
            if let Some(file) = dialog.pick_file().await {
                let _ = commands.send(Command::EmojiFont(file.path().to_owned()));
            }
        });
    }

    pub(super) fn emoji_font_there(&mut self, font: PathBuf, picked: bool) {
        self.emoji_font = Some(font);
        self.bridge(|b| b.set_has_emoji_font(true));
        self.drawn_with = false;
        if picked && !self.settings.own_emoji {
            self.use_settings(model::Settings {
                own_emoji: true,
                ..self.settings
            });
        } else {
            self.draw_emoji();
        }
    }

    /// With the font of the settings, if that is another one than now.
    pub(super) fn draw_emoji(&mut self) {
        let own = self.settings.own_emoji && self.emoji_font.is_some();
        if own == self.drawn_with {
            return;
        }
        let font = self.emoji_font.as_deref().filter(|_| own);
        if crate::emoji::use_font(font) {
            self.drawn_with = own;
        } else {
            self.error("Font emoji ini tidak bisa dipakai.");
        }
        if let Some(w) = self.window.upgrade() {
            w.window().request_redraw();
        }
    }
}

/// Soon after the start and then once a day.
pub(super) fn look_daily(state: &Rc<RefCell<State>>) -> [Timer; 2] {
    let look = |state: &Rc<RefCell<State>>| {
        let state = Rc::downgrade(state);
        move || {
            if let Some(state) = state.upgrade() {
                let mut state = state.borrow_mut();
                if state.settings.check_updates {
                    state.look_for_update(false);
                }
                if crate::invite::is_due() {
                    state.bridge(|b| b.set_asks_stars(true));
                }
            }
        }
    };
    let timers = [Timer::default(), Timer::default()];
    timers[0].start(TimerMode::SingleShot, Duration::from_secs(20), look(state));
    let day = Duration::from_secs(24 * 3600);
    timers[1].start(TimerMode::Repeated, day, look(state));
    timers
}
