//! Local chat history. Lives only on this PC.
mod schema;
#[cfg(test)]
mod tests;

use crate::lang::t;
use crate::model::{
    Chat, Common, Community, Cursor, EVERYONE, Kept, Kind, Media, MediaInfo, Member, Mention,
    Message, MessageKey, NewMessage, Outcome, Paper, PastCall, Pinned, Place, Poll, PollOption,
    Preview, Quote, Rules, STATUS, STICKERS, Settings, Span, Status, Sticker, Theme,
};
use rusqlite::{Connection, OptionalExtension, Result, Row, params};
use std::path::Path;

pub const PAGE: u32 = 100;
/// Most messages of one chat loaded at once.
pub const MOST: u32 = 5000;
/// Most messages a summary is made of.
const SUMMED: u32 = 3000;

/// A stored profile photo.
pub struct Avatar {
    /// WhatsApp's id of it; empty when there is none.
    pub picture: String,
    pub jpeg: Vec<u8>,
    pub checked: i64,
}

const MESSAGE_COLUMNS: &str = "m.row, m.timestamp, m.chat, m.sender, m.id, m.kind, m.body, \
    m.quoted_id, m.status, m.edited, m.revoked, m.address, m.mentions, m.forwarded, \
    a.name, a.size, a.width, a.height, a.seconds, m.starred, a.hash, a.sounds";
/// Between the options of a poll.
const BETWEEN: &str = "\u{1f}";

fn split(options: &str) -> Vec<String> {
    let options = options.split(BETWEEN).filter(|o| !o.is_empty());
    options.map(Into::into).collect()
}

const MESSAGES: &str = "messages m LEFT JOIN media a ON a.message = m.row";

/// Read receipts still to be sent for one chat: ids grouped by sender address.
pub struct UnsentReads {
    pub chat: String,
    pub count: u32,
    pub by_sender: Vec<(String, Vec<String>)>,
}

/// What to call someone whose name is unknown.
fn fallback_name(id: &str) -> String {
    match id.split_once('@') {
        Some((_, "s.whatsapp.net")) => crate::view::number(id),
        Some((_, "lid")) => t("Tanpa nama").into(),
        _ => id.into(),
    }
}

/// Sorts saved people first, then those who named themselves, then bare numbers.
pub fn by_name(name: &str) -> (bool, bool, String) {
    let bare = !name.starts_with('~') && !name.starts_with(char::is_alphanumeric);
    (bare, name.starts_with('~'), name.to_lowercase())
}

/// `@<user>` as it appears in the text for `address`.
pub fn mention_token(address: &str) -> String {
    format!("@{}", address.split('@').next().unwrap_or(address))
}

/// Puts `new` in the place of `token` wherever that is not just the start of a longer word.
pub fn replace_word(text: &str, token: &str, new: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(token) {
        let after = &rest[at + token.len()..];
        out.push_str(&rest[..at]);
        out.push_str(match after.starts_with(char::is_alphanumeric) {
            true => token,
            false => new,
        });
        rest = after;
    }
    out + rest
}

/// `name`, numbered if somebody else in `taken` has the same one. Otherwise a message
/// that mentions both would notify the wrong person.
pub fn unused_name(name: String, address: &str, taken: &[Mention]) -> String {
    let used = |name: &str| taken.iter().any(|m| m.name == name && m.address != address);
    if !used(&name) {
        return name;
    }
    (2..)
        .map(|n| format!("{name} ({n})"))
        .find(|name| !used(name))
        .unwrap_or(name)
}

/// Marks a name that is not from the address book.
fn self_given(name: String) -> String {
    match name.starts_with(['+', '~']) {
        true => name,
        false => format!("~{name}"),
    }
}

pub struct Store {
    db: Connection,
    /// Our own ids.
    me: std::cell::RefCell<Vec<String>>,
}

fn read_preview(r: &rusqlite::Row) -> Result<Preview> {
    Ok(Preview {
        title: r.get(0)?,
        text: r.get(1)?,
        url: r.get(2)?,
        width: r.get(3)?,
        height: r.get(4)?,
        ..Preview::default()
    })
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut db: Connection) -> Result<Self> {
        // synchronous FULL: a message is acknowledged to WhatsApp once committed here, so
        // it must survive a power cut. secure_delete: revoked and wiped text must not linger in free pages.
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;
             PRAGMA cache_size = -2048; PRAGMA secure_delete = ON;
             PRAGMA temp_store = MEMORY;",
        )?;
        schema::migrate(&mut db)?;
        Ok(Self {
            db,
            me: Default::default(),
        })
    }

    /// Runs `f` in one transaction; use it for bulk inserts such as history sync.
    pub fn batch<T>(&mut self, f: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        let result = f(self).and_then(|v| self.db.execute_batch("COMMIT").map(|()| v));
        if result.is_err() {
            // The original error matters more than a failed rollback.
            let _ = self.db.execute_batch("ROLLBACK");
        }
        result
    }

    /// The name from the address book.
    pub fn set_person(&self, id: &str, name: &str) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT INTO people (id, name) VALUES (?1, ?2)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name",
            )?
            .execute(params![id, name])?;
        Ok(())
    }

    /// Whether the name comes from the address book.
    pub fn is_saved(&self, id: &str) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM people WHERE id = ?1 AND name <> ''")?
            .exists([id])
    }

    /// Whether we know what to call this person.
    pub fn has_name(&self, id: &str) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM people WHERE id = ?1 AND (name <> '' OR push <> '')")?
            .exists([id])
    }

    pub fn lock(&self) -> Result<Option<String>> {
        self.db
            .query_row("SELECT proof FROM lock", [], |r| r.get(0))
            .optional()
    }

    pub fn set_lock(&self, proof: Option<&str>) -> Result<()> {
        match proof {
            Some(proof) => self.db.execute(
                "INSERT OR REPLACE INTO lock (one, proof) VALUES (1, ?1)",
                [proof],
            )?,
            None => self.db.execute("DELETE FROM lock", [])?,
        };
        Ok(())
    }

    /// The name a person chose for themselves. Returns whether it changed.
    pub fn set_push_name(&self, id: &str, name: &str) -> Result<bool> {
        let n = self
            .db
            .prepare_cached(
                "INSERT INTO people (id, push) VALUES (?1, ?2)
             ON CONFLICT (id) DO UPDATE SET push = excluded.push WHERE push <> excluded.push",
            )?
            .execute(params![id, name])?;
        Ok(n == 1)
    }

    pub fn set_me(&self, ids: &[String]) {
        *self.me.borrow_mut() = ids.to_vec();
    }

    /// The name of a person. Those that people gave themselves start with "~", as in
    /// WhatsApp; without one it is their number.
    pub fn person_name(&self, id: &str) -> Result<String> {
        let id = self.canonical(id)?;
        let name = self
            .db
            .prepare_cached(
                "SELECT nullif(name, ''), coalesce(nullif(push, ''),
                     (SELECT nullif(name, '') FROM chats WHERE id = ?1))
                 FROM (SELECT name, push FROM people WHERE id = ?1
                       UNION ALL SELECT '', '') LIMIT 1",
            )?
            .query_row([&id], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                ))
            })?;
        Ok(match name {
            (Some(saved), _) => saved,
            (None, Some(own)) if self.me.borrow().contains(&id) => own,
            (None, Some(own)) => self_given(own),
            _ => fallback_name(&id),
        })
    }

    pub fn chat_name(&self, id: &str) -> Result<String> {
        let name: Option<String> = self
            .db
            .prepare_cached("SELECT name FROM chats WHERE id = ?1 AND is_group AND name <> ''")?
            .query_row([id], |r| r.get(0))
            .optional()?;
        match name {
            Some(name) => Ok(name),
            None if id.ends_with("@g.us") => Ok(t("Grup tanpa nama").into()),
            None => self.person_name(id),
        }
    }

    /// The id everything about this person is stored under.
    pub fn canonical(&self, id: &str) -> Result<String> {
        let pn = if id.ends_with("@lid") {
            self.db
                .prepare_cached("SELECT pn FROM aliases WHERE lid = ?1")?
                .query_row([id], |r| r.get(0))
                .optional()?
        } else {
            None
        };
        Ok(pn.unwrap_or_else(|| id.into()))
    }

    /// Records that both ids are the same person and merges what was stored under `lid`.
    /// Returns whether this was news.
    pub fn link(&self, lid: &str, pn: &str) -> Result<bool> {
        let new = self
            .db
            .prepare_cached(
                "INSERT INTO aliases (lid, pn) VALUES (?1, ?2)
             ON CONFLICT (lid) DO UPDATE SET pn = excluded.pn WHERE pn <> excluded.pn",
            )?
            .execute([lid, pn])?;
        if new == 0 {
            return Ok(false);
        }
        // Whatever cannot move is already there under `pn`, so the rest can go.
        for sql in [
            "INSERT INTO chats (id, name, is_group, members, expiration, unread, unsent_reads, draft,
                 muted_until, pinned, archived, locked, marked, started, pinned_message)
             SELECT ?2, name, is_group, members, expiration, unread, unsent_reads, draft,
                 muted_until, pinned, archived, locked, marked, started, pinned_message
             FROM chats WHERE id = ?1
             ON CONFLICT (id) DO UPDATE SET unread = unread + excluded.unread,
                 unsent_reads = unsent_reads + excluded.unsent_reads,
                 pinned = max(pinned, excluded.pinned), marked = max(marked, excluded.marked),
                 archived = max(archived, excluded.archived),
                 locked = max(locked, excluded.locked),
                 muted_until = max(muted_until, excluded.muted_until),
                 started = max(started, excluded.started),
                 pinned_message = CASE WHEN pinned_message = '' THEN excluded.pinned_message ELSE pinned_message END,
                 name = CASE WHEN name = '' THEN excluded.name ELSE name END,
                 draft = CASE WHEN draft = '' THEN excluded.draft ELSE draft END",
            "UPDATE OR IGNORE messages SET sender = ?2 WHERE sender = ?1",
            "UPDATE OR IGNORE messages SET chat = ?2 WHERE chat = ?1",
            "DELETE FROM messages WHERE sender = ?1 AND ?2 <> ''",
            "DELETE FROM chats WHERE id = ?1 AND ?2 <> ''",
            "UPDATE OR IGNORE reactions SET sender = ?2 WHERE sender = ?1",
            "DELETE FROM reactions WHERE sender = ?1 AND ?2 <> ''",
            "UPDATE OR IGNORE votes SET voter = ?2 WHERE voter = ?1",
            "DELETE FROM votes WHERE voter = ?1 AND ?2 <> ''",
            "UPDATE OR IGNORE receipts SET person = ?2 WHERE person = ?1",
            "DELETE FROM receipts WHERE person = ?1 AND ?2 <> ''",
            "INSERT INTO people (id, name, push) SELECT ?2, name, push FROM people WHERE id = ?1
             ON CONFLICT (id) DO UPDATE SET
                 name = CASE WHEN name = '' THEN excluded.name ELSE name END,
                 push = CASE WHEN push = '' THEN excluded.push ELSE push END",
            "DELETE FROM people WHERE id = ?1 AND ?2 <> ''",
            "UPDATE OR IGNORE avatars SET id = ?2 WHERE id = ?1",
            "DELETE FROM avatars WHERE id = ?1 AND ?2 <> ''",
            "UPDATE OR IGNORE abouts SET id = ?2 WHERE id = ?1",
            "DELETE FROM abouts WHERE id = ?1 AND ?2 <> ''",
            "UPDATE OR IGNORE members SET person = ?2 WHERE person = ?1",
            "DELETE FROM members WHERE person = ?1 AND ?2 <> ''",
            "UPDATE calls SET chat = ?2 WHERE chat = ?1",
            "UPDATE OR IGNORE favorites SET chat = ?2 WHERE chat = ?1",
            "DELETE FROM favorites WHERE chat = ?1 AND ?2 <> ''",
            "UPDATE OR IGNORE stars SET chat = ?2 WHERE chat = ?1",
            "DELETE FROM stars WHERE chat = ?1 AND ?2 <> ''",
            "UPDATE messages SET starred = 1 WHERE ?1 <> '' AND chat = ?2
                 AND EXISTS (SELECT 1 FROM stars WHERE chat = ?2)
                 AND id IN (SELECT id FROM stars WHERE chat = ?2)",
        ] {
            self.db.prepare_cached(sql)?.execute([lid, pn])?;
        }
        Ok(true)
    }

    pub fn has_chat(&self, id: &str) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM chats WHERE id = ?1")?
            .exists([id])
    }

    pub fn is_unnamed(&self, chat: &str) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM chats WHERE id = ?1 AND name = ''")?
            .exists([chat])
    }

    pub fn set_members(&self, chat: &str, members: u32) -> Result<()> {
        self.db
            .prepare_cached("UPDATE chats SET members = ?2 WHERE id = ?1")?
            .execute(params![chat, members])?;
        Ok(())
    }

    /// Everyone in a group, with the id WhatsApp uses for them there. The group must exist.
    pub fn set_member_list(&self, chat: &str, members: &[Member]) -> Result<()> {
        self.db
            .prepare_cached("DELETE FROM members WHERE chat = ?1")?
            .execute([chat])?;
        let mut insert = self.db.prepare_cached(
            "INSERT OR REPLACE INTO members (chat, person, address, admin) VALUES (?1, ?2, ?3, ?4)",
        )?;
        let mut admins = vec![];
        for m in members {
            let person = self.canonical(&m.id)?;
            insert.execute(params![chat, person, m.id, m.admin])?;
            admins.extend(m.admin.then_some(person));
        }
        self.set_members(chat, members.len() as u32)?;
        self.set_admins(chat, &admins)
    }

    /// Empty while unknown. We come first, then the admins.
    pub fn member_list(&self, chat: &str) -> Result<Vec<Member>> {
        let mut found = self
            .db
            .prepare_cached("SELECT person, address, admin FROM members WHERE chat = ?1")?
            .query_map([chat], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?))
            })?
            .map(|r| {
                let (person, address, admin) = r?;
                let own = self.me.borrow();
                let me = own.contains(&person) || own.contains(&address);
                Ok(Member {
                    name: match me {
                        true => t("Kamu").into(),
                        false => self.person_name(&person)?,
                    },
                    number: crate::view::number(&person),
                    id: address,
                    admin,
                    me,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        found.sort_by_cached_key(|m| (!m.me, !m.admin, by_name(&m.name)));
        Ok(found)
    }

    /// One group with this person: enough to be allowed to see their photo.
    pub fn common_group(&self, person: &str) -> Result<Option<String>> {
        self.db
            .prepare_cached("SELECT chat FROM members WHERE person = ?1 LIMIT 1")?
            .query_row([person], |r| r.get(0))
            .optional()
    }

    pub fn is_community(&self, id: &str) -> Result<bool> {
        self.db
            .prepare_cached(
                "SELECT 1 FROM chats WHERE parent = ?1 OR (id = ?1 AND community = ?2) LIMIT 1",
            )?
            .exists(params![id, Community::Itself as i64])
    }

    /// Groups that both we and `person` are in, by name.
    pub fn common_groups(&self, person: &str) -> Result<Vec<Common>> {
        const NAMED: usize = 8;
        let mut found = self
            .db
            .prepare_cached(
                "SELECT c.id, c.name FROM members m JOIN chats c ON c.id = m.chat
                 WHERE m.person = ?1 AND c.is_group AND c.name <> ''",
            )?
            .query_map([person], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<(String, String)>>>()?;
        found.sort_by_cached_key(|(_, name)| by_name(name));
        let own = self.me.borrow().clone();
        let mut some = self
            .db
            .prepare_cached("SELECT person, address FROM members WHERE chat = ?1 LIMIT 40")?;
        let mut common = vec![];
        for (id, _) in found {
            let people = some
                .query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<(String, String)>>>()?;
            let others = people
                .iter()
                .filter(|(p, address)| !own.contains(p) && !own.contains(address));
            let mut names = others
                .map(|(p, _)| self.person_name(p))
                .collect::<Result<Vec<_>>>()?;
            names.sort_by_cached_key(|n| by_name(n));
            names.truncate(NAMED);
            names.push(t("Kamu").into());
            common.push(Common {
                id,
                people: names.join(", "),
            });
        }
        Ok(common)
    }

    pub fn is_me(&self, id: &str) -> bool {
        self.me.borrow().iter().any(|own| own == id)
    }

    /// The whole chat as text, the oldest message first.
    pub fn export(&self, chat: &str) -> Result<String> {
        let mut pages = vec![];
        let mut before = None;
        loop {
            let page = self.messages(chat, before, 500)?;
            let Some(first) = page.first() else { break };
            before = Some(first.cursor);
            let mut text = String::new();
            for m in page.iter().filter(|m| !m.revoked) {
                let time = chrono::DateTime::from_timestamp(m.cursor.timestamp, 0);
                let time = time.unwrap_or_default().with_timezone(&chrono::Local);
                let who = match m.key.from_me() {
                    true => t("Kamu"),
                    false => &m.sender_name,
                };
                let body = match m.kind {
                    Kind::Text => m.body.clone(),
                    kind => crate::view::one_line(kind, &m.body),
                };
                text += &format!("{} - {who}: {body}\r\n", time.format("%Y-%m-%d %H:%M"));
            }
            pages.push(text);
        }
        pages.reverse();
        Ok(pages.concat())
    }

    /// Groups whose size is unknown.
    pub fn groups_to_count(&self) -> Result<Vec<String>> {
        self.db
            .prepare_cached("SELECT id FROM chats WHERE id LIKE '%@g.us' AND members = 0")?
            .query_map([], |r| r.get(0))?
            .collect()
    }

    pub fn about(&self, id: &str) -> Result<String> {
        let found = self
            .db
            .prepare_cached("SELECT text FROM abouts WHERE id = ?1")?
            .query_row([id], |r| r.get(0))
            .optional()?;
        Ok(found.unwrap_or_default())
    }

    pub fn set_about(&self, id: &str, text: &str) -> Result<()> {
        self.db
            .prepare_cached("INSERT OR REPLACE INTO abouts (id, text) VALUES (?1, ?2)")?
            .execute([id, text])?;
        Ok(())
    }

    pub fn set_admins(&self, chat: &str, admins: &[String]) -> Result<()> {
        self.db
            .prepare_cached("UPDATE chats SET admins = ?2 WHERE id = ?1")?
            .execute(params![chat, admins.join(" ")])?;
        Ok(())
    }

    pub fn set_rules(&self, chat: &str, rules: Rules) -> Result<()> {
        self.db
            .prepare_cached("UPDATE chats SET rules = ?2 WHERE id = ?1 AND rules <> ?2")?
            .execute(params![chat, rules.to_i64()])?;
        Ok(())
    }

    pub fn rules(&self, chat: &str) -> Result<Rules> {
        self.db
            .prepare_cached("SELECT rules FROM chats WHERE id = ?1")?
            .query_row([chat], |r| r.get(0))
            .optional()
            .map(|bits| Rules::from_i64(bits.unwrap_or(0)))
    }

    /// Whether we are an admin of the group; `None` while it is not known who is in it.
    pub fn is_admin(&self, chat: &str) -> Result<Option<bool>> {
        let mut members = self
            .db
            .prepare_cached("SELECT person, address, admin FROM members WHERE chat = ?1")?;
        let mut rows = members.query([chat])?;
        let mut known = None;
        while let Some(r) = rows.next()? {
            let us = self.is_me(&r.get::<_, String>(0)?) || self.is_me(&r.get::<_, String>(1)?);
            known = Some(known == Some(true) || us && r.get(2)?);
        }
        Ok(known)
    }

    /// Whether only admins may write there, and we are not one.
    pub fn is_silent(&self, chat: &str) -> Result<bool> {
        Ok(self.rules(chat)?.quiet && self.is_admin(chat)? == Some(false))
    }

    /// `true` also while the admins are unknown.
    pub fn may_manage(&self, chat: &str, person: &str) -> Result<bool> {
        let admins: Option<String> = self
            .db
            .prepare_cached("SELECT admins FROM chats WHERE id = ?1")?
            .query_row([chat], |r| r.get(0))
            .optional()?;
        let admins = admins.unwrap_or_default();
        let mut admins = admins.split_whitespace().peekable();
        if admins.peek().is_none() {
            return Ok(true);
        }
        for admin in admins {
            // Both ids of a person can become known only later.
            if self.canonical(admin)? == person {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn set_expiration(&self, chat: &str, seconds: u32) -> Result<()> {
        self.db
            .prepare_cached("UPDATE chats SET expiration = ?2 WHERE id = ?1 AND expiration <> ?2")?
            .execute(params![chat, seconds])?;
        Ok(())
    }

    pub fn expiration(&self, chat: &str) -> Result<u32> {
        let found = self
            .db
            .prepare_cached("SELECT expiration FROM chats WHERE id = ?1")?
            .query_row([chat], |r| r.get(0))
            .optional()?;
        Ok(found.unwrap_or(0))
    }

    /// An empty `name` keeps the one already stored.
    pub fn upsert_chat(&self, id: &str, name: &str, is_group: bool) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT INTO chats (id, name, is_group) VALUES (?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET is_group = excluded.is_group,
                 name = CASE WHEN excluded.name = '' THEN name ELSE excluded.name END",
            )?
            .execute(params![id, name, is_group])?;
        Ok(())
    }

    /// Returns false if the message was already stored; only a [`Kind::Waiting`] one is
    /// replaced. The chat must exist.
    pub fn insert_message(&self, m: &NewMessage) -> Result<bool> {
        let n = self
            .db
            .prepare_cached(
                "INSERT INTO messages (chat, sender, id, timestamp, kind, body, quoted_id, status,
                 address, mentions, expires_at, forwarded)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT (chat, sender, id) DO UPDATE SET kind = excluded.kind,
                 body = excluded.body, quoted_id = excluded.quoted_id,
                 mentions = excluded.mentions, forwarded = excluded.forwarded,
                 expires_at = excluded.expires_at
             WHERE kind = 98 AND excluded.kind <> 98 AND revoked = 0",
            )?
            .execute(params![
                m.key.chat,
                m.key.sender,
                m.key.id,
                m.timestamp,
                m.kind as i64,
                m.body,
                m.quoted_id,
                m.status as i64,
                m.address,
                m.mentions.join(" "),
                m.expires_at,
                m.forwarded
            ])?;
        if m.quoted_id.is_some() {
            // Ours, and those whose status is here; others are told by `mark_status_reply`.
            self.db
                .prepare_cached(
                    "UPDATE messages SET to_status = 1
                     WHERE chat = ?1 AND sender = ?2 AND id = ?3 AND chat <> 'status@broadcast'
                         AND quoted_id IN (SELECT id FROM messages WHERE chat = 'status@broadcast')",
                )?
                .execute([&m.key.chat, &m.key.sender, &m.key.id])?;
        }
        if let (1, Some(media)) = (n, &m.media) {
            self.db
                .prepare_cached(
                    "INSERT OR REPLACE INTO media
                     (message, name, mime, size, width, height, file, source, thumbnail, seconds,
                      hash, moves, sounds, sound, feel)
                 SELECT row, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17
                 FROM messages
                 WHERE chat = ?1 AND sender = ?2 AND id = ?3",
                )?
                .execute(params![
                    m.key.chat,
                    m.key.sender,
                    m.key.id,
                    media.name,
                    media.mime,
                    media.size as i64,
                    media.width,
                    media.height,
                    media.file,
                    media.source,
                    media.thumbnail,
                    media.seconds,
                    media.sticker.hash,
                    media.sticker.moves,
                    media.sticker.sounds,
                    media.sticker.sound,
                    media.sticker.feel
                ])?;
        }
        // Looked at on another device before it got here.
        let theirs = m.key.chat == STATUS && !m.key.from_me();
        if n == 1 && theirs && self.read_before(&m.key.id)? {
            self.see_status(&m.key.id)?;
        }
        Ok(n == 1)
    }

    /// For a message that was stored without its file. `false` if it has one already.
    pub fn add_media(&self, key: &MessageKey, media: &Media) -> Result<bool> {
        let n = self
            .db
            .prepare_cached(
                "INSERT OR IGNORE INTO media
                     (message, name, mime, size, width, height, file, source, thumbnail, seconds,
                      hash, moves, sounds, sound, feel)
                 SELECT row, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17
                 FROM messages
                 WHERE chat = ?1 AND sender = ?2 AND id = ?3 AND revoked = 0",
            )?
            .execute(params![
                key.chat,
                key.sender,
                key.id,
                media.name,
                media.mime,
                media.size as i64,
                media.width,
                media.height,
                media.file,
                media.source,
                media.thumbnail,
                media.seconds,
                media.sticker.hash,
                media.sticker.moves,
                media.sticker.sounds,
                media.sticker.sound,
                media.sticker.feel
            ])?;
        Ok(n == 1)
    }

    /// A sharper version takes the place of a photo or video. `false` if it is the same one,
    /// or there is none.
    pub fn better_media(&self, key: &MessageKey, media: &Media) -> Result<bool> {
        let Some(row) = self.row_of(key)? else {
            return Ok(false);
        };
        let other = "message = ?1 AND hash = '' AND source <> ?2";
        self.db
            .prepare_cached(&format!(
                "INSERT OR IGNORE INTO trash (file)
                 SELECT file FROM media WHERE {other} AND file <> ''"
            ))?
            .execute(params![row, media.source])?;
        let n = self
            .db
            .prepare_cached(&format!(
                "UPDATE media SET file = '', source = ?2, mime = ?3, size = ?4, width = ?5,
                     height = ?6, seconds = ?7,
                     thumbnail = CASE WHEN ?8 = x'' THEN thumbnail ELSE ?8 END
                 WHERE {other}"
            ))?
            .execute(params![
                row,
                media.source,
                media.mime,
                media.size as i64,
                media.width,
                media.height,
                media.seconds,
                media.thumbnail
            ])?;
        Ok(n == 1)
    }

    /// For a photo or video that was stored without the words below it.
    pub fn add_caption(&self, key: &MessageKey, body: &str, mentions: &[String]) -> Result<bool> {
        let n = self
            .db
            .prepare_cached(
                "UPDATE messages SET body = ?4, mentions = ?5
                 WHERE chat = ?1 AND sender = ?2 AND id = ?3
                     AND body = '' AND edited = 0 AND revoked = 0 AND kind IN (?6, ?7)",
            )?
            .execute(params![
                key.chat,
                key.sender,
                key.id,
                body,
                mentions.join(" "),
                Kind::Image as i64,
                Kind::Video as i64
            ])?;
        Ok(n == 1)
    }

    pub fn media(&self, row: i64) -> Result<Option<Media>> {
        self.db
            .prepare_cached(
                "SELECT name, mime, size, width, height, file, source, thumbnail, seconds,
                 hash, moves, sounds, sound, feel
             FROM media WHERE message = ?1",
            )?
            .query_row([row], |r| {
                Ok(Media {
                    name: r.get(0)?,
                    mime: r.get(1)?,
                    size: r.get::<_, i64>(2)? as u64,
                    width: r.get(3)?,
                    height: r.get(4)?,
                    file: r.get(5)?,
                    source: r.get(6)?,
                    thumbnail: r.get(7)?,
                    seconds: r.get(8)?,
                    sticker: Sticker {
                        hash: r.get(9)?,
                        moves: r.get(10)?,
                        sounds: r.get(11)?,
                        sound: r.get(12)?,
                        feel: r.get(13)?,
                    },
                })
            })
            .optional()
    }

    /// Returns false if the message is gone, or already has a file.
    pub fn set_file(&self, row: i64, file: &str) -> Result<bool> {
        let n = self.db.execute(
            "UPDATE media SET file = ?2 WHERE message = ?1 AND file = ''",
            params![row, file],
        )?;
        // It may have been thrown away before under the same name.
        self.trashed(file)?;
        Ok(n == 1)
    }

    /// The file disappeared from disk, so it has to be downloaded again.
    pub fn forget_file(&self, row: i64) -> Result<()> {
        self.db
            .execute("UPDATE media SET file = '' WHERE message = ?1", [row])?;
        Ok(())
    }

    pub fn set_source(&self, row: i64, source: &[u8]) -> Result<()> {
        self.db.execute(
            "UPDATE media SET source = ?2 WHERE message = ?1",
            params![row, source],
        )?;
        Ok(())
    }

    pub fn is_status(&self, row: i64) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM messages WHERE row = ?1 AND chat = ?2")?
            .exists(params![row, STATUS])
    }

    /// Puts the files of other people's updates in the trash. The updates stay.
    pub fn forget_status_files(&self) -> Result<()> {
        let theirs = "file <> '' AND length(source) > 0 AND message IN
             (SELECT row FROM messages WHERE chat = ?1 AND sender <> '')";
        self.db.execute(
            &format!("INSERT OR IGNORE INTO trash (file) SELECT file FROM media WHERE {theirs}"),
            [STATUS],
        )?;
        let forget = format!("UPDATE media SET file = '' WHERE {theirs}");
        self.db.execute(&forget, [STATUS])?;
        Ok(())
    }

    /// Files to delete from disk.
    pub fn trash(&self) -> Result<Vec<String>> {
        self.db
            .prepare_cached("SELECT file FROM trash")?
            .query_map([], |r| r.get(0))?
            .collect()
    }

    pub fn trashed(&self, file: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM trash WHERE file = ?1", [file])?;
        Ok(())
    }

    pub fn avatar(&self, id: &str) -> Result<Option<Avatar>> {
        self.db
            .prepare_cached("SELECT picture, jpeg, checked FROM avatars WHERE id = ?1")?
            .query_row([id], |r| {
                Ok(Avatar {
                    picture: r.get(0)?,
                    jpeg: r.get(1)?,
                    checked: r.get(2)?,
                })
            })
            .optional()
    }

    pub fn set_avatar(&self, id: &str, avatar: &Avatar) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT OR REPLACE INTO avatars (id, picture, jpeg, checked)
             VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![id, avatar.picture, avatar.jpeg, avatar.checked])?;
        Ok(())
    }

    /// The stored photo is still the current one.
    pub fn avatar_checked(&self, id: &str, now: i64) -> Result<()> {
        self.db
            .prepare_cached("UPDATE avatars SET checked = ?2 WHERE id = ?1")?
            .execute(params![id, now])?;
        Ok(())
    }

    pub fn settings(&self) -> Result<Settings> {
        let mut found = Settings::default();
        let mut query = self.db.prepare_cached("SELECT name, value FROM settings")?;
        let mut rows = query.query([])?;
        while let Some(r) = rows.next()? {
            let value: i64 = r.get(1)?;
            match r.get::<_, String>(0)?.as_str() {
                "theme" => found.theme = Theme::from_i64(value),
                "notify" => found.notify = value != 0,
                "preview" => found.preview = value != 0,
                "enter_sends" => found.enter_sends = value != 0,
                "keep_running" => found.keep_running = value != 0,
                "wallpaper" => found.wallpaper = value as i32,
                "doodles" => found.doodles = value != 0,
                "accent" => found.accent = value as u32 & 0xff_ffff,
                "language" => found.language = value as i32,
                "shown_in" => found.shown_in = value as i32,
                "lock_after" => found.lock_after = value.clamp(0, 24 * 60) as u32,
                "sidebar" => found.sidebar = value.clamp(0, 2000) as u32,
                "check_updates" => found.check_updates = value != 0,
                "own_emoji" => found.own_emoji = value != 0,
                "tray" => found.tray = value != 0,
                "blink" => found.blink = value != 0,
                "zoom" => found.zoom = value.clamp(70, 160) as u32,
                "quality" => found.quality = value.clamp(0, 2) as i32,
                "auto_photos" => found.auto_photos = value != 0,
                "auto_audio" => found.auto_audio = value != 0,
                "auto_videos" => found.auto_videos = value != 0,
                "auto_documents" => found.auto_documents = value != 0,
                "cards" => found.cards = value != 0,
                "camera" => found.camera = value != 0,
                "location" => found.location = value != 0,
                "microphone" => found.microphone = value != 0,
                "peek" => found.peek = value != 0,
                "private_view" => found.private_view = value != 0,
                "sound" => found.sound = value != 0,
                "mic" => found.mic = value as i32,
                "speaker" => found.speaker = value as i32,
                "webcam" => found.webcam = value as i32,
                "voice_calls" => found.voice_calls = value != 0,
                "video_calls" => found.video_calls = value != 0,
                "mini" => found.mini = value != 0,
                "less_echo" => found.less_echo = value != 0,
                "font" => found.font = value as i32,
                "text_size" => found.text_size = value.clamp(80, 160) as u32,
                _ => {}
            }
        }
        Ok(found)
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO settings (name, value) VALUES ('theme', ?1),
             ('notify', ?2), ('preview', ?3), ('enter_sends', ?4), ('keep_running', ?5),
             ('text_size', ?6), ('wallpaper', ?7), ('doodles', ?8), ('accent', ?9),
             ('language', ?10), ('shown_in', ?11), ('lock_after', ?12), ('sidebar', ?13),
             ('check_updates', ?14), ('own_emoji', ?15), ('font', ?16), ('tray', ?17),
             ('blink', ?18), ('zoom', ?19), ('camera', ?20), ('location', ?21),
             ('microphone', ?22), ('cards', ?23), ('quality', ?24),
             ('auto_photos', ?25), ('auto_audio', ?26), ('auto_videos', ?27),
             ('auto_documents', ?28), ('peek', ?29), ('mic', ?30), ('speaker', ?31),
             ('webcam', ?32), ('voice_calls', ?33), ('video_calls', ?34), ('mini', ?35),
             ('sound', ?36), ('less_echo', ?37), ('private_view', ?38)",
            params![
                s.theme as i64,
                s.notify,
                s.preview,
                s.enter_sends,
                s.keep_running,
                s.text_size,
                s.wallpaper,
                s.doodles,
                s.accent,
                s.language,
                s.shown_in,
                s.lock_after,
                s.sidebar,
                s.check_updates,
                s.own_emoji,
                s.font,
                s.tray,
                s.blink,
                s.zoom,
                s.camera,
                s.location,
                s.microphone,
                s.cards,
                s.quality,
                s.auto_photos,
                s.auto_audio,
                s.auto_videos,
                s.auto_documents,
                s.peek,
                s.mic,
                s.speaker,
                s.webcam,
                s.voice_calls,
                s.video_calls,
                s.mini,
                s.sound,
                s.less_echo,
                s.private_view
            ],
        )?;
        Ok(())
    }

    pub fn has_todo(&self, name: &str) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM todo WHERE name = ?1")?
            .exists([name])
    }

    pub fn todo_done(&self, name: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM todo WHERE name = ?1", [name])?;
        Ok(())
    }

    /// `until` is in Unix seconds; 0 turns the sound back on.
    pub fn set_muted(&self, chat: &str, until: i64) -> Result<()> {
        self.db.execute(
            "UPDATE chats SET muted_until = ?2 WHERE id = ?1",
            params![chat, until],
        )?;
        Ok(())
    }

    /// `since` is when it was pinned, in Unix seconds; 0 unpins it.
    pub fn set_pinned(&self, chat: &str, since: i64) -> Result<()> {
        self.db.execute(
            "UPDATE chats SET pinned = ?2 WHERE id = ?1",
            params![chat, since],
        )?;
        Ok(())
    }

    pub fn set_archived(&self, chat: &str, archived: bool) -> Result<()> {
        self.db.execute(
            "UPDATE chats SET archived = ?2 WHERE id = ?1",
            params![chat, archived],
        )?;
        Ok(())
    }

    pub fn set_chat_locked(&self, chat: &str, locked: bool) -> Result<()> {
        self.db
            .prepare_cached("UPDATE chats SET locked = ?2 WHERE id = ?1")?
            .execute(params![chat, locked])?;
        Ok(())
    }

    pub fn has_locked_chats(&self) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM chats WHERE locked")?
            .exists([])
    }

    pub fn is_archived(&self, chat: &str) -> Result<bool> {
        self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM chats WHERE id = ?1 AND archived)",
            [chat],
            |r| r.get(0),
        )
    }

    /// Returns whether that changed anything.
    pub fn set_marked(&self, chat: &str, marked: bool) -> Result<bool> {
        let n = self.db.execute(
            "UPDATE chats SET marked = ?2 WHERE id = ?1 AND marked <> ?2",
            params![chat, marked],
        )?;
        Ok(n == 1)
    }

    /// Lists a chat although it has no messages yet.
    pub fn start_chat(&self, id: &str) -> Result<()> {
        self.upsert_chat(id, "", false)?;
        self.db
            .execute("UPDATE chats SET started = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Pass an empty id for none.
    pub fn set_pinned_message(&self, chat: &str, id: &str) -> Result<()> {
        self.db.execute(
            "UPDATE chats SET pinned_message = ?2 WHERE id = ?1",
            params![chat, id],
        )?;
        Ok(())
    }

    /// Several messages can be pinned, and only the newest is shown: letting go of another
    /// one must not take it away.
    pub fn unpin_message(&self, chat: &str, id: &str) -> Result<bool> {
        let n = self.db.execute(
            "UPDATE chats SET pinned_message = '' WHERE id = ?1 AND pinned_message = ?2",
            params![chat, id],
        )?;
        Ok(n == 1)
    }

    pub fn row_of(&self, key: &MessageKey) -> Result<Option<i64>> {
        self.db
            .prepare_cached("SELECT row FROM messages WHERE chat = ?1 AND sender = ?2 AND id = ?3")?
            .query_row(params![key.chat, key.sender, key.id], |r| r.get(0))
            .optional()
    }

    pub fn add_poll(
        &self,
        key: &MessageKey,
        options: &[String],
        many: bool,
        secret: &[u8],
    ) -> Result<()> {
        if let Some(row) = self.row_of(key)? {
            self.db.execute(
                "INSERT OR IGNORE INTO polls (message, options, many, secret) VALUES (?1, ?2, ?3, ?4)",
                params![row, options.join(BETWEEN), many, secret],
            )?;
        }
        Ok(())
    }

    /// Turns a text into the question of a poll; for the demo.
    /// Turns a message into another kind; for the demo.
    pub fn make(&self, chat: &str, id: &str, kind: Kind) -> Result<()> {
        self.db.execute(
            "UPDATE messages SET kind = ?3 WHERE chat = ?1 AND id = ?2",
            params![chat, id, kind as i64],
        )?;
        Ok(())
    }

    /// The options and the secret.
    pub fn poll(&self, key: &MessageKey) -> Result<Option<(Vec<String>, Vec<u8>)>> {
        let Some(row) = self.row_of(key)? else {
            return Ok(None);
        };
        self.db
            .query_row(
                "SELECT options, secret FROM polls WHERE message = ?1",
                [row],
                |r| Ok((split(&r.get::<_, String>(0)?), r.get(1)?)),
            )
            .optional()
    }

    /// `voter` is empty for ourselves. A vote older than the one stored changes nothing.
    pub fn vote(
        &self,
        key: &MessageKey,
        voter: &str,
        options: &[String],
        time: i64,
    ) -> Result<bool> {
        let Some(row) = self.row_of(key)? else {
            return Ok(false);
        };
        let n = self.db.execute(
            "INSERT INTO votes (message, voter, options, time) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (message, voter) DO UPDATE SET options = excluded.options,
                 time = excluded.time WHERE excluded.time >= time",
            params![row, voter, options.join(BETWEEN), time],
        )?;
        Ok(n == 1)
    }

    pub fn set_preview(&self, key: &MessageKey, p: &Preview) -> Result<()> {
        if let Some(row) = self.row_of(key)? {
            self.db.execute(
                "INSERT OR IGNORE INTO previews
                     (message, title, text, url, width, height, picture, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    row, p.title, p.text, p.url, p.width, p.height, p.picture, p.source
                ],
            )?;
        }
        Ok(())
    }

    /// With its picture.
    pub fn preview(&self, row: i64) -> Result<Option<Preview>> {
        self.db
            .prepare_cached(
                "SELECT title, text, url, width, height, picture, source
                 FROM previews WHERE message = ?1",
            )?
            .query_row([row], |r| {
                Ok(Preview {
                    picture: r.get(5)?,
                    source: r.get(6)?,
                    ..read_preview(r)?
                })
            })
            .optional()
    }

    /// The sharper picture arrived.
    pub fn sharpen_preview(&self, row: i64, picture: &[u8]) -> Result<()> {
        self.db.execute(
            "UPDATE previews SET picture = ?2, source = x'' WHERE message = ?1",
            params![row, picture],
        )?;
        Ok(())
    }

    pub fn set_paper(&self, key: &MessageKey, paper: Paper) -> Result<()> {
        if let Some(row) = self.row_of(key)? {
            self.db.execute(
                "INSERT OR REPLACE INTO papers (message, color, font) VALUES (?1, ?2, ?3)",
                params![row, paper.color, paper.font],
            )?;
        }
        Ok(())
    }

    /// Remembers that we looked at a status. False if we already had, or it is gone.
    pub fn see_status(&self, id: &str) -> Result<bool> {
        let n = self
            .db
            .prepare_cached(
                "UPDATE messages SET status = ?3 WHERE chat = ?1 AND id = ?2 AND sender <> ''
             AND status < ?3",
            )?
            .execute(params![STATUS, id, Status::Read as i64])?;
        Ok(n > 0)
    }

    /// Who read one of our messages, as far as they let us know.
    pub fn viewers(&self, row: i64) -> Result<Vec<Mention>> {
        let mut query = self.db.prepare_cached(
            "SELECT person FROM receipts WHERE message = ?1 AND status >= ?2 AND person <> ''",
        )?;
        let people = query
            .query_map(params![row, Status::Read as i64], |r| r.get(0))?
            .collect::<Result<Vec<String>>>()?;
        let mut found = Vec::new();
        for address in people {
            let name = self.person_name(&address)?;
            found.push(Mention { address, name });
        }
        found.sort_by_cached_key(|p| p.name.to_lowercase());
        Ok(found)
    }

    /// Everybody who reacted, those with the most common emoji first and we before others.
    pub fn reactions(&self, row: i64) -> Result<Vec<(String, Mention)>> {
        let mut query = self.db.prepare_cached(
            "SELECT emoji, sender FROM reactions r WHERE message = ?1
             ORDER BY (SELECT count(*) FROM reactions o
                       WHERE o.message = r.message AND o.emoji = r.emoji) DESC,
                 emoji, sender <> ''",
        )?;
        let found = query
            .query_map([row], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<(String, String)>>>()?;
        let named = found.into_iter().map(|(emoji, address)| {
            let name = match address.as_str() {
                "" => String::new(),
                other => self.person_name(other)?,
            };
            Ok((emoji, Mention { address, name }))
        });
        named.collect()
    }

    /// Files in a chat, newest first.
    pub fn shared(&self, chat: &str) -> Result<Vec<Message>> {
        self.select(
            "m.chat = ?1 AND m.revoked = 0 AND (a.message IS NOT NULL AND m.kind IN (?2, ?3, ?4)
                 OR m.body LIKE '%http://%' OR m.body LIKE '%https://%')
             ORDER BY m.timestamp DESC, m.row DESC LIMIT 1000",
            params![
                chat,
                Kind::Image as i64,
                Kind::Video as i64,
                Kind::Document as i64
            ],
        )
    }

    /// The photo at this place, after the one before and followed by the one after it.
    pub fn beside(&self, chat: &str, at: Cursor) -> Result<Vec<Message>> {
        let photo = "m.chat = ?1 AND m.kind = ?2 AND m.revoked = 0 AND (m.timestamp, m.row)";
        let one = |side: &str, order: &str| {
            self.select(
                &format!(
                    "{photo} {side} (?3, ?4) ORDER BY m.timestamp {order}, m.row {order} LIMIT 1"
                ),
                params![chat, Kind::Image as i64, at.timestamp, at.row],
            )
        };
        let mut found = one("<", "DESC")?;
        found.extend(one("=", "ASC")?);
        found.extend(one(">", "ASC")?);
        Ok(found)
    }

    /// Saved stickers, the latest first.
    pub fn saved_stickers(&self) -> Result<Vec<Kept>> {
        self.db
            .prepare_cached(
                // Phones tell of a favourite neither whether it moves nor of its sound.
                "SELECT m.row, a.hash, a.sounds,
                     (SELECT max(b.moves) FROM media b WHERE b.hash = a.hash AND b.hash <> ''),
                     a.feel
             FROM messages m JOIN media a ON a.message = m.row
             WHERE m.chat = ?1 ORDER BY m.timestamp DESC, m.row DESC LIMIT 500",
            )?
            .query_map([STICKERS], read_kept)?
            .collect()
    }

    /// Stickers we sent, the latest first and each only once.
    pub fn used_stickers(&self) -> Result<Vec<Kept>> {
        self.db
            .prepare_cached(
                "SELECT max(m.row), a.hash, a.sounds, max(a.moves), a.feel FROM messages m
             JOIN media a ON a.message = m.row
             WHERE a.hash <> '' AND m.sender = '' AND m.chat <> ?1 AND m.kind = ?2
                 AND m.revoked = 0 AND a.source <> x''
             GROUP BY a.hash ORDER BY max(m.timestamp) DESC LIMIT 24",
            )?
            .query_map(params![STICKERS, Kind::Sticker as i64], read_kept)?
            .collect()
    }

    /// Stickers others sent in chats after `since`, the latest first and each only once.
    pub fn received_stickers(&self, since: i64) -> Result<Vec<Kept>> {
        self.db
            .prepare_cached(
                "SELECT max(m.row), a.hash, a.sounds, max(a.moves), a.feel FROM messages m
             JOIN media a ON a.message = m.row
             WHERE a.hash <> '' AND m.sender <> '' AND m.chat <> ?1 AND m.kind = ?2
                 AND m.revoked = 0 AND m.timestamp > ?3 AND a.source <> x''
             GROUP BY a.hash ORDER BY max(m.timestamp) DESC LIMIT 400",
            )?
            .query_map(params![STATUS, Kind::Sticker as i64, since], read_kept)?
            .collect()
    }

    /// All stickers whose files are here, the latest first, each once and with its file.
    pub fn sticker_files(&self) -> Result<Vec<(Kept, String)>> {
        self.db
            .prepare_cached(
                "SELECT max(m.row), a.hash, a.sounds, max(a.moves), a.feel, a.file
             FROM media a JOIN messages m ON m.row = a.message
             WHERE a.hash <> '' AND a.file <> '' AND m.revoked = 0
             GROUP BY a.hash ORDER BY max(m.timestamp) DESC LIMIT 1500",
            )?
            .query_map([], |r| Ok((read_kept(r)?, r.get(5)?)))?
            .collect()
    }

    /// Gives saved stickers the sound that the same one has in a newer message.
    /// Returns whether there were any.
    pub fn complete_stickers(&self) -> Result<bool> {
        let changed = self
            .db
            .prepare_cached(
                "UPDATE media SET (source, seconds, sounds) =
                 (SELECT b.source, b.seconds, 1 FROM media b JOIN messages n ON n.row = b.message
                  WHERE b.hash = media.hash AND b.sounds AND b.source <> x'' AND n.chat <> ?1
                  ORDER BY n.timestamp DESC LIMIT 1)
             WHERE message IN
                 (SELECT m.row FROM messages m JOIN media a ON a.message = m.row
                  WHERE m.chat = ?1 AND NOT a.sounds AND a.hash <> '' AND EXISTS
                      (SELECT 1 FROM media b JOIN messages n ON n.row = b.message
                       WHERE b.hash = a.hash AND b.sounds AND b.source <> x''
                           AND n.chat <> ?1 AND n.timestamp >= m.timestamp))",
            )?
            .execute([STICKERS])?;
        Ok(changed > 0)
    }

    /// Saves a sticker, or moves it to the front. `None` if it was saved before.
    pub fn save_sticker(&self, media: Media, now: i64) -> Result<Option<i64>> {
        self.upsert_chat(STICKERS, "", false)?;
        let key = MessageKey {
            chat: STICKERS.into(),
            sender: String::new(),
            id: media.sticker.hash.clone(),
        };
        let new = self.insert_message(&NewMessage {
            key: key.clone(),
            timestamp: now,
            kind: Kind::Sticker,
            body: String::new(),
            quoted_id: None,
            status: Status::Read,
            address: String::new(),
            mentions: vec![],
            forwarded: false,
            expires_at: None,
            media: Some(media),
        })?;
        Ok(if new { self.row_of(&key)? } else { None })
    }

    pub fn forget_sticker(&self, hash: &str) -> Result<bool> {
        let n = self.db.execute(
            "DELETE FROM messages WHERE chat = ?1 AND id = ?2",
            [STICKERS, hash],
        )?;
        Ok(n == 1)
    }

    /// Where WhatsApp has the file of a saved sticker now.
    pub fn sticker_uploaded(&self, hash: &str, source: &[u8]) -> Result<()> {
        self.db.execute(
            "UPDATE media SET source = ?3 WHERE hash = ?2 AND hash <> ''
                 AND message = (SELECT row FROM messages WHERE chat = ?1 AND id = ?2)",
            params![STICKERS, hash, source],
        )?;
        Ok(())
    }

    /// Stickers from before their hashes were stored: row and source.
    pub fn unhashed(&self) -> Result<Vec<(i64, Vec<u8>)>> {
        self.db
            .prepare_cached(
                "SELECT m.row, a.source FROM messages m JOIN media a ON a.message = m.row
             WHERE m.kind = ?1 AND a.hash = '' AND a.source <> x''",
            )?
            .query_map([Kind::Sticker as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// Stickers of which nobody has looked yet what they stand for: hash and file.
    pub fn unfelt(&self) -> Result<Vec<(String, String)>> {
        self.db
            .prepare_cached(
                "SELECT hash, max(file) FROM media
             WHERE hash <> '' AND feel = '' AND (file <> '' OR source <> x'')
             GROUP BY hash LIMIT 2000",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// What a message says about this sticker; empty if none does.
    pub fn source_of(&self, hash: &str) -> Result<Vec<u8>> {
        self.db
            .prepare_cached(
                "SELECT coalesce(max(source), x'') FROM media WHERE hash = ?1 AND hash <> ''",
            )?
            .query_row([hash], |r| r.get(0))
    }

    pub fn set_feel(&self, hash: &str, feel: &str) -> Result<()> {
        self.db
            .prepare_cached("UPDATE media SET feel = ?2 WHERE hash = ?1 AND hash <> ''")?
            .execute([hash, feel])?;
        Ok(())
    }

    /// Later news about the same call replace earlier ones, but not with less.
    pub fn add_call(&self, c: &PastCall) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT INTO calls (id, chat, mine, video, started, seconds, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (id) DO UPDATE SET chat = excluded.chat, mine = excluded.mine,
                 video = max(video, excluded.video), seconds = max(seconds, excluded.seconds),
                 outcome = CASE WHEN max(seconds, excluded.seconds) > 0 THEN 0
                     ELSE excluded.outcome END",
            )?
            .execute(params![
                c.id,
                self.canonical(&c.chat)?,
                c.mine,
                c.video,
                c.started,
                c.seconds,
                c.outcome as i64
            ])?;
        Ok(())
    }

    /// Where a call was noted down.
    pub fn call_chat(&self, id: &str) -> Result<Option<String>> {
        self.db
            .prepare_cached("SELECT chat FROM calls WHERE id = ?1")?
            .query_row([id], |r| r.get(0))
            .optional()
    }

    /// How many calls were missed since [`Self::calls_seen`].
    pub fn missed_calls(&self) -> Result<u32> {
        self.db.query_row(
            "SELECT count(*) FROM calls WHERE mine = 0 AND outcome = 1 AND started >
             (SELECT coalesce(max(value), 0) FROM settings WHERE name = 'calls_seen')",
            [],
            |r| r.get(0),
        )
    }

    pub fn calls_seen(&self) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO settings (name, value) VALUES ('calls_seen', unixepoch())",
            [],
        )?;
        Ok(())
    }

    pub fn set_favorite(&self, chat: &str, on: bool) -> Result<()> {
        self.db.execute(
            match on {
                true => "INSERT OR IGNORE INTO favorites (chat) VALUES (?1)",
                false => "DELETE FROM favorites WHERE chat = ?1",
            },
            [chat],
        )?;
        Ok(())
    }

    /// Ids and names, by name.
    pub fn favorites(&self) -> Result<Vec<(String, String)>> {
        let ids: Vec<String> = self
            .db
            .prepare_cached("SELECT chat FROM favorites")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_>>()?;
        let named = |id: String| self.person_name(&id).map(|name| (id, name));
        let mut found = ids.into_iter().map(named).collect::<Result<Vec<_>>>()?;
        found.sort_by_cached_key(|(_, name)| name.to_lowercase());
        Ok(found)
    }

    /// The latest first.
    pub fn calls(&self) -> Result<Vec<PastCall>> {
        let mut calls = self
            .db
            .prepare_cached(
                "SELECT id, chat, mine, video, started, seconds, outcome FROM calls
             ORDER BY started DESC LIMIT 500",
            )?
            .query_map([], |r| {
                Ok(PastCall {
                    id: r.get(0)?,
                    chat: r.get(1)?,
                    name: String::new(),
                    mine: r.get(2)?,
                    video: r.get(3)?,
                    started: r.get(4)?,
                    seconds: r.get(5)?,
                    outcome: match r.get(6)? {
                        1 => Outcome::Missed,
                        2 => Outcome::Declined,
                        _ => Outcome::Answered,
                    },
                })
            })?
            .collect::<Result<Vec<_>>>()?;
        for call in &mut calls {
            call.name = match call.chat.ends_with("@g.us") {
                true => self.chat_name(&call.chat)?,
                false => self.person_name(&call.chat)?,
            };
        }
        Ok(calls)
    }

    pub fn describe_sticker(&self, row: i64, sticker: &Sticker) -> Result<()> {
        self.db
            .prepare_cached(
                "UPDATE media SET hash = ?2, moves = ?3, sounds = ?4 WHERE message = ?1",
            )?
            .execute(params![row, sticker.hash, sticker.moves, sticker.sounds])?;
        Ok(())
    }

    /// Where the sound of a sticker is; empty to have it downloaded again. Returns false if
    /// the message is gone, or already has one.
    pub fn set_sound(&self, row: i64, file: &str) -> Result<bool> {
        let n = self.db.execute(
            "UPDATE media SET sound = ?2 WHERE message = ?1 AND (sound = '' OR ?2 = '')",
            params![row, file],
        )?;
        Ok(n == 1)
    }

    pub fn use_emoji(&self, emoji: &str, now: i64) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO emoji (emoji, used) VALUES (?1, ?2)",
            params![emoji, now],
        )?;
        self.db.execute(
            "DELETE FROM emoji WHERE emoji NOT IN
                 (SELECT emoji FROM emoji ORDER BY used DESC LIMIT 36)",
            [],
        )?;
        Ok(())
    }

    /// The latest first.
    pub fn used_emoji(&self) -> Result<Vec<String>> {
        self.db
            .prepare_cached("SELECT emoji FROM emoji ORDER BY used DESC, emoji")?
            .query_map([], |r| r.get(0))?
            .collect()
    }

    pub fn set_place(&self, key: &MessageKey, place: Place) -> Result<()> {
        if let Some(row) = self.row_of(key)? {
            self.db.execute(
                "INSERT INTO places (message, north, east) VALUES (?1, ?2, ?3)
                 ON CONFLICT (message) DO UPDATE SET north = excluded.north, east = excluded.east",
                params![row, place.north, place.east],
            )?;
        }
        Ok(())
    }

    /// Keeps a drawing of the map there. Does nothing if the message is about no place.
    pub fn set_map(&self, row: i64, jpeg: &[u8]) -> Result<()> {
        self.db.execute(
            "UPDATE places SET map = ?2 WHERE message = ?1",
            params![row, jpeg],
        )?;
        Ok(())
    }

    /// Empty if there is none yet; `None` if the message is about no place.
    pub fn map(&self, row: i64) -> Result<Option<Vec<u8>>> {
        self.db
            .prepare_cached("SELECT map FROM places WHERE message = ?1")?
            .query_row([row], |r| r.get(0))
            .optional()
    }

    pub fn place(&self, row: i64) -> Result<Option<Place>> {
        self.db
            .prepare_cached("SELECT north, east FROM places WHERE message = ?1")?
            .query_row([row], |r| {
                Ok(Place {
                    north: r.get(0)?,
                    east: r.get(1)?,
                })
            })
            .optional()
    }

    /// Returns whether this was news. `parent` is the community the group belongs to.
    pub fn set_community(&self, chat: &str, parent: &str, community: Community) -> Result<bool> {
        let n = self
            .db
            .prepare_cached(
                "UPDATE chats SET parent = ?2, community = ?3
             WHERE id = ?1 AND (parent <> ?2 OR community <> ?3)",
            )?
            .execute(params![chat, parent, community as i64])?;
        Ok(n == 1)
    }

    pub fn channels(&self) -> Result<Vec<String>> {
        self.db
            .prepare_cached("SELECT id FROM chats WHERE id LIKE '%@newsletter'")?
            .query_map([], |r| r.get(0))?
            .collect()
    }

    /// Everybody in the address book.
    pub fn contacts(&self) -> Result<Vec<String>> {
        self.db
            .prepare_cached(
                "SELECT id FROM people WHERE name <> '' AND id LIKE '%@s.whatsapp.net'",
            )?
            .query_map([], |r| r.get(0))?
            .collect()
    }

    /// The other ids of `pn`.
    pub fn hidden_ids(&self, pn: &str) -> Result<Vec<String>> {
        self.db
            .prepare_cached("SELECT lid FROM aliases WHERE pn = ?1")?
            .query_map([pn], |r| r.get(0))?
            .collect()
    }

    fn poll_of(&self, row: i64) -> Result<Option<Poll>> {
        let mut query = self
            .db
            .prepare_cached("SELECT options, many FROM polls WHERE message = ?1")?;
        let found = query
            .query_row([row], |r| Ok((split(&r.get::<_, String>(0)?), r.get(1)?)))
            .optional()?;
        let Some((names, many)) = found else {
            return Ok(None);
        };
        let new = |name| PollOption {
            name,
            ..PollOption::default()
        };
        let mut options: Vec<PollOption> = names.into_iter().map(new).collect();
        let mut votes = self.db.prepare_cached(
            "SELECT voter, options FROM votes WHERE message = ?1 ORDER BY time DESC",
        )?;
        let mut votes = votes.query([row])?;
        while let Some(vote) = votes.next()? {
            let voter: String = vote.get(0)?;
            let mine = voter.is_empty();
            let voter = Mention {
                name: if mine {
                    String::new()
                } else {
                    self.person_name(&voter)?
                },
                address: voter,
            };
            for chosen in split(&vote.get::<_, String>(1)?) {
                if let Some(option) = options.iter_mut().find(|o| o.name == chosen) {
                    option.votes += 1;
                    option.mine |= mine;
                    if !mine {
                        option.voters.push(voter.clone());
                    }
                }
            }
        }
        Ok(Some(Poll { options, many }))
    }

    /// A star of a message that has not arrived is kept for it.
    pub fn set_starred(&self, key: &MessageKey, starred: bool) -> Result<bool> {
        let n = self
            .db
            .prepare_cached(
                "UPDATE messages SET starred = ?4 WHERE chat = ?1 AND sender = ?2 AND id = ?3",
            )?
            .execute(params![key.chat, key.sender, key.id, starred])?;
        if n == 1 {
            return Ok(true);
        }
        let kept = match starred {
            true => "INSERT OR IGNORE INTO stars (chat, id) VALUES (?1, ?2)",
            false => "DELETE FROM stars WHERE chat = ?1 AND id = ?2",
        };
        self.db
            .prepare_cached(kept)?
            .execute([&key.chat, &key.id])?;
        Ok(false)
    }

    /// Newest first; of one chat, or of all.
    pub fn starred(&self, chat: Option<&str>) -> Result<Vec<Message>> {
        self.select(
            "m.starred AND m.revoked = 0 AND (m.chat = ?1 OR ?1 IS NULL
                 AND m.chat NOT IN (SELECT id FROM chats WHERE locked))
             ORDER BY m.timestamp DESC, m.row DESC LIMIT 1000",
            [chat],
        )
    }

    /// How many messages with a star are only on the phone.
    pub fn stars_elsewhere(&self, chat: Option<&str>) -> Result<u32> {
        self.db.query_row(
            "SELECT count(*) FROM stars WHERE ?1 IS NULL OR chat = ?1",
            [chat],
            |r| r.get(0),
        )
    }

    /// People in the address book whose name or number contains `query`.
    pub fn find_people(&self, query: &str) -> Result<Vec<Mention>> {
        let number = crate::view::digits_in(query);
        let query = number.as_deref().unwrap_or(query);
        // Compared as plain text: LIKE would treat % and _ in the query as wildcards.
        self.db
            .prepare_cached(
                "SELECT id, coalesce(nullif(name, ''), '~' || push) AS shown FROM people
             WHERE id LIKE '%@s.whatsapp.net' AND (name <> '' OR push <> '')
                 -- Of those not saved, only whom we have a chat with.
                 AND (name <> '' OR id IN (SELECT chat FROM messages))
                 AND (instr(lower(shown), lower(?1)) OR instr(id, ?1))
             ORDER BY name = '', shown COLLATE NOCASE LIMIT 300",
            )?
            .query_map([query], |r| {
                Ok(Mention {
                    address: r.get(0)?,
                    name: r.get(1)?,
                })
            })?
            .collect()
    }

    pub fn is_muted(&self, chat: &str, now: i64) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM chats WHERE id = ?1 AND muted_until > ?2")?
            .exists(params![chat, now])
    }

    /// Stores a live incoming message and counts it as unread, once.
    pub fn receive_message(&self, m: &NewMessage) -> Result<bool> {
        let known = self
            .db
            .prepare_cached("SELECT 1 FROM messages WHERE chat = ?1 AND sender = ?2 AND id = ?3")?
            .exists([&m.key.chat, &m.key.sender, &m.key.id])?;
        let new = self.insert_message(m)?;
        if new && !known && !m.key.from_me() {
            if self.read_before(&m.key.id)? {
                // Already read on another device, and so is what came before it.
                self.read_elsewhere(&m.key.chat, std::slice::from_ref(&m.key.id))?;
            } else {
                self.db.execute(
                    "UPDATE chats SET unread = unread + 1 WHERE id = ?1",
                    [&m.key.chat],
                )?;
            }
        }
        Ok(new)
    }

    /// This message answers a status.
    pub fn mark_status_reply(&self, key: &MessageKey) -> Result<()> {
        self.db
            .prepare_cached(
                "UPDATE messages SET to_status = 1 WHERE chat = ?1 AND sender = ?2 AND id = ?3",
            )?
            .execute([&key.chat, &key.sender, &key.id])?;
        Ok(())
    }

    pub fn unread(&self, chat: &str) -> Result<u32> {
        self.db
            .prepare_cached("SELECT unread FROM chats WHERE id = ?1")?
            .query_row([chat], |r| r.get(0))
            .optional()
            .map(Option::unwrap_or_default)
    }

    pub fn set_unread(&self, chat: &str, unread: u32) -> Result<()> {
        self.db.execute(
            "UPDATE chats SET unread = ?2 WHERE id = ?1",
            params![chat, unread],
        )?;
        Ok(())
    }

    pub fn set_draft(&self, chat: &str, text: &str, mentions: &[Mention]) -> Result<()> {
        let mentions = mentions.iter().map(|m| {
            let name = m.name.replace(['\t', '\n'], " ");
            format!("{}\t{name}", m.address)
        });
        let mentions: Vec<_> = mentions.collect();
        self.db.execute(
            "UPDATE chats SET draft = ?2, draft_mentions = ?3 WHERE id = ?1",
            params![chat, text, mentions.join("\n")],
        )?;
        Ok(())
    }

    /// Whether we are among those a message mentions, by their addresses.
    fn names_us(&self, mentions: &str) -> bool {
        let mut mentions = mentions.split_whitespace();
        mentions.any(|m| m == EVERYONE || self.is_me(m))
    }

    /// Which of the newest `unread` messages from others mention us, oldest first.
    fn tags(&self, chat: &str, unread: u32) -> Result<Vec<Cursor>> {
        let mut found = self
            .db
            .prepare_cached(
                "SELECT timestamp, row, mentions FROM (SELECT timestamp, row, mentions
                     FROM messages WHERE chat = ?1 AND sender <> ''
                     ORDER BY timestamp DESC, row DESC LIMIT ?2) WHERE mentions <> ''",
            )?
            .query_map(params![chat, unread], |r| {
                let (timestamp, row) = (r.get(0)?, r.get(1)?);
                Ok((Cursor { timestamp, row }, r.get::<_, String>(2)?))
            })?
            .collect::<Result<Vec<_>>>()?;
        found.retain(|(_, mentions)| self.names_us(mentions));
        Ok(found.into_iter().rev().map(|f| f.0).collect())
    }

    /// Marks the chat read here and queues its read receipts. Returns whether it was unread.
    pub fn mark_read(&self, chat: &str) -> Result<bool> {
        let n = self.db.execute(
            "UPDATE chats SET unsent_reads = unsent_reads + unread, unread = 0
             WHERE id = ?1 AND unread > 0",
            [chat],
        )?;
        Ok(n == 1)
    }

    pub fn unsent_reads(&self) -> Result<Vec<UnsentReads>> {
        let mut chats = self
            .db
            .prepare_cached("SELECT id, unsent_reads, unread FROM chats WHERE unsent_reads > 0")?;
        let mut messages = self.db.prepare_cached(
            "SELECT address, id FROM messages WHERE chat = ?1 AND sender <> '' AND kind <> 8
             ORDER BY timestamp DESC, row DESC LIMIT ?2 OFFSET ?3",
        )?;
        let chats = chats
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<(String, u32, u32)>>>()?;
        chats
            .into_iter()
            .map(|(chat, count, unread)| {
                let mut by_sender: Vec<(String, Vec<String>)> = Vec::new();
                let mut rows = messages.query(params![chat, count, unread])?;
                while let Some(r) = rows.next()? {
                    let (address, id) = (r.get::<_, String>(0)?, r.get(1)?);
                    match by_sender.iter_mut().find(|(a, _)| *a == address) {
                        Some((_, ids)) => ids.push(id),
                        None => by_sender.push((address, vec![id])),
                    }
                }
                Ok(UnsentReads {
                    chat,
                    count,
                    by_sender,
                })
            })
            .collect()
    }

    pub fn reads_sent(&self, chat: &str, count: u32) -> Result<()> {
        self.db.execute(
            "UPDATE chats SET unsent_reads = max(0, unsent_reads - ?2) WHERE id = ?1",
            params![chat, count],
        )?;
        Ok(())
    }

    /// Another of our devices read these messages: only newer ones are still unread.
    pub fn read_elsewhere(&self, chat: &str, ids: &[String]) -> Result<bool> {
        let mut changed = false;
        for id in ids {
            self.remember_read(chat, id)?;
            changed |= self
                .db
                .prepare_cached(
                    "UPDATE chats SET unread = min(unread, (SELECT count(*) FROM messages m
                     JOIN messages r ON r.chat = m.chat AND r.id = ?2
                     WHERE m.chat = ?1 AND m.sender <> ''
                         AND (m.timestamp, m.row) > (r.timestamp, r.row)))
                 WHERE id = ?1 AND unread > 0
                     AND EXISTS (SELECT 1 FROM messages WHERE chat = ?1 AND id = ?2)",
                )?
                .execute([chat, id])?
                == 1;
        }
        Ok(changed)
    }

    /// Another of our devices looked at this status. Whether it was new to us here.
    pub fn seen_elsewhere(&self, id: &str) -> Result<bool> {
        self.remember_read(STATUS, id)?;
        // Nobody has to be told by us any more.
        self.view_sent(id)?;
        self.see_status(id)
    }

    /// Keeps the id of a message that was read before it arrived here.
    fn remember_read(&self, chat: &str, id: &str) -> Result<()> {
        let here = self
            .db
            .prepare_cached("SELECT 1 FROM messages WHERE chat = ?1 AND id = ?2")?
            .exists([chat, id])?;
        if !here {
            self.db
                .prepare_cached("INSERT OR REPLACE INTO reads (id, at) VALUES (?1, unixepoch())")?
                .execute([id])?;
            // What has not come within a month will not come.
            self.db
                .prepare_cached("DELETE FROM reads WHERE at < unixepoch() - 2592000")?
                .execute([])?;
        }
        Ok(())
    }

    fn read_before(&self, id: &str) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM reads WHERE id = ?1")?
            .exists([id])
    }

    /// Keeps a status we looked at until its author has been told.
    pub fn queue_view(&self, id: &str, author: &str) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT OR REPLACE INTO views (id, author, at) VALUES (?1, ?2, unixepoch())",
            )?
            .execute([id, author])?;
        Ok(())
    }

    /// The statuses whose authors are still to be told: (id, author).
    pub fn unsent_views(&self) -> Result<Vec<(String, String)>> {
        // After a day the status is gone.
        self.db
            .execute("DELETE FROM views WHERE at < unixepoch() - 86400", [])?;
        self.db
            .prepare_cached("SELECT id, author FROM views ORDER BY at, id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    pub fn view_sent(&self, id: &str) -> Result<()> {
        self.db
            .prepare_cached("DELETE FROM views WHERE id = ?1")?
            .execute([id])?;
        Ok(())
    }

    /// Updates one of our own messages and returns its chat if that changed anything.
    /// Receipts can arrive out of order, so a status only moves forward; `Failed`
    /// applies only while the message is still pending.
    pub fn set_status(&self, id: &str, status: Status) -> Result<Option<String>> {
        self.db
            .prepare_cached(
                "UPDATE messages SET status = ?2 WHERE sender = '' AND id = ?1
             AND CASE WHEN ?2 < 0 THEN status = 0 ELSE status < ?2 END RETURNING chat",
            )?
            .query_row(params![id, status as i64], |r| r.get(0))
            .optional()
    }

    /// A receipt from one group member. The message counts as delivered or read only
    /// once that is true for every member.
    pub fn group_receipt(&self, id: &str, person: &str, status: Status) -> Result<Option<String>> {
        let found: Option<(i64, u32)> = self
            .db
            .prepare_cached(
                "SELECT m.row, c.members FROM messages m JOIN chats c ON c.id = m.chat
             WHERE m.sender = '' AND m.id = ?1",
            )?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((row, members)) = found else {
            return Ok(None);
        };
        self.db
            .prepare_cached(
                "INSERT INTO receipts (message, person, status) VALUES (?1, ?2, ?3)
             ON CONFLICT (message, person) DO UPDATE SET status = max(status, excluded.status)",
            )?
            .execute(params![row, person, status as i64])?;
        let (delivered, read): (u32, u32) = self
            .db
            .prepare_cached(
                "SELECT count(*), count(*) FILTER (WHERE status >= 3) FROM receipts
             WHERE message = ?1",
            )?
            .query_row([row], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let others = members.saturating_sub(1);
        match others {
            0 => Ok(None),
            n if read >= n => self.set_status(id, Status::Read),
            n if delivered >= n => self.set_status(id, Status::Delivered),
            _ => Ok(None),
        }
    }

    /// Our messages that WhatsApp has not accepted yet, oldest first.
    pub fn pending(&self) -> Result<Vec<Message>> {
        self.select(
            "m.status = 0 AND m.sender = '' ORDER BY m.timestamp, m.row",
            [],
        )
    }

    /// What one of our own messages replies to.
    pub fn quoted_id(&self, id: &str) -> Result<Option<String>> {
        let found = self
            .db
            .prepare_cached("SELECT quoted_id FROM messages WHERE sender = '' AND id = ?1")?
            .query_row([id], |r| r.get(0))
            .optional()?;
        Ok(found.flatten())
    }

    /// Queues a failed message again.
    pub fn retry(&self, id: &str) -> Result<bool> {
        let n = self.db.execute(
            "UPDATE messages SET status = 0 WHERE sender = '' AND id = ?1 AND status = -1",
            [id],
        )?;
        Ok(n == 1)
    }

    pub fn message(&self, key: &MessageKey) -> Result<Option<Message>> {
        let found = self.select(
            "m.chat = ?1 AND m.sender = ?2 AND m.id = ?3",
            [&key.chat, &key.sender, &key.id],
        )?;
        Ok(found.into_iter().next())
    }

    /// The first message with this id, when its sender is not known.
    pub fn message_by_id(&self, chat: &str, id: &str) -> Result<Option<Message>> {
        let found = self.select("m.chat = ?1 AND m.id = ?2 LIMIT 1", [chat, id])?;
        Ok(found.into_iter().next())
    }

    pub fn message_at(&self, row: i64) -> Result<Option<Message>> {
        Ok(self.select("m.row = ?1", [row])?.into_iter().next())
    }

    pub fn delete_message(&self, key: &MessageKey) -> Result<bool> {
        let n = self.db.execute(
            "DELETE FROM messages WHERE chat = ?1 AND sender = ?2 AND id = ?3",
            [&key.chat, &key.sender, &key.id],
        )?;
        Ok(n == 1)
    }

    pub fn clear_chat(&self, chat: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM messages WHERE chat = ?1", [chat])?;
        self.db
            .execute("DELETE FROM stars WHERE chat = ?1", [chat])?;
        self.db.execute(
            "UPDATE chats SET unread = 0, unsent_reads = 0 WHERE id = ?1",
            [chat],
        )?;
        Ok(())
    }

    pub fn delete_chat(&self, chat: &str) -> Result<()> {
        self.db.execute("DELETE FROM chats WHERE id = ?1", [chat])?;
        Ok(())
    }

    /// Deletes disappearing messages whose time is up and returns the chats they were in.
    pub fn purge_expired(&self, now: i64) -> Result<Vec<String>> {
        let mut chats = self
            .db
            .prepare_cached("DELETE FROM messages WHERE expires_at <= ?1 RETURNING chat")?
            .query_map([now], |r| r.get(0))?
            .collect::<Result<Vec<String>>>()?;
        chats.sort();
        chats.dedup();
        Ok(chats)
    }

    /// `key.sender` must be who sent the edit, so nobody can edit another person's message.
    pub fn edit_message(&self, key: &MessageKey, body: &str, mentions: &[String]) -> Result<bool> {
        let n = self.db.execute(
            // What could not be read and now has words is text.
            "UPDATE messages SET body = ?4, mentions = ?5, edited = 1,
                 kind = CASE WHEN kind = ?6 AND ?4 <> '' THEN ?7 ELSE kind END
             WHERE chat = ?1 AND sender = ?2 AND id = ?3 AND revoked = 0",
            params![
                key.chat,
                key.sender,
                key.id,
                body,
                mentions.join(" "),
                Kind::Unsupported as i64,
                Kind::Text as i64
            ],
        )?;
        Ok(n == 1)
    }

    /// Erases the text and file and keeps a "deleted" marker.
    pub fn revoke_message(&self, key: &MessageKey) -> Result<bool> {
        self.db.execute(
            "DELETE FROM media WHERE message =
                 (SELECT row FROM messages WHERE chat = ?1 AND sender = ?2 AND id = ?3)",
            params![key.chat, key.sender, key.id],
        )?;
        let n = self.db.execute(
            "UPDATE messages SET body = '', mentions = '', revoked = 1, starred = 0 WHERE chat = ?1 AND sender = ?2 AND id = ?3",
            params![key.chat, key.sender, key.id],
        )?;
        Ok(n == 1)
    }

    /// One reaction per person; an empty emoji removes it.
    pub fn react(&self, target: &MessageKey, sender: &str, emoji: &str) -> Result<bool> {
        let row: Option<i64> = self
            .db
            .query_row(
                "SELECT row FROM messages WHERE chat = ?1 AND sender = ?2 AND id = ?3",
                params![target.chat, target.sender, target.id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(row) = row else { return Ok(false) };
        if emoji.is_empty() {
            self.db.execute(
                "DELETE FROM reactions WHERE message = ?1 AND sender = ?2",
                params![row, sender],
            )?;
        } else {
            self.db.execute(
                "INSERT INTO reactions (message, sender, emoji) VALUES (?1, ?2, ?3)
                 ON CONFLICT (message, sender) DO UPDATE SET emoji = excluded.emoji",
                params![row, sender, emoji],
            )?;
        }
        Ok(true)
    }

    /// The reaction of this sender; empty without one.
    pub fn reaction(&self, target: &MessageKey, sender: &str) -> Result<String> {
        let found = self
            .db
            .query_row(
                "SELECT emoji FROM reactions WHERE sender = ?4 AND message =
                     (SELECT row FROM messages WHERE chat = ?1 AND sender = ?2 AND id = ?3)",
                params![target.chat, target.sender, target.id, sender],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.unwrap_or_default())
    }

    /// When the newest message in the chat was sent; 0 without messages.
    pub fn newest(&self, chat: &str) -> Result<i64> {
        self.db
            .prepare_cached("SELECT coalesce(max(timestamp), 0) FROM messages WHERE chat = ?1")?
            .query_row([chat], |r| r.get(0))
    }

    /// Corrects one of our own messages to the time WhatsApp recorded.
    pub fn set_time(&self, id: &str, timestamp: i64) -> Result<Option<String>> {
        self.db
            .prepare_cached(
                "UPDATE messages SET timestamp = ?2 WHERE sender = '' AND id = ?1
             AND timestamp <> ?2 RETURNING chat",
            )?
            .query_row(params![id, timestamp], |r| r.get(0))
            .optional()
    }

    /// Everyone who has written in this chat, by the address they last used.
    pub fn senders(&self, chat: &str) -> Result<Vec<Mention>> {
        let mut senders = self.db.prepare_cached(
            "SELECT sender, address, max(row) FROM messages
             WHERE chat = ?1 AND sender <> '' GROUP BY sender",
        )?;
        let mut found = senders
            .query_map([chat], |r| Ok((r.get(0)?, r.get(1)?)))?
            .map(|r| {
                let (id, address): (String, String) = r?;
                Ok(Mention {
                    address,
                    name: self.person_name(&id)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        found.sort_by_cached_key(|m| m.name.to_lowercase());
        Ok(found)
    }

    /// Whether it is known who is in the group, not just how many.
    pub fn has_member_list(&self, chat: &str) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM members WHERE chat = ?1")?
            .exists([chat])
    }

    pub fn has_members(&self, chat: &str) -> Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM chats WHERE id = ?1 AND members > 0")?
            .exists([chat])
    }

    /// Most recent chat first. Direct chats without messages are left out: the phone
    /// sends one for every contact.
    pub fn chats(&self) -> Result<Vec<Chat>> {
        let mut chats = self.db.prepare_cached(
            "SELECT c.id, coalesce(nullif(p.name, ''), nullif(c.name, ''), p.push, ''), c.is_group,
                 c.unread, c.draft, m.body, m.kind, m.timestamp, m.mentions, c.marked, c.pinned > 0,
                 c.archived, c.muted_until, t.row, t.timestamp, t.kind, t.body, t.mentions,
                 t.sender, t.id, m.sender, m.status, c.parent, c.community,
                 coalesce(p.name, '') = '', c.draft_mentions, c.rules, c.locked, m.to_status
             FROM chats c LEFT JOIN messages t ON t.row = (SELECT row FROM messages
                 WHERE c.pinned_message <> '' AND chat = c.id AND id = c.pinned_message
                     AND revoked = 0 LIMIT 1) LEFT JOIN people p ON p.id = c.id LEFT JOIN messages m ON m.row = (
                 SELECT row FROM messages WHERE chat = c.id ORDER BY timestamp DESC, row DESC LIMIT 1)
             WHERE c.id <> 'stickers@walrust'
                 -- A group without a name is one we only heard of.
                 AND (m.row IS NOT NULL OR (c.is_group AND c.name <> '') OR c.pinned > 0
                     OR c.draft <> '' OR c.started)
             ORDER BY c.pinned DESC, m.timestamp DESC NULLS LAST, c.id",
        )?;
        let mut rows = chats.query([])?;
        let mut found = Vec::new();
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            let is_group = r.get(2)?;
            let mut name: String = r.get(1)?;
            if name.is_empty() {
                name = if is_group {
                    t("Grup tanpa nama").into()
                } else {
                    fallback_name(&id)
                };
            } else if !is_group && r.get(24)? {
                name = self_given(name);
            }
            let mut last_body = r.get::<_, Option<String>>(5)?.unwrap_or_default();
            self.name_mentions(
                &mut last_body,
                &r.get::<_, Option<String>>(8)?.unwrap_or_default(),
            )?;
            let pinned_message = match r.get(13)? {
                Some(row) => {
                    let timestamp = r.get(14)?;
                    let mut body: String = r.get(16)?;
                    self.name_mentions(&mut body, &r.get::<_, String>(17)?)?;
                    let line = crate::view::one_line(Kind::from_i64(r.get(15)?), &body);
                    let key = MessageKey {
                        chat: id.clone(),
                        sender: r.get(18)?,
                        id: r.get(19)?,
                    };
                    let cursor = Cursor { timestamp, row };
                    Some(Pinned { cursor, key, line })
                }
                None => None,
            };
            let last_from = r.get::<_, Option<String>>(20)?;
            let last_status = match last_from.as_deref() {
                Some("") => Some(Status::from_i64(r.get(21)?)),
                _ => None,
            };
            let last_sender = match last_from.as_deref() {
                Some(sender) if is_group && !sender.is_empty() => self.person_name(sender)?,
                _ => String::new(),
            };
            let unread = r.get(3)?;
            let tags = match is_group && unread > 0 {
                true => self.tags(&id, unread)?,
                false => vec![],
            };
            let quiet = Rules::from_i64(r.get(26)?).quiet && self.is_admin(&id)? == Some(false);
            let draft_mentions: String = r.get(25)?;
            let draft_mentions = draft_mentions.lines().filter_map(|l| l.split_once('\t'));
            found.push(Chat {
                last_to_status: r.get::<_, Option<bool>>(28)?.unwrap_or_default(),
                tags,
                quiet,
                draft_mentions: draft_mentions
                    .map(|(address, name)| Mention {
                        address: address.into(),
                        name: name.into(),
                    })
                    .collect(),
                pinned_message,
                last_sender,
                last_status,
                id,
                name,
                is_group,
                unread,
                draft: r.get(4)?,
                marked: r.get(9)?,
                pinned: r.get(10)?,
                archived: r.get(11)?,
                locked: r.get(27)?,
                muted_until: r.get(12)?,
                last_body,
                parent: r.get(22)?,
                community: Community::from_i64(r.get(23)?),
                last_kind: r.get::<_, Option<i64>>(6)?.map(Kind::from_i64),
                last_timestamp: r.get::<_, Option<i64>>(7)?.unwrap_or(0),
            });
        }
        Ok(found)
    }

    /// Replaces `@<user>` with `@<name>` for each address in `mentions`.
    fn name_mentions(&self, body: &mut String, mentions: &str) -> Result<Vec<Mention>> {
        let mut found: Vec<Mention> = Vec::new();
        for address in mentions.split_whitespace() {
            if found.iter().any(|m| m.address == address) {
                continue;
            }
            if address == EVERYONE {
                let all = Mention::everyone();
                *body = replace_word(body, &mention_token(address), &format!("@{}", all.name));
                found.push(all);
                continue;
            }
            let name = unused_name(self.person_name(address)?, address, &found);
            *body = body.replace(&mention_token(address), &format!("@{name}"));
            found.push(Mention {
                address: address.into(),
                name,
            });
        }
        Ok(found)
    }

    fn select(&self, condition: &str, params: impl rusqlite::Params) -> Result<Vec<Message>> {
        let sql = format!("SELECT {MESSAGE_COLUMNS} FROM {MESSAGES} WHERE {condition}");
        let found = self
            .db
            .prepare_cached(&sql)?
            .query_map(params, read_message)?
            .collect::<Result<Vec<_>>>()?;
        self.with_details(found)
    }

    /// Up to `limit` messages older than `before` (or the newest), oldest first.
    pub fn messages(&self, chat: &str, before: Option<Cursor>, limit: u32) -> Result<Vec<Message>> {
        let before = before.unwrap_or(Cursor {
            timestamp: i64::MAX,
            row: i64::MAX,
        });
        let mut found = self.select(
            "m.chat = ?1 AND (m.timestamp, m.row) < (?2, ?3)
             ORDER BY m.timestamp DESC, m.row DESC LIMIT ?4",
            params![chat, before.timestamp, before.row, limit],
        )?;
        found.reverse();
        Ok(found)
    }

    /// What a summary is made of, oldest first.
    pub fn messages_in(&self, chat: &str, span: &Span) -> Result<Vec<Message>> {
        let mut found = match span {
            Span::Newest(count) => return self.messages(chat, None, *count),
            Span::Between(from, to) => self.select(
                "m.chat = ?1 AND m.timestamp BETWEEN ?2 AND ?3
                 ORDER BY m.timestamp DESC, m.row DESC LIMIT ?4",
                params![chat, from, to, SUMMED],
            )?,
            Span::Rows(rows) => {
                let found = rows.iter().map(|r| self.message_at(*r));
                let mut found: Vec<_> = found.collect::<Result<Vec<_>>>()?;
                found.retain(|m| m.as_ref().is_some_and(|m| m.key.chat == chat));
                let mut found: Vec<_> = found.into_iter().flatten().collect();
                found.sort_by_key(|m| std::cmp::Reverse((m.cursor.timestamp, m.cursor.row)));
                found
            }
        };
        found.reverse();
        Ok(found)
    }

    fn count_since(&self, chat: &str, first: Cursor) -> Result<u32> {
        self.db.query_row(
            "SELECT count(*) FROM messages WHERE chat = ?1 AND (timestamp, row) >= (?2, ?3)",
            params![chat, first.timestamp, first.row],
            |r| r.get(0),
        )
    }

    /// From 20 messages before `target` to the newest, at most [`MOST`].
    pub fn messages_from(&self, chat: &str, target: Cursor) -> Result<Vec<Message>> {
        let newer = self.count_since(chat, target)?;
        self.messages(chat, None, (newer + 20).clamp(PAGE, MOST))
    }

    /// From `first` to the newest, at most [`MOST`].
    pub fn messages_since(&self, chat: &str, first: Cursor) -> Result<Vec<Message>> {
        let newer = self.count_since(chat, first)?;
        self.messages(chat, None, newer.min(MOST))
    }

    /// Newest first. Every word must match; the last may be incomplete.
    pub fn search(&self, chat: Option<&str>, query: &str, limit: u32) -> Result<Vec<Message>> {
        // Quoting each word keeps user input from being parsed as FTS5 syntax.
        let words: Vec<String> = query
            .split_whitespace()
            .filter(|w| w.chars().any(char::is_alphanumeric))
            .map(|w| format!("\"{}\"", w.replace('"', "\"\"")))
            .collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM {MESSAGES} JOIN messages_fts f ON f.rowid = m.row
             WHERE messages_fts MATCH ?1 AND (m.chat = ?3 OR ?3 IS NULL
                 AND m.chat NOT IN (SELECT id FROM chats WHERE locked))
             ORDER BY m.timestamp DESC, m.row DESC LIMIT ?2"
        );
        let found = self
            .db
            .prepare_cached(&sql)?
            .query_map(params![words.join(" ") + "*", limit, chat], read_message)?
            .collect::<Result<Vec<_>>>()?;
        self.with_details(found)
    }

    /// Deletes all history, including text left in the search index and WAL. The files
    /// of messages are the caller's to delete.
    pub fn wipe(&self) -> Result<()> {
        self.db.execute_batch(
            "DELETE FROM chats; DELETE FROM lock; DELETE FROM people; DELETE FROM aliases; DELETE FROM trash;
             DELETE FROM todo; DELETE FROM avatars; DELETE FROM emoji; DELETE FROM stars;
             DELETE FROM abouts; DELETE FROM calls; DELETE FROM reads; DELETE FROM views;
             DELETE FROM favorites; INSERT INTO messages_fts(messages_fts) VALUES ('rebuild');
             VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
        )
    }

    fn with_details(&self, mut messages: Vec<Message>) -> Result<Vec<Message>> {
        let mut query = self.db.prepare_cached(
            "SELECT emoji, count(*) FROM reactions WHERE message = ?1
             GROUP BY emoji ORDER BY count(*) DESC, emoji",
        )?;
        // Answers to a status are ordinary messages.
        let mut quoted = self.db.prepare_cached(
            "SELECT m.sender, m.body, m.mentions, m.kind, m.row, m.chat = 'status@broadcast',
                 coalesce((SELECT seconds FROM media WHERE message = m.row), 0), m.timestamp
             FROM messages m WHERE m.chat IN (?1, 'status@broadcast') AND m.id = ?2 LIMIT 1",
        )?;
        let mut previews = self.db.prepare_cached(
            "SELECT title, text, url, width, height FROM previews WHERE message = ?1",
        )?;
        let mut papers = self
            .db
            .prepare_cached("SELECT color, font FROM papers WHERE message = ?1")?;
        for m in &mut messages {
            if let Some(quote) = &mut m.quote {
                let found = quoted
                    .query_row(params![m.key.chat, quote.body], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get(3)?,
                            r.get::<_, i64>(4)?,
                            r.get::<_, bool>(5)?,
                            r.get::<_, u32>(6)?,
                            r.get::<_, i64>(7)?,
                        ))
                    })
                    .optional()?;
                let to_status: bool = self
                    .db
                    .prepare_cached("SELECT to_status FROM messages WHERE row = ?1")?
                    .query_row([m.cursor.row], |r| r.get(0))?;
                *quote = match found {
                    Some((
                        sender,
                        mut body,
                        mentions,
                        kind,
                        row,
                        is_status,
                        seconds,
                        timestamp,
                    )) => {
                        self.name_mentions(&mut body, &mentions)?;
                        Quote {
                            from_me: sender.is_empty(),
                            author: if sender.is_empty() {
                                String::new()
                            } else {
                                self.person_name(&sender)?
                            },
                            kind: Some(Kind::from_i64(kind)),
                            body,
                            status: to_status || is_status,
                            row,
                            timestamp,
                            seconds,
                        }
                    }
                    None => Quote {
                        status: to_status,
                        ..Quote::default()
                    },
                };
            }
            if !m.key.from_me() {
                m.sender_name = self.person_name(&m.key.sender)?;
                m.stranger = !self.is_saved(&m.key.sender)?;
            }
            if let Some(raw) = m.mentions.pop() {
                m.tags_me = !m.key.from_me() && self.names_us(&raw.address);
                m.mentions = self.name_mentions(&mut m.body, &raw.address)?;
            }
            if m.kind == Kind::Poll {
                m.poll = self.poll_of(m.cursor.row)?;
            }
            if m.kind == Kind::Place {
                m.place = self.place(m.cursor.row)?;
            }
            if m.kind == Kind::Text && m.body.contains('.') {
                m.link = previews
                    .query_row([m.cursor.row], read_preview)
                    .optional()?;
            }
            if m.kind == Kind::Text && m.key.chat == STATUS {
                m.paper = papers
                    .query_row([m.cursor.row], |r| {
                        Ok(Paper {
                            color: r.get(0)?,
                            font: r.get(1)?,
                        })
                    })
                    .optional()?;
            }
            m.reactions = query
                .query_map([m.cursor.row], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_>>()?;
        }
        Ok(messages)
    }
}

fn read_kept(r: &Row) -> Result<Kept> {
    Ok(Kept {
        row: r.get(0)?,
        hash: r.get(1)?,
        sounds: r.get(2)?,
        moves: r.get(3)?,
        feel: r.get(4)?,
    })
}

fn read_message(r: &Row) -> Result<Message> {
    Ok(Message {
        cursor: Cursor {
            row: r.get(0)?,
            timestamp: r.get(1)?,
        },
        key: MessageKey {
            chat: r.get(2)?,
            sender: r.get(3)?,
            id: r.get(4)?,
        },
        kind: Kind::from_i64(r.get(5)?),
        body: r.get(6)?,
        // Only the id for now; `with_details` fills in the rest.
        quote: r.get::<_, Option<String>>(7)?.map(|id| Quote {
            body: id,
            ..Quote::default()
        }),
        sender_name: String::new(),
        stranger: false,
        address: r.get(11)?,
        forwarded: r.get(13)?,
        media: match r.get::<_, Option<String>>(14)? {
            Some(name) => Some(MediaInfo {
                name,
                size: r.get::<_, i64>(15)? as u64,
                width: r.get(16)?,
                height: r.get(17)?,
                seconds: r.get(18)?,
                hash: r.get(20)?,
                sounds: r.get(21)?,
            }),
            None => None,
        },
        // The raw list for now; `with_details` splits and names it.
        mentions: vec![Mention {
            address: r.get(12)?,
            name: String::new(),
        }],
        tags_me: false,
        status: Status::from_i64(r.get(8)?),
        edited: r.get(9)?,
        revoked: r.get(10)?,
        starred: r.get(19)?,
        poll: None,
        place: None,
        link: None,
        paper: None,
        reactions: Vec::new(),
    })
}
