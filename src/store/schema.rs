use rusqlite::{Connection, Result};

/// Applied in order; `user_version` records how many have run. Never edit a released entry.
pub const MIGRATIONS: &[&str] = &[
    "
CREATE TABLE chats (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL DEFAULT '',
    is_group INTEGER NOT NULL DEFAULT 0,
    -- Including us; 0 when unknown.
    members INTEGER NOT NULL DEFAULT 0,
    -- Disappearing messages, in seconds; 0 when off.
    expiration INTEGER NOT NULL DEFAULT 0,
    unread INTEGER NOT NULL DEFAULT 0,
    -- Read here, but the read receipt has not been sent yet.
    unsent_reads INTEGER NOT NULL DEFAULT 0,
    draft TEXT NOT NULL DEFAULT ''
) STRICT, WITHOUT ROWID;

CREATE TABLE people (
    id TEXT PRIMARY KEY,
    -- From the address book.
    name TEXT NOT NULL DEFAULT '',
    -- Chosen by the person.
    push TEXT NOT NULL DEFAULT ''
) STRICT, WITHOUT ROWID;

-- WhatsApp has two ids for a person: a phone number and a hidden one (LID).
-- Everything here is stored under the phone number once it is known.
CREATE TABLE aliases (
    lid TEXT PRIMARY KEY,
    pn TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE messages (
    row INTEGER PRIMARY KEY,
    chat TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    sender TEXT NOT NULL,
    id TEXT NOT NULL,
    timestamp INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    body TEXT NOT NULL,
    quoted_id TEXT,
    status INTEGER NOT NULL,
    address TEXT NOT NULL,
    mentions TEXT NOT NULL,
    expires_at INTEGER,
    edited INTEGER NOT NULL DEFAULT 0,
    revoked INTEGER NOT NULL DEFAULT 0,
    UNIQUE (chat, sender, id)
) STRICT;
CREATE INDEX messages_by_time ON messages (chat, timestamp, row);
CREATE INDEX messages_by_id ON messages (chat, id);
CREATE INDEX messages_by_sender ON messages (sender, id);
CREATE INDEX messages_pending ON messages (timestamp, row) WHERE status = 0;
CREATE INDEX messages_expiring ON messages (expires_at) WHERE expires_at IS NOT NULL;

CREATE TABLE reactions (
    message INTEGER NOT NULL REFERENCES messages(row) ON DELETE CASCADE,
    sender TEXT NOT NULL,
    emoji TEXT NOT NULL,
    PRIMARY KEY (message, sender)
) STRICT, WITHOUT ROWID;

CREATE INDEX reactions_by_sender ON reactions (sender);

-- Who received or read our group messages.
CREATE TABLE receipts (
    message INTEGER NOT NULL REFERENCES messages(row) ON DELETE CASCADE,
    person TEXT NOT NULL,
    status INTEGER NOT NULL,
    PRIMARY KEY (message, person)
) STRICT, WITHOUT ROWID;
CREATE INDEX receipts_by_person ON receipts (person);

CREATE VIRTUAL TABLE messages_fts USING fts5(
    body, content='messages', content_rowid='row', tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
    INSERT INTO messages_fts(rowid, body) VALUES (new.row, new.body);
END;
CREATE TRIGGER messages_ad AFTER DELETE ON messages BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, body) VALUES ('delete', old.row, old.body);
END;
CREATE TRIGGER messages_au AFTER UPDATE OF body ON messages BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, body) VALUES ('delete', old.row, old.body);
    INSERT INTO messages_fts(rowid, body) VALUES (new.row, new.body);
END;
",
    "ALTER TABLE messages ADD COLUMN forwarded INTEGER NOT NULL DEFAULT 0;",
    "
-- Unix seconds; the largest number means until further notice.
ALTER TABLE chats ADD COLUMN muted_until INTEGER NOT NULL DEFAULT 0;

CREATE TABLE media (
    message INTEGER PRIMARY KEY REFERENCES messages(row) ON DELETE CASCADE,
    name TEXT NOT NULL,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    file TEXT NOT NULL,
    source BLOB NOT NULL,
    thumbnail BLOB NOT NULL
) STRICT;

-- Files whose message is gone, still to be deleted from disk.
CREATE TABLE trash (file TEXT PRIMARY KEY) STRICT, WITHOUT ROWID;
CREATE TRIGGER media_ad AFTER DELETE ON media WHEN old.file <> '' BEGIN
    INSERT OR IGNORE INTO trash (file) VALUES (old.file);
END;

-- Work to do once. History from before this version lacks mutes.
CREATE TABLE todo (name TEXT PRIMARY KEY) STRICT, WITHOUT ROWID;
INSERT INTO todo SELECT 'resync' WHERE EXISTS (SELECT 1 FROM chats);
",
    "
-- Small profile photos of people and groups.
CREATE TABLE avatars (
    id TEXT PRIMARY KEY,
    -- WhatsApp's id of the photo; empty when there is none.
    picture TEXT NOT NULL,
    jpeg BLOB NOT NULL,
    -- When we last asked, in Unix seconds.
    checked INTEGER NOT NULL
) STRICT;

CREATE TABLE settings (name TEXT PRIMARY KEY, value INTEGER NOT NULL) STRICT, WITHOUT ROWID;
",
    "
-- When it was pinned, in Unix seconds; 0 when it is not.
ALTER TABLE chats ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE chats ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
ALTER TABLE chats ADD COLUMN marked INTEGER NOT NULL DEFAULT 0;
-- Opened here, so it is listed even without messages.
ALTER TABLE chats ADD COLUMN started INTEGER NOT NULL DEFAULT 0;
ALTER TABLE messages ADD COLUMN starred INTEGER NOT NULL DEFAULT 0;
CREATE INDEX messages_starred ON messages (timestamp) WHERE starred;
ALTER TABLE media ADD COLUMN seconds INTEGER NOT NULL DEFAULT 0;
-- Now for pinned and archived chats.
INSERT OR IGNORE INTO todo SELECT 'resync' WHERE EXISTS (SELECT 1 FROM chats);
",
    "
-- Options are separated by U+001F. The secret decrypts votes.
CREATE TABLE polls (message INTEGER PRIMARY KEY REFERENCES messages (row) ON DELETE CASCADE,
    options TEXT NOT NULL, many INTEGER NOT NULL, secret BLOB NOT NULL) STRICT;
CREATE TABLE votes (message INTEGER NOT NULL REFERENCES messages (row) ON DELETE CASCADE,
    voter TEXT NOT NULL, options TEXT NOT NULL, time INTEGER NOT NULL,
    PRIMARY KEY (message, voter)) STRICT, WITHOUT ROWID;
-- Of links, as their sender saw them.
CREATE TABLE previews (message INTEGER PRIMARY KEY REFERENCES messages (row) ON DELETE CASCADE,
    title TEXT NOT NULL, text TEXT NOT NULL) STRICT;
-- Id of the message pinned at the top.
ALTER TABLE chats ADD COLUMN pinned_message TEXT NOT NULL DEFAULT '';
",
    "
-- Ids of a group's admins with spaces between them; empty while unknown.
ALTER TABLE chats ADD COLUMN admins TEXT NOT NULL DEFAULT '';
",
    "
-- Colour (0xRRGGBB) and font of a status in words.
CREATE TABLE papers (message INTEGER PRIMARY KEY REFERENCES messages (row) ON DELETE CASCADE,
    color INTEGER NOT NULL, font INTEGER NOT NULL) STRICT;
-- What the password that opens the window is checked against.
CREATE TABLE lock (one INTEGER PRIMARY KEY CHECK (one = 1), proof TEXT NOT NULL) STRICT;
-- WhatsApp sends numbers of strangers with dots in the middle; the whole one is known.
UPDATE chats SET name = '' WHERE NOT is_group AND name LIKE '%∙∙%';
",
    "
-- Of stickers only: SHA-256 of the file, whether it moves, whether it has a sound, and the
-- file of that.
ALTER TABLE media ADD COLUMN hash TEXT NOT NULL DEFAULT '';
ALTER TABLE media ADD COLUMN moves INTEGER NOT NULL DEFAULT 0;
ALTER TABLE media ADD COLUMN sounds INTEGER NOT NULL DEFAULT 0;
ALTER TABLE media ADD COLUMN sound TEXT NOT NULL DEFAULT '';
CREATE INDEX media_by_hash ON media (hash) WHERE hash <> '';
CREATE TRIGGER media_sound_ad AFTER DELETE ON media WHEN old.sound <> '' BEGIN
    INSERT OR IGNORE INTO trash (file) VALUES (old.sound);
END;
-- Stickers from before have no hash, and those saved on the phone have not been asked for.
INSERT OR IGNORE INTO todo SELECT 'hashes' WHERE EXISTS (SELECT 1 FROM chats);
INSERT OR IGNORE INTO todo SELECT 'resync' WHERE EXISTS (SELECT 1 FROM chats);
-- When each emoji was last used.
CREATE TABLE emoji (emoji TEXT PRIMARY KEY, used INTEGER NOT NULL) STRICT, WITHOUT ROWID;
-- In millionths of a degree.
CREATE TABLE places (message INTEGER PRIMARY KEY REFERENCES messages (row) ON DELETE CASCADE,
    north INTEGER NOT NULL, east INTEGER NOT NULL) STRICT;
-- The community a group belongs to, and what it is to it: 1 the community itself, 2 its news.
ALTER TABLE chats ADD COLUMN parent TEXT NOT NULL DEFAULT '';
ALTER TABLE chats ADD COLUMN community INTEGER NOT NULL DEFAULT 0;
",
    "
-- Stars of messages that have not arrived yet: the phone sends all stars first.
CREATE TABLE stars (chat TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY (chat, id))
    STRICT, WITHOUT ROWID;
CREATE TRIGGER messages_star_ai AFTER INSERT ON messages
WHEN EXISTS (SELECT 1 FROM stars WHERE chat = new.chat AND id = new.id) BEGIN
    UPDATE messages SET starred = 1 WHERE row = new.row;
    DELETE FROM stars WHERE chat = new.chat AND id = new.id;
END;
-- Everyone in a group, and the id that WhatsApp uses for them there.
CREATE TABLE members (chat TEXT NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
    person TEXT NOT NULL, address TEXT NOT NULL, admin INTEGER NOT NULL,
    PRIMARY KEY (chat, person)) STRICT, WITHOUT ROWID;
CREATE INDEX members_person ON members (person);
-- What people write about themselves, and descriptions of groups.
CREATE TABLE abouts (id TEXT PRIMARY KEY, text TEXT NOT NULL) STRICT, WITHOUT ROWID;
-- Everything the phone and this PC know of calls. `outcome` as in `model::Outcome`.
CREATE TABLE calls (id TEXT PRIMARY KEY, chat TEXT NOT NULL, mine INTEGER NOT NULL,
    video INTEGER NOT NULL, started INTEGER NOT NULL, seconds INTEGER NOT NULL,
    outcome INTEGER NOT NULL) STRICT, WITHOUT ROWID;
CREATE INDEX calls_by_time ON calls (started);
-- Who is at the top of the list of calls.
CREATE TABLE favorites (chat TEXT PRIMARY KEY) STRICT;
-- Calls from before this are not new.
INSERT OR IGNORE INTO settings (name, value) VALUES ('calls_seen', unixepoch());
-- The emoji a sticker stands for; '-' if it names none.
ALTER TABLE media ADD COLUMN feel TEXT NOT NULL DEFAULT '';
-- The link itself, the size of its picture and the picture, and where a sharper one is.
ALTER TABLE previews ADD COLUMN url TEXT NOT NULL DEFAULT '';
ALTER TABLE previews ADD COLUMN width INTEGER NOT NULL DEFAULT 0;
ALTER TABLE previews ADD COLUMN height INTEGER NOT NULL DEFAULT 0;
ALTER TABLE previews ADD COLUMN picture BLOB NOT NULL DEFAULT x'';
ALTER TABLE previews ADD COLUMN source BLOB NOT NULL DEFAULT x'';
-- For the stars and calls that were dropped before.
INSERT OR IGNORE INTO todo SELECT 'resync' WHERE EXISTS (SELECT 1 FROM chats);
",
    // Photos of people we only share a group with were never found: they are asked for again.
    "DELETE FROM avatars WHERE length(jpeg) = 0;",
    "
-- A small map of the place, as its sender or OpenStreetMap drew it.
ALTER TABLE places ADD COLUMN map BLOB NOT NULL DEFAULT x'';
-- Those of communities were asked for in a way that never finds them.
DELETE FROM avatars WHERE length(jpeg) = 0
    AND (id IN (SELECT parent FROM chats) OR id IN (SELECT id FROM chats WHERE community = 1));
",
    "
-- The people mentioned in the draft: a line with the address and the name for each.
ALTER TABLE chats ADD COLUMN draft_mentions TEXT NOT NULL DEFAULT '';
-- What a group allows its members, as in `model::Rules`.
ALTER TABLE chats ADD COLUMN rules INTEGER NOT NULL DEFAULT 0;
ALTER TABLE chats ADD COLUMN locked INTEGER NOT NULL DEFAULT 0;
-- For the chats that are locked on the phone already.
INSERT OR IGNORE INTO todo SELECT 'resync' WHERE EXISTS (SELECT 1 FROM chats);
",
    "
-- Answers to a status are told apart, also once the status is gone.
ALTER TABLE messages ADD COLUMN to_status INTEGER NOT NULL DEFAULT 0;
UPDATE messages SET to_status = 1
    WHERE quoted_id IN (SELECT id FROM messages WHERE chat = 'status@broadcast');
",
    "
-- Read or looked at on another device before it arrived here: receipts are not held back
-- as long as messages are.
CREATE TABLE reads (id TEXT PRIMARY KEY, at INTEGER NOT NULL) STRICT, WITHOUT ROWID;
-- Statuses looked at here whose author has not been told yet.
CREATE TABLE views (id TEXT PRIMARY KEY, author TEXT NOT NULL, at INTEGER NOT NULL)
    STRICT, WITHOUT ROWID;
",
];

/// Where the step for the status answers is in `MIGRATIONS`.
pub const STATUS_STEP: usize = 13;

/// The Linux port once ran its step for the status answers, the last one here, where
/// `MIGRATIONS` now has the one before it. Such a database gets what it missed.
fn catch_up(db: &mut Connection, done: u32) -> Result<u32> {
    let ours = STATUS_STEP as u32;
    let has = |table: &str, column: &str| {
        db.prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?
            .exists([table, column])
    };
    if done != ours || !has("messages", "to_status")? || has("chats", "draft_mentions")? {
        return Ok(done);
    }
    let tx = db.transaction()?;
    tx.execute_batch(MIGRATIONS[ours as usize - 1])?;
    let all = ours + 1;
    tx.pragma_update(None, "user_version", all)?;
    tx.commit()?;
    Ok(all)
}

pub fn migrate(db: &mut Connection) -> Result<()> {
    let done: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let done = catch_up(db, done)?;
    for (version, sql) in (1u32..).zip(MIGRATIONS).skip(done as usize) {
        let tx = db.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
    Ok(())
}
