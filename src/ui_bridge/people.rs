//! The page about a person or group, what was shared there, and contacts.
use super::updates::replace;
use super::*;
use crate::lang::t;

/// Whom the page is about.
#[derive(Default)]
pub(super) struct Page {
    id: String,
    from_group: bool,
}

/// How many members the page of a group lists by itself.
const FIRST_MEMBERS: usize = 10;

impl State {
    /// Whom the page is about; empty while it is closed.
    pub(super) fn info_id(&self) -> &str {
        &self.page.id
    }

    /// About the open chat.
    pub(super) fn open_info(&mut self) {
        let Some(chat) = self.chat() else { return };
        let (id, name) = (chat.id.clone(), chat.name.clone());
        self.show_info(id, &name, false);
    }

    /// About someone in the group that is open. Without a name it is looked up.
    pub(super) fn open_person(&mut self, id: &str, name: &str) {
        let known = self.messages.iter().find(|m| m.key.sender == id);
        let name = match (name, known) {
            ("", Some(m)) => m.sender_name.clone(),
            _ => name.to_string(),
        };
        self.show_info(id.into(), &name, true);
    }

    fn show_info(&mut self, id: String, name: &str, from_group: bool) {
        self.shared.clear();
        self.show_shared();
        self.info_members.clear();
        let chat = self.chats.iter().find(|c| c.id == id).cloned();
        let parent = chat.as_ref().map_or("", |c| &c.parent);
        let roof = view::community_name(&self.chats, parent).to_string();
        let siblings = self.chats.iter().filter(|c| c.parent == parent);
        let branches = if parent.is_empty() {
            0
        } else {
            siblings.count()
        };
        self.bridge(|b| {
            b.set_info_id(id.as_str().into());
            b.set_info_name(name.into());
            b.set_info_initials(match &chat {
                Some(c) => view::chat_face(c).into(),
                None => view::face(name).into(),
            });
            b.set_info_tint(view::tint(&id));
            b.set_info_photo(self.face(&id).map(round_image).unwrap_or_default());
            b.set_info_community(roof.as_str().into());
            b.set_info_community_groups(branches as i32);
            b.set_members_open(false);
            b.set_rules_open(false);
            b.set_info_can_edit(false);
            b.set_info_can_add(false);
            b.set_info_requests(Default::default());
            b.set_info_number(view::number(&id).into());
            b.set_info_is_group(id.ends_with("@g.us"));
            b.set_info_from_group(from_group);
            b.set_info_saved(false);
            b.set_info_about("".into());
            b.set_info_about_styled(Default::default());
            b.set_info_blocked(false);
            b.set_info_admin(false);
            b.set_info_timer(0);
            b.set_info_business(false);
            b.set_info_trade("".into());
            b.set_info_catalog("".into());
            b.set_info_facts(Default::default());
            b.set_info_members(Default::default());
            b.set_info_common(Default::default());
            b.set_shared_open(false);
            b.set_info_open(true);
        });
        self.page = Page {
            id: id.clone(),
            from_group,
        };
        if self.face(&id).is_none() {
            self.send(Command::ViewAvatar {
                id: id.clone(),
                side: super::actions::FACE_SIDE,
            });
        }
        self.show_info_marks();
        self.send(Command::LoadCalls);
        if !self.is_hidden(&id) {
            self.send(Command::LoadShared { chat: id.clone() });
        }
        self.send(Command::LoadInfo { id });
    }

    pub(super) fn info_loaded(&mut self, info: model::Info) {
        if info.id != self.page.id {
            return;
        }
        let named = |id: &str| self.chats.iter().find(|c| c.id == id);
        let common = info.common.iter().filter_map(|g| {
            let c = named(&g.id)?;
            let roof = named(&c.parent).filter(|_| !c.parent.is_empty());
            Some(ui::CommonRow {
                id: c.id.as_str().into(),
                name: c.name.as_str().into(),
                initials: view::chat_face(c).into(),
                tint: view::tint(&c.id),
                people: g.people.as_str().into(),
                parent: roof.map_or("", |r| &r.id).into(),
                parent_name: roof.map_or("", |r| &r.name).into(),
                parent_initials: roof.map(view::chat_face).unwrap_or_default().into(),
                parent_tint: roof.map_or(0, |r| view::tint(&r.id)),
            })
        });
        let common: Vec<_> = common.collect();
        self.bridge(|b| {
            replace(b.get_info_common(), common, |m| b.set_info_common(m));
            if !info.name.is_empty() {
                if !info.id.ends_with("@g.us") {
                    b.set_info_initials(view::face(&info.name).into());
                }
                b.set_info_name(info.name.into());
            }
            b.set_info_saved(info.saved);
            b.set_info_about_styled(view::styled(&info.about, &[]));
            b.set_info_about(info.about.into());
            b.set_info_blocked(info.blocked);
            b.set_info_timer(info.timer as i32);
            b.set_info_business(info.business.is_some());
            let business = info.business.unwrap_or_default();
            replace(b.get_info_facts(), view::facts(&business), |m| {
                b.set_info_facts(m)
            });
            b.set_info_trade(business.kind.into());
            b.set_info_catalog(business.catalog.into());
            b.set_info_is_group(!info.members.is_empty() || info.id.ends_with("@g.us"));
            let admin = info.members.iter().any(|m| m.me && m.admin);
            let inside = info.members.iter().any(|m| m.me);
            b.set_info_admin(admin);
            b.set_info_can_edit(admin || inside && !info.rules.locked);
            b.set_info_can_add(admin || inside && info.rules.open);
            b.set_info_rules(ui::GroupRules {
                locked: info.rules.locked,
                quiet: info.rules.quiet,
                approval: info.rules.approval,
                open: info.rules.open,
            });
            b.set_info_member_count(info.members.len() as i32);
            let first = info.members.iter().take(FIRST_MEMBERS);
            let first = first.map(super::more::member_row).collect();
            replace(b.get_info_members(), first, |m| b.set_info_members(m));
        });
        self.info_members = info.members;
        self.show_members("");
    }

    pub(super) fn requests_loaded(&self, chat: &str, people: &[model::Member]) {
        if chat == self.page.id {
            let rows: Vec<_> = people.iter().map(super::more::member_row).collect();
            self.bridge(|b| replace(b.get_info_requests(), rows, |m| b.set_info_requests(m)));
        }
    }

    /// Whether it is muted or a favourite, which changes while the page is open.
    pub(super) fn show_info_marks(&self) {
        let id = self.page.id.as_str();
        let now = chrono::Utc::now().timestamp();
        let muted = |c: &Chat| c.id == id && c.muted_until > now;
        let chat = self.chats.iter().find(|c| c.id == id);
        let locked = chat.is_some_and(|c| c.locked);
        let lockable = chat.is_some_and(|c| c.locked || !view::is_apart(c));
        let (muted, liked) = (
            self.chats.iter().any(muted),
            self.favorites.iter().any(|(of, _)| of == id),
        );
        self.bridge(|b| {
            b.set_info_muted(muted);
            b.set_info_locked(locked);
            b.set_info_lockable(lockable);
            b.set_info_favorite(liked);
        });
    }

    pub(super) fn toggle_favorite(&self, id: &str) {
        self.send(Command::Favorite {
            on: !self.favorites.iter().any(|(of, _)| of == id),
            chat: id.into(),
        });
    }

    /// Asks where to, then writes the chat there as text.
    pub(super) fn export_chat(&mut self, id: String) {
        if self.is_hidden(&id) {
            return self.open_folder(Some((id, None)));
        }
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let known = self.chats.iter().find(|c| c.id == id);
        let name = known.map_or("Chat", |c| &c.name);
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(&w.window().window_handle())
            .add_filter(t("Teks"), &["txt"])
            .set_file_name(crate::media::safe_name(&format!("Walrust - {name}.txt")));
        let commands = self.commands.clone();
        let _ = slint::spawn_local(async move {
            if let Some(to) = dialog.save_file().await {
                let to = to.path().to_owned();
                let _ = commands.send(Command::Export { chat: id, to });
            }
        });
    }

    pub(super) fn blocked(&self, id: &str, blocked: bool) {
        if id == self.page.id {
            self.bridge(|b| b.set_info_blocked(blocked));
        }
    }

    /// Back from a member to the group.
    pub(super) fn info_back(&mut self) {
        if self.page.from_group {
            self.open_info();
        }
    }

    pub(super) fn close_info(&mut self) {
        self.page = Page::default();
        self.bridge(|b| b.set_info_open(false));
        self.focus_back();
    }

    pub(super) fn shared_loaded(&mut self, messages: Vec<Message>) {
        // Not for a page that was left since.
        if messages.iter().all(|m| m.key.chat == self.page.id) {
            self.shared = messages;
            self.show_shared();
        }
    }

    fn show_shared(&self) {
        let now = chrono::Local::now();
        let shelf = view::shelf(&self.shared, &now);
        self.bridge(|b| {
            b.set_shared_total((shelf.media + shelf.documents.len() + shelf.links.len()) as i32);
            b.set_shared_media_count(shelf.media as i32);
            b.set_shared_first(ModelRc::new(VecModel::from(shelf.first)));
            b.set_shared_media(ModelRc::new(VecModel::from(shelf.rows)));
            b.set_shared_documents(ModelRc::new(VecModel::from(shelf.documents)));
            b.set_shared_links(ModelRc::new(VecModel::from(shelf.links)));
        });
    }

    pub(super) fn open_shared_media(&mut self, index: usize, in_chat: bool) {
        let Some(m) = self.shared.get(index).cloned() else {
            return;
        };
        match m.kind {
            _ if in_chat => {
                self.bridge(|b| {
                    b.set_shared_open(false);
                    b.set_info_open(false);
                });
                self.open(&m.key.chat, Some(m.cursor));
            }
            _ => self.open_item(&m),
        }
    }

    pub(super) fn close_shared(&mut self, back: bool) {
        self.bridge(|b| b.set_shared_open(false));
        match back {
            true => self.focus_back(),
            false => self.close_info(),
        }
    }

    pub(super) fn contact_saved(&mut self) {
        self.bridge(|b| b.set_contact_open(false));
        self.send(Command::LoadChats);
        if self.page.id.is_empty() {
            self.focus_back();
        } else {
            self.send(Command::LoadInfo {
                id: self.page.id.clone(),
            });
        }
        self.reload_open();
        self.error("Kontak diperbarui, juga di HP kamu.");
    }

    fn reload_open(&mut self) {
        if !self.current.is_empty() {
            self.reload();
        }
    }
}
