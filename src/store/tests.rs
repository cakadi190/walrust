use super::*;

fn key(sender: &str, id: &str) -> MessageKey {
    MessageKey {
        chat: "a".into(),
        sender: sender.into(),
        id: id.into(),
    }
}

fn msg(sender: &str, id: &str, timestamp: i64, body: &str) -> NewMessage {
    NewMessage {
        key: key(sender, id),
        timestamp,
        kind: Kind::Text,
        body: body.into(),
        quoted_id: None,
        status: Status::Pending,
        address: sender.into(),
        mentions: vec![],
        forwarded: false,
        expires_at: None,
        media: None,
    }
}

fn store() -> Store {
    let s = Store::in_memory().unwrap();
    s.upsert_chat("a", "Ayu", false).unwrap();
    s
}

fn bodies(messages: Vec<Message>) -> Vec<String> {
    messages.into_iter().map(|m| m.body).collect()
}

#[test]
fn reopening_keeps_data_and_does_not_rerun_migrations() {
    let path = std::env::temp_dir().join(format!("walrust-test-{}.db", std::process::id()));
    {
        let s = Store::open(&path).unwrap();
        s.upsert_chat("a", "Ayu", false).unwrap();
        s.insert_message(&msg("x", "1", 1, "halo")).unwrap();
    }
    let kept = Store::open(&path)
        .unwrap()
        .messages("a", None, PAGE)
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(bodies(kept), ["halo"]);
}

#[test]
fn duplicates_are_stored_and_counted_once() {
    let s = store();
    assert!(s.receive_message(&msg("x", "1", 1, "halo")).unwrap());
    assert!(!s.receive_message(&msg("x", "1", 1, "halo")).unwrap());
    assert!(
        s.receive_message(&msg("y", "1", 1, "same id, other sender"))
            .unwrap()
    );
    assert!(s.receive_message(&msg("", "2", 2, "mine")).unwrap());
    assert_eq!(s.chats().unwrap()[0].unread, 2);
}

#[test]
fn paging_is_ordered_without_gaps_even_with_equal_timestamps() {
    let s = store();
    for i in 0..25 {
        // Inserted newest first, five messages per second, as history sync may do.
        s.insert_message(&msg("x", &i.to_string(), 100 - i / 5, &i.to_string()))
            .unwrap();
    }
    let all = s.messages("a", None, 100).unwrap();
    let (mut paged, mut before) = (Vec::new(), None);
    loop {
        let mut page = s.messages("a", before, 7).unwrap();
        let Some(first) = page.first() else { break };
        before = Some(first.cursor);
        page.append(&mut paged);
        paged = page;
    }
    assert_eq!(all.len(), 25);
    assert!(all.is_sorted_by_key(|m| m.cursor));
    assert_eq!(paged, all);
}

#[test]
fn status_only_moves_forward() {
    let s = store();
    s.insert_message(&msg("", "1", 1, "hi")).unwrap();
    assert!(s.set_status("1", Status::Read).unwrap().is_some());
    assert!(!s.set_status("1", Status::Delivered).unwrap().is_some());
    assert!(!s.set_status("1", Status::Failed).unwrap().is_some());
    assert_eq!(s.messages("a", None, 1).unwrap()[0].status, Status::Read);
}

#[test]
fn search_matches_prefixes_and_survives_hostile_input() {
    let s = store();
    s.insert_message(&msg("x", "1", 1, "Rapat besok jam tujuh"))
        .unwrap();
    s.insert_message(&msg("x", "2", 2, "besok libur")).unwrap();
    assert_eq!(
        bodies(s.search(None, "BESOK", 10).unwrap()),
        ["besok libur", "Rapat besok jam tujuh"]
    );
    assert_eq!(
        bodies(s.search(None, "besok tuj", 10).unwrap()),
        ["Rapat besok jam tujuh"]
    );
    for q in [
        "",
        "\"",
        "*",
        "besok OR",
        "NEAR(",
        "body:x",
        "-a",
        "'; DROP TABLE chats",
    ] {
        s.search(None, q, 10).unwrap();
    }
}

#[test]
fn edit_and_revoke_update_search_and_respect_the_sender() {
    let s = store();
    s.insert_message(&msg("x", "1", 1, "rahasia")).unwrap();
    assert!(!s.edit_message(&key("y", "1"), "forged", &[]).unwrap());
    assert!(s.edit_message(&key("x", "1"), "diedit", &[]).unwrap());
    assert!(s.search(None, "rahasia", 10).unwrap().is_empty());
    assert!(s.revoke_message(&key("x", "1")).unwrap());
    assert!(!s.edit_message(&key("x", "1"), "back", &[]).unwrap());
    let m = s.messages("a", None, 1).unwrap().remove(0);
    assert!(m.revoked && m.body.is_empty());
    assert!(s.search(None, "diedit", 10).unwrap().is_empty());
}

#[test]
fn one_reaction_per_person() {
    let s = store();
    s.insert_message(&msg("x", "1", 1, "hi")).unwrap();
    s.react(&key("x", "1"), "y", "👍").unwrap();
    s.react(&key("x", "1"), "y", "❤️").unwrap();
    s.react(&key("x", "1"), "", "❤️").unwrap();
    assert_eq!(
        s.messages("a", None, 1).unwrap()[0].reactions,
        [("❤️".to_string(), 2)]
    );
    s.react(&key("x", "1"), "", "").unwrap();
    assert_eq!(
        s.messages("a", None, 1).unwrap()[0].reactions,
        [("❤️".to_string(), 1)]
    );
    assert!(!s.react(&key("x", "missing"), "y", "👍").unwrap());
}

#[test]
fn those_who_reacted_come_in_the_order_of_the_bubble() {
    let s = store();
    s.insert_message(&msg("x", "1", 1, "hi")).unwrap();
    s.set_push_name("y", "Yoga").unwrap();
    for (who, emoji) in [("z", "❤️"), ("y", "👍"), ("w", "👍"), ("", "👍")] {
        s.react(&key("x", "1"), who, emoji).unwrap();
    }
    let m = s.messages("a", None, 1).unwrap().remove(0);
    let people = s.reactions(m.cursor.row).unwrap();
    let told: Vec<_> = people
        .iter()
        .map(|(e, p)| (e.as_str(), p.address.as_str()))
        .collect();
    assert_eq!(told, [("👍", ""), ("👍", "w"), ("👍", "y"), ("❤️", "z")]);
    assert_eq!(people[2].1.name, "~Yoga");
}

#[test]
fn failed_batch_rolls_back() {
    let mut s = store();
    let r: Result<()> = s.batch(|s| {
        s.insert_message(&msg("x", "1", 1, "hi"))?;
        Err(rusqlite::Error::InvalidQuery)
    });
    assert!(r.is_err());
    assert!(s.messages("a", None, 1).unwrap().is_empty());
    s.batch(|s| s.insert_message(&msg("x", "1", 1, "hi")))
        .unwrap();
    assert_eq!(s.messages("a", None, 1).unwrap().len(), 1);
}

#[test]
fn wipe_leaves_no_text_on_disk() {
    let path = std::env::temp_dir().join(format!("walrust-wipe-{}.db", std::process::id()));
    let s = Store::open(&path).unwrap();
    s.upsert_chat("a", "Ayu", false).unwrap();
    s.insert_message(&msg("x", "1", 1, "rahasiabanget"))
        .unwrap();
    s.queue_view("1", "628000@s.whatsapp.net").unwrap();
    s.wipe().unwrap();
    assert!(s.chats().unwrap().is_empty());
    assert!(s.unsent_views().unwrap().is_empty());
    let wal = std::fs::read(path.with_extension("db-wal")).unwrap_or_default();
    let db = std::fs::read(&path).unwrap();
    drop(s);
    std::fs::remove_file(&path).unwrap();
    for bytes in [db, wal] {
        assert!(!bytes.windows(13).any(|w| w == b"rahasiabanget"));
    }
}

#[test]
fn replies_carry_the_quoted_author_and_text() {
    let s = store();
    s.set_person("x", "Bagas").unwrap();
    s.insert_message(&msg("x", "1", 1, "asli")).unwrap();
    for (id, quoted) in [("2", "1"), ("3", "missing")] {
        let mut reply = msg("", id, 2, "balasan");
        reply.quoted_id = Some(quoted.into());
        s.insert_message(&reply).unwrap();
    }
    let m = s.messages("a", None, PAGE).unwrap();
    assert_eq!(m[0].sender_name, "Bagas");
    let expected = Quote {
        from_me: false,
        author: "Bagas".into(),
        kind: Some(Kind::Text),
        body: "asli".into(),
        row: m[0].cursor.row,
        timestamp: m[0].cursor.timestamp,
        ..Quote::default()
    };
    assert_eq!(m[1].quote, Some(expected));
    assert_eq!(m[2].quote, Some(Quote::default()));
    // Told by the phone about a status that is not here.
    s.mark_status_reply(&m[2].key).unwrap();
    let m = s.messages("a", None, PAGE).unwrap();
    assert!(m[2].quote.as_ref().is_some_and(|q| q.status && q.row == 0));
    assert!(
        s.chats()
            .unwrap()
            .iter()
            .any(|c| c.id == "a" && c.last_to_status)
    );
}

#[test]
fn loading_from_a_target_includes_it_and_the_newest() {
    let s = store();
    for i in 0..400 {
        s.insert_message(&msg("x", &i.to_string(), i, &i.to_string()))
            .unwrap();
    }
    let target = s.search(None, "50", 1).unwrap()[0].cursor;
    let loaded = s.messages_from("a", target).unwrap();
    assert_eq!((loaded[0].body.as_str(), loaded.len()), ("30", 370));
}

#[test]
fn a_database_of_the_earlier_linux_port_gets_what_it_missed() {
    let steps = schema::STATUS_STEP + 1;
    let (released, ours) = (
        &schema::MIGRATIONS[..steps - 2],
        schema::MIGRATIONS[steps - 1],
    );
    let path = std::env::temp_dir().join(format!("walrust-port-{}.db", std::process::id()));
    let db = Connection::open(&path).unwrap();
    db.execute_batch(&released.concat()).unwrap();
    db.execute_batch(ours).unwrap();
    db.pragma_update(None, "user_version", steps as u32 - 1)
        .unwrap();
    drop(db);
    let s = Store::open(&path).unwrap();
    s.upsert_chat("a", "Ayu", false).unwrap();
    s.insert_message(&msg("a", "1", 1, "halo")).unwrap();
    assert!(!s.chats().unwrap()[0].locked);
    drop(s);
    // Opened again, nothing runs twice.
    drop(Store::open(&path).unwrap());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_database_of_0_7_2_keeps_its_locks_and_learns_of_status_answers() {
    let steps = schema::STATUS_STEP + 1;
    let path = std::env::temp_dir().join(format!("walrust-072-{}.db", std::process::id()));
    let db = Connection::open(&path).unwrap();
    db.execute_batch(&schema::MIGRATIONS[..steps - 1].concat())
        .unwrap();
    db.pragma_update(None, "user_version", steps as u32 - 1)
        .unwrap();
    db.execute_batch(
        "INSERT INTO chats (id, name, locked) VALUES ('a', 'Ayu', 1), ('status@broadcast', 'Status', 0);
         INSERT INTO messages (chat, sender, id, timestamp, kind, body, status, address, mentions, quoted_id)
         VALUES ('status@broadcast', 'a', 'S', 1, 0, 'pantai', 1, 'a', '', NULL),
             ('a', 'a', '1', 2, 0, 'halo', 1, 'a', '', NULL), ('a', '', '2', 3, 0, 'bagus', 1, '', '', 'S');",
    )
    .unwrap();
    drop(db);
    let s = Store::open(&path).unwrap();
    let kept = s.messages("a", None, PAGE).unwrap();
    assert!(kept[0].quote.is_none() && kept[1].quote.as_ref().is_some_and(|q| q.status));
    assert_eq!(bodies(kept), ["halo", "bagus"]);
    let chats = s.chats().unwrap();
    assert!(chats.iter().any(|c| c.id == "a" && c.locked));
    assert!(!s.has_todo("resync").unwrap(), "nothing was missed");
    drop(s);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn history_from_earlier_versions_is_kept() {
    // The last step is the Linux port's own, which has nothing to do with the phone.
    for version in 1..schema::STATUS_STEP {
        let path = std::env::temp_dir().join(format!(
            "walrust-upgrade-{version}-{}.db",
            std::process::id()
        ));
        let db = Connection::open(&path).unwrap();
        db.execute_batch(&schema::MIGRATIONS[..version].concat())
            .unwrap();
        db.pragma_update(None, "user_version", version as u32)
            .unwrap();
        db.execute_batch(
            "INSERT INTO chats (id, name) VALUES ('a', 'Ayu');
             INSERT INTO messages (chat, sender, id, timestamp, kind, body, status, address, mentions)
             VALUES ('a', 'x', '1', 1, 0, 'halo', 1, 'x', ''), ('a', 'x', '2', 2, 1, '', 1, 'x', '');",
        )
        .unwrap();
        drop(db);
        let s = Store::open(&path).unwrap();
        let kept = s.messages("a", None, PAGE).unwrap();
        assert!(!kept[0].forwarded && kept[1].media.is_none());
        assert_eq!(bodies(kept), ["halo", ""]);
        let chat = &s.chats().unwrap()[0];
        assert!(chat.name == "~Ayu" && !chat.locked);
        assert_eq!(s.rules("a").unwrap(), Rules::default());
        // Every version before this one missed something the phone still has.
        assert!(s.has_todo("resync").unwrap());
        s.todo_done("resync").unwrap();
        drop(s);
        let s = Store::open(&path).unwrap();
        assert!(!s.has_todo("resync").unwrap(), "asked for only once");
        drop(s);
        std::fs::remove_file(&path).unwrap();
    }
    assert!(!store().has_todo("resync").unwrap(), "not in a new history");
}

#[test]
fn a_locked_chat_is_found_only_from_inside() {
    let s = store();
    s.upsert_chat("b", "Bagas", false).unwrap();
    for chat in ["a", "b"] {
        let mut m = msg("x", "1", 1, "resep rahasia");
        m.key.chat = chat.into();
        s.insert_message(&m).unwrap();
        s.set_starred(&m.key, true).unwrap();
    }
    s.set_chat_locked("a", true).unwrap();
    assert!(s.has_locked_chats().unwrap());
    let chats =
        |found: Vec<Message>| -> Vec<String> { found.into_iter().map(|m| m.key.chat).collect() };
    assert_eq!(chats(s.search(None, "resep", 9).unwrap()), ["b"]);
    assert_eq!(chats(s.starred(None).unwrap()), ["b"]);
    // Whoever is in the chat gave the password.
    assert_eq!(chats(s.search(Some("a"), "resep", 9).unwrap()), ["a"]);
    assert_eq!(chats(s.starred(Some("a")).unwrap()), ["a"]);
    s.set_chat_locked("a", false).unwrap();
    assert!(!s.has_locked_chats().unwrap());
    assert_eq!(s.search(None, "resep", 9).unwrap().len(), 2);
}

#[test]
fn the_photos_beside_one_are_those_of_the_same_chat() {
    let s = store();
    s.upsert_chat("b", "Bagas", false).unwrap();
    // The second and the third came in the same second.
    let sent = [
        ("a", "1", 1, Kind::Image),
        ("a", "2", 5, Kind::Image),
        ("a", "3", 5, Kind::Image),
        ("a", "4", 6, Kind::Text),
        ("b", "5", 7, Kind::Image),
        ("a", "6", 8, Kind::Image),
        ("a", "7", 9, Kind::Image),
    ];
    for (chat, id, timestamp, kind) in sent {
        let mut m = msg("x", id, timestamp, "");
        (m.key.chat, m.kind) = (chat.into(), kind);
        s.insert_message(&m).unwrap();
    }
    s.revoke_message(&key("x", "7")).unwrap();
    let beside = |id: &str| -> Vec<String> {
        let all = s.messages("a", None, PAGE).unwrap();
        let at = all.iter().find(|m| m.key.id == id).unwrap().cursor;
        let found = s.beside("a", at).unwrap();
        found.into_iter().map(|m| m.key.id).collect()
    };
    assert_eq!(beside("1"), ["1", "2"]);
    assert_eq!(beside("2"), ["1", "2", "3"]);
    assert_eq!(beside("3"), ["2", "3", "6"]);
    assert_eq!(beside("6"), ["3", "6"], "the next one was deleted");
}

#[test]
fn files_of_deleted_messages_end_up_in_the_trash() {
    let s = store();
    let with_file = |id: &str| NewMessage {
        media: Some(Media {
            file: format!("{id}.jpg"),
            ..Media::default()
        }),
        ..msg("x", id, 1, "")
    };
    for id in ["1", "2", "3", "4"] {
        s.insert_message(&with_file(id)).unwrap();
    }
    s.delete_message(&key("x", "1")).unwrap();
    s.revoke_message(&key("x", "2")).unwrap();
    assert_eq!(s.trash().unwrap(), ["1.jpg", "2.jpg"]);
    s.trashed("1.jpg").unwrap();
    s.clear_chat("a").unwrap();
    assert_eq!(s.trash().unwrap(), ["2.jpg", "3.jpg", "4.jpg"]);
    s.wipe().unwrap();
    assert!(s.trash().unwrap().is_empty());
}

#[test]
fn settings_survive_logging_out_but_profile_photos_do_not() {
    let s = store();
    assert_eq!(s.settings().unwrap(), Settings::default());
    let mine = Settings {
        quality: 2,
        auto_photos: false,
        auto_videos: true,
        theme: Theme::Dark,
        preview: false,
        ..Settings::default()
    };
    s.save_settings(&mine).unwrap();
    let photo = Avatar {
        picture: "1".into(),
        jpeg: vec![1],
        checked: 5,
    };
    s.set_avatar("a", &photo).unwrap();
    assert_eq!(s.avatar("a").unwrap().unwrap().checked, 5);
    s.wipe().unwrap();
    assert_eq!(s.settings().unwrap(), mine);
    assert!(s.avatar("a").unwrap().is_none());
}

#[test]
fn reloading_covers_everything_from_the_first_message_on() {
    let s = store();
    for i in 0..150 {
        s.insert_message(&msg("x", &i.to_string(), i, "m")).unwrap();
    }
    let first = s.messages("a", None, 130).unwrap()[0].cursor;
    s.react(&key("x", "30"), "", "👍").unwrap();
    let again = s.messages_since("a", first).unwrap();
    assert_eq!((again.len(), again[0].cursor), (130, first));
    assert_eq!(again[10].reactions.len(), 1);
}

#[test]
fn stickers_are_listed_once_and_only_with_a_file() {
    let s = store();
    for (id, at, media) in [
        ("1", 1, sticker("a", "a.webp", "")),
        ("2", 2, sticker("b", "", "")),
        ("3", 3, sticker("c", "c.webp", "")),
        ("4", 4, sticker("a", "a2.webp", "")),
    ] {
        let mut m = msg("x", id, at, "");
        (m.kind, m.media) = (Kind::Sticker, Some(media));
        s.insert_message(&m).unwrap();
    }
    let found = s.sticker_files().unwrap();
    let hashes: Vec<_> = found.iter().map(|(k, _)| k.hash.as_str()).collect();
    assert_eq!(hashes, ["a", "c"]);
    assert!(found.iter().all(|(_, file)| !file.is_empty()));
}

fn sticker(hash: &str, file: &str, sound: &str) -> Media {
    Media {
        source: b"key".to_vec(),
        file: file.into(),
        sticker: Sticker {
            feel: String::new(),
            hash: hash.into(),
            sounds: !sound.is_empty(),
            sound: sound.into(),
            moves: true,
        },
        ..Media::default()
    }
}

#[test]
fn only_saved_and_sent_stickers_are_kept_at_hand() {
    let s = store();
    let send = |sender: &str, id: &str, time, hash: &str| {
        let mut m = msg(sender, id, time, "");
        m.kind = Kind::Sticker;
        m.media = Some(sticker(hash, "", ""));
        s.insert_message(&m).unwrap();
    };
    send("x", "1", 1, "theirs");
    send("", "2", 2, "cat");
    send("", "3", 3, "dog");
    send("", "4", 4, "cat");
    assert!(s.saved_stickers().unwrap().is_empty());
    let hashes = |kept: Vec<Kept>| kept.into_iter().map(|k| k.hash).collect::<Vec<_>>();
    assert_eq!(hashes(s.used_stickers().unwrap()), ["cat", "dog"]);
    assert_eq!(hashes(s.received_stickers(0).unwrap()), ["theirs"]);
    assert!(s.received_stickers(1).unwrap().is_empty(), "too old");

    let saved = s.save_sticker(sticker("theirs", "a.webp", "a.ogg"), 5);
    assert!(saved.unwrap().is_some());
    let again = s.save_sticker(sticker("theirs", "b.webp", ""), 6);
    assert_eq!(again.unwrap(), None, "saved once");
    let kept = s.saved_stickers().unwrap();
    assert!(kept.len() == 1 && kept[0].sounds);
    // Its chat is nobody's business.
    assert!(s.chats().unwrap().iter().all(|c| c.id != STICKERS));
    assert!(s.pending().unwrap().iter().all(|m| m.key.chat != STICKERS));
    assert_eq!(s.used_stickers().unwrap().len(), 2);

    assert!(s.forget_sticker("theirs").unwrap());
    assert_eq!(s.trash().unwrap(), ["a.ogg", "a.webp"]);
}

#[test]
fn a_saved_sticker_gets_the_sound_it_has_in_chats() {
    let s = store();
    let silent = |source: &[u8]| {
        let mut m = sticker("song", "", "");
        (m.sticker.sounds, m.sticker.moves, m.source) = (false, false, source.to_vec());
        m
    };
    s.save_sticker(silent(b"phone"), 5).unwrap();
    s.complete_stickers().unwrap();
    assert!(!s.saved_stickers().unwrap()[0].sounds);
    let mut m = msg("x", "1", 9, "");
    m.kind = Kind::Sticker;
    let mut loud = silent(b"chat");
    (loud.sticker.sounds, loud.sticker.moves) = (true, true);
    m.media = Some(loud);
    s.insert_message(&m).unwrap();
    s.complete_stickers().unwrap();
    let kept = &s.saved_stickers().unwrap()[0];
    assert!(kept.sounds && kept.moves);
    assert_eq!(s.media(kept.row).unwrap().unwrap().source, b"chat");
}

#[test]
fn emoji_used_last_come_first() {
    let s = store();
    for (time, emoji) in [(1, "😀"), (2, "👍"), (3, "😀")] {
        s.use_emoji(emoji, time).unwrap();
    }
    assert_eq!(s.used_emoji().unwrap(), ["😀", "👍"]);
    for time in 0..50u8 {
        s.use_emoji(&time.to_string(), 10 + i64::from(time))
            .unwrap();
    }
    assert_eq!(s.used_emoji().unwrap().len(), 36);
}

#[test]
fn polls_tell_who_voted_and_places_where() {
    let s = store();
    s.set_person("x", "Dina").unwrap();
    let mut poll = msg("x", "1", 1, "Kapan?");
    poll.kind = Kind::Poll;
    s.insert_message(&poll).unwrap();
    let options = ["Sabtu".to_string(), "Minggu".to_string()];
    s.add_poll(&poll.key, &options, false, b"k").unwrap();
    s.vote(&poll.key, "x", &options[..1], 1).unwrap();
    s.vote(&poll.key, "", &options[..1], 2).unwrap();
    let mut place = msg("x", "2", 2, "Rumah");
    place.kind = Kind::Place;
    s.insert_message(&place).unwrap();
    let at = Place {
        north: -6_200_000,
        east: 106_800_000,
    };
    s.set_place(&place.key, at).unwrap();

    let found = s.messages("a", None, PAGE).unwrap();
    let first = &found[0].poll.as_ref().unwrap().options[0];
    assert_eq!((first.votes, first.mine), (2, true));
    assert_eq!(first.voters.len(), 1);
    assert_eq!(first.voters[0].name, "Dina");
    assert_eq!(found[1].place, Some(at));
    // The map stays when the same place is told again.
    let row = found[1].cursor.row;
    assert_eq!(s.map(row).unwrap(), Some(vec![]));
    s.set_map(row, b"map").unwrap();
    s.set_place(&place.key, at).unwrap();
    assert_eq!(s.map(row).unwrap().as_deref(), Some(&b"map"[..]));
    assert_eq!(s.map(found[0].cursor.row).unwrap(), None);
}

#[test]
fn a_search_can_stay_in_one_chat() {
    let s = store();
    s.upsert_chat("b", "Budi", false).unwrap();
    s.insert_message(&msg("x", "1", 1, "rapat")).unwrap();
    let mut other = msg("x", "2", 2, "rapat juga");
    other.key.chat = "b".into();
    s.insert_message(&other).unwrap();
    assert_eq!(s.search(None, "rapat", 10).unwrap().len(), 2);
    let found = s.search(Some("b"), "rapat", 10).unwrap();
    assert_eq!(bodies(found), ["rapat juga"]);
}

#[test]
fn joining_two_ids_keeps_the_pinned_message_and_admins() {
    let s = store();
    s.upsert_chat("7@lid", "", false).unwrap();
    s.insert_message(&NewMessage {
        key: MessageKey {
            chat: "7@lid".into(),
            ..key("7@lid", "1")
        },
        ..msg("7@lid", "1", 1, "alamat")
    })
    .unwrap();
    s.set_pinned_message("7@lid", "1").unwrap();
    s.set_admins("a", &["7@lid".into()]).unwrap();
    let pn = "62811@s.whatsapp.net";
    assert!(!s.may_manage("a", pn).unwrap());
    s.link("7@lid", pn).unwrap();
    assert!(s.may_manage("a", pn).unwrap() && s.may_manage("b", pn).unwrap());
    let chats = s.chats().unwrap();
    let chat = chats.iter().find(|c| c.id == pn).unwrap();
    assert_eq!(chat.pinned_message.as_ref().unwrap().line, "alamat");
}

#[test]
fn missed_calls_are_new_until_the_list_is_seen() {
    let s = store();
    let now = chrono::Utc::now().timestamp();
    let call = |id: &str, started, mine| PastCall {
        id: id.into(),
        chat: "7@lid".into(),
        name: String::new(),
        mine,
        video: false,
        started,
        seconds: 0,
        outcome: Outcome::Missed,
    };
    s.add_call(&call("old", now - 60, false)).unwrap();
    s.add_call(&call("new", now + 60, false)).unwrap();
    s.add_call(&call("mine", now + 60, true)).unwrap();
    assert_eq!(s.missed_calls().unwrap(), 1);
    s.db.execute("UPDATE calls SET started = started - 120", [])
        .unwrap();
    s.calls_seen().unwrap();
    assert_eq!(s.missed_calls().unwrap(), 0);
    // Someone at the top stays there under their number.
    s.set_favorite("7@lid", true).unwrap();
    s.set_favorite("7@lid", true).unwrap();
    s.link("7@lid", "628@s.whatsapp.net").unwrap();
    let ids: Vec<_> = s.favorites().unwrap().into_iter().map(|f| f.0).collect();
    assert_eq!(ids, ["628@s.whatsapp.net"]);
    s.set_favorite("628@s.whatsapp.net", false).unwrap();
    assert!(s.favorites().unwrap().is_empty());
}

#[test]
fn shared_groups_are_listed_with_their_members() {
    let s = store();
    s.set_me(&["me".into()]);
    for (id, name) in [("g2@g.us", "Zumba"), ("g1@g.us", "Arisan"), ("g3@g.us", "")] {
        s.upsert_chat(id, name, true).unwrap();
        let person = |id: &str| Member {
            id: id.into(),
            ..Member::default()
        };
        s.set_member_list(id, &[person("me"), person("ayu"), person("budi")])
            .unwrap();
    }
    s.upsert_chat("g4@g.us", "Tanpa Ayu", true).unwrap();
    s.set_person("ayu", "Ayu").unwrap();
    s.set_person("budi", "Budi").unwrap();
    let common = s.common_groups("ayu").unwrap();
    let ids: Vec<_> = common.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["g1@g.us", "g2@g.us"], "by name, and none without one");
    assert_eq!(common[0].people, format!("Ayu, Budi, {}", t("Kamu")));
    assert!(s.common_groups("someone").unwrap().is_empty());
    assert!(s.common_group("ayu").unwrap().is_some());
    assert!(s.common_group("someone").unwrap().is_none());
}

#[test]
fn a_chat_is_exported_from_its_first_message_on() {
    let s = store();
    // More than one page.
    for i in 0..1203 {
        s.insert_message(&msg("x", &format!("m{i}"), i, &format!("pesan {i}")))
            .unwrap();
    }
    let text = s.export("a").unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 1203);
    assert!(lines[0].ends_with(": pesan 0") && lines[1202].ends_with(": pesan 1202"));
    s.clear_chat("a").unwrap();
    assert_eq!(s.export("a").unwrap(), "");
}
