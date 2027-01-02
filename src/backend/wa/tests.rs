use super::*;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use whatsapp_rust::wacore::types::message::{MessageInfo, MessageSource};
use whatsapp_rust::waproto::protobuf::MessageField;

const ME: &str = "628111@s.whatsapp.net";
const ME_LID: &str = "1@lid";
const RANI: &str = "628222@s.whatsapp.net";
const RANI_LID: &str = "2@lid";
const GROUP: &str = "99@g.us";
const T: i64 = 1_767_225_600;

fn jid(s: &str) -> Jid {
    s.parse().unwrap()
}

/// `alt` is the sender's other id, if WhatsApp told us.
fn inbound(chat: &str, sender: &str, alt: &str, id: &str, message: wa::Message) -> InboundMessage {
    let source = MessageSource {
        chat: jid(chat),
        sender: jid(sender),
        is_from_me: sender == ME || sender == ME_LID,
        is_group: chat.ends_with("g.us"),
        sender_alt: (!alt.is_empty()).then(|| jid(alt)),
        ..Default::default()
    };
    let info = MessageInfo {
        source,
        id: id.into(),
        push_name: "Rani".into(),
        timestamp: whatsapp_rust::time::from_secs(T).unwrap(),
        ..Default::default()
    };
    InboundMessage::builder()
        .message(Arc::new(message))
        .info(Arc::new(info))
        .build()
}

fn key(from_me: bool, participant: Option<&str>, id: &str) -> wa::MessageKey {
    let mut key = wa::MessageKey::default();
    key.from_me = Some(from_me);
    key.participant = participant.map(Into::into);
    key.id = Some(id.into());
    key
}

fn protocol(
    kind: wa::message::protocol_message::Type,
    key: wa::MessageKey,
    text: &str,
) -> wa::Message {
    let mut p = wa::message::ProtocolMessage::default();
    p.r#type = Some(kind);
    p.key = MessageField::some(key);
    p.edited_message = MessageField::some(wa::Message::text(text));
    let mut m = wa::Message::default();
    m.protocol_message = MessageField::some(p);
    m
}

fn reaction(key: wa::MessageKey, emoji: &str) -> wa::Message {
    let mut r = wa::message::ReactionMessage::default();
    r.key = MessageField::some(key);
    r.text = Some(emoji.into());
    let mut m = wa::Message::default();
    m.reaction_message = MessageField::some(r);
    m
}

/// Runs `test` with an engine that has no network, and what it told the UI.
fn with_engine(test: impl FnOnce(&mut Engine, &Receiver<UiUpdate>)) {
    let mut store = Store::in_memory().unwrap();
    let (out, updates) = std::sync::mpsc::channel();
    let send: Updates = Arc::new(move |u| out.send(u).unwrap());
    let mut engine = Engine::new(&mut store, &send);
    engine.me = vec![ME.into(), ME_LID.into()];
    test(&mut engine, &updates);
}

impl Engine<'_> {
    fn receive(&mut self, m: InboundMessage) {
        let (done, mut stored) = oneshot::channel();
        self.input(From::Messages(vec![m], done)).unwrap();
        assert!(stored.try_recv().unwrap(), "stored before acknowledging");
    }

    fn all(&self, chat: &str) -> Vec<Message> {
        self.store.messages(chat, None, 100).unwrap()
    }

    fn text(&mut self, chat: &str, text: &str) {
        self.command(Command::SendText {
            chat: chat.into(),
            text: text.into(),
            quoted: None,
            mentions: vec![],
        })
        .unwrap();
    }
}

#[test]
fn redelivered_messages_are_stored_once() {
    with_engine(|e, _| {
        for _ in 0..2 {
            e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("halo")));
        }
        let m = e.all(RANI);
        assert_eq!((m.len(), m[0].body.as_str()), (1, "halo"));
        let chat = &e.store.chats().unwrap()[0];
        assert_eq!((chat.name.as_str(), chat.unread), ("~Rani", 1));
    });
}

#[test]
fn both_ids_of_a_person_end_up_in_one_chat() {
    with_engine(|e, updates| {
        e.receive(inbound(RANI_LID, RANI_LID, "", "A", wa::Message::text("a")));
        e.receive(inbound(RANI, RANI, "", "B", wa::Message::text("b")));
        assert_eq!(e.store.chats().unwrap().len(), 2);
        // The next message reveals that they are the same person.
        let c = inbound(RANI_LID, RANI_LID, RANI, "C", wa::Message::text("c"));
        e.receive(c);
        let chats = e.store.chats().unwrap();
        assert_eq!((chats.len(), chats[0].unread), (1, 3));
        let m = e.all(RANI);
        assert_eq!(m.len(), 3);
        assert!(m.iter().all(|m| m.key.sender == RANI));
        // Replies still go to the id each message came from.
        assert_eq!(m[0].address, RANI_LID);
        let moved = |u: &UiUpdate| matches!(u, UiUpdate::ChatMoved { from, to } if from == RANI_LID && to == RANI);
        assert!(updates.try_iter().any(|u| moved(&u)));
    });
}

#[test]
fn edits_and_deletions_apply_only_to_the_senders_own_message() {
    use wa::message::protocol_message::Type::{MESSAGE_EDIT, REVOKE};
    with_engine(|e, _| {
        let eve = "628333@s.whatsapp.net";
        e.receive(inbound(GROUP, RANI, "", "A", wa::Message::text("asli")));
        let edit = |text| protocol(MESSAGE_EDIT, key(true, None, "A"), text);
        e.receive(inbound(GROUP, eve, "", "E1", edit("palsu")));
        assert_eq!(e.all(GROUP)[0].body, "asli");
        e.receive(inbound(GROUP, RANI, "", "E2", edit("baru")));
        let m = &e.all(GROUP)[0];
        assert!(m.edited && m.body == "baru");
        let revoke = protocol(REVOKE, key(true, None, "A"), "");
        e.receive(inbound(GROUP, eve, "", "R1", revoke.clone()));
        assert!(!e.all(GROUP)[0].revoked);
        e.receive(inbound(GROUP, RANI, "", "R2", revoke));
        let m = &e.all(GROUP)[0];
        assert!(m.revoked && m.body.is_empty());
        assert_eq!(e.all(GROUP).len(), 1, "changes are not messages");
    });
}

#[test]
fn reactions_find_their_message_from_every_point_of_view() {
    with_engine(|e, _| {
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("dari Rani")));
        e.receive(inbound(RANI, ME, "", "B", wa::Message::text("dari aku")));
        e.receive(inbound(
            RANI,
            RANI,
            "",
            "1",
            reaction(key(true, None, "A"), "👍"),
        ));
        e.receive(inbound(
            RANI,
            RANI,
            "",
            "2",
            reaction(key(false, None, "B"), "❤️"),
        ));
        e.receive(inbound(
            RANI,
            ME,
            "",
            "3",
            reaction(key(false, None, "A"), "👍"),
        ));
        let m = e.all(RANI);
        assert_eq!(m[0].reactions, [("👍".to_string(), 2)]);
        assert_eq!(m[1].reactions, [("❤️".to_string(), 1)]);
        // In a group the author is named, here by our hidden id.
        e.receive(inbound(GROUP, ME, "", "C", wa::Message::text("grup")));
        let mine = reaction(key(false, Some(ME_LID), "C"), "🙏");
        e.receive(inbound(GROUP, RANI, "", "4", mine));
        assert_eq!(e.all(GROUP)[0].reactions, [("🙏".to_string(), 1)]);
    });
}

#[test]
fn nothing_visible_is_dropped_and_view_once_is_never_kept() {
    with_engine(|e, _| {
        let mut picture = wa::message::ImageMessage::default();
        picture.caption = Some("rahasia".into());
        let mut image = wa::Message::default();
        image.image_message = MessageField::some(picture);
        let mut inner = wa::message::FutureProofMessage::default();
        inner.message = MessageField::some(image.clone());
        let mut once = wa::Message::default();
        once.view_once_message_v2 = MessageField::some(inner);
        let mut sticker = wa::Message::default();
        sticker.sticker_message = MessageField::some(Default::default());
        let mut keys = wa::Message::default();
        keys.sender_key_distribution_message = MessageField::some(Default::default());
        for (id, m) in [("1", image), ("2", once), ("3", sticker), ("4", keys)] {
            e.receive(inbound(RANI, RANI, "", id, m));
        }
        let shown: Vec<_> = e.all(RANI).into_iter().map(|m| (m.kind, m.body)).collect();
        assert_eq!(
            shown,
            [
                (Kind::Image, "rahasia".to_string()),
                (Kind::Once, String::new()),
                (Kind::Sticker, String::new())
            ]
        );
        // Channels are fetched when looked at.
        let post = inbound(
            "5@newsletter",
            "5@newsletter",
            "",
            "5",
            wa::Message::text("x"),
        );
        e.receive(post);
        assert_eq!(e.store.chats().unwrap().len(), 1);
    });
}

#[test]
fn an_undecryptable_message_waits_for_its_resend() {
    with_engine(|e, _| {
        let m = inbound(RANI, RANI, "", "A", wa::Message::text("akhirnya"));
        e.ingest(|i| i.undecryptable(&m.info)).unwrap();
        assert_eq!(e.all(RANI)[0].kind, Kind::Waiting);
        e.receive(m.clone());
        // A late failure report must not hide the text again.
        e.ingest(|i| i.undecryptable(&m.info)).unwrap();
        let all = e.all(RANI);
        assert_eq!((all.len(), all[0].body.as_str()), (1, "akhirnya"));
        assert_eq!(e.store.chats().unwrap()[0].unread, 1);
    });
}

fn sent_ids(e: &Engine) -> Vec<String> {
    let sent = e.sent.borrow();
    let ids = sent.iter().filter_map(|j| match j {
        Job::Text { id, .. } => Some(id.clone()),
        _ => None,
    });
    ids.collect()
}

#[test]
fn messages_written_offline_go_out_in_order_after_reconnecting() {
    with_engine(|e, _| {
        e.store.upsert_chat(RANI, "", false).unwrap();
        e.text(RANI, "satu");
        e.text(RANI, "dua");
        assert!(sent_ids(e).is_empty());
        e.connected().unwrap();
        assert_eq!(sent_ids(e), ["test-0", "test-1"]);
        // Lost connection before WhatsApp accepted them: same ids again.
        e.input(From::SendFailed("test-0".into())).unwrap();
        assert_eq!(e.all(RANI)[0].status, Status::Failed);
        e.command(Command::Retry {
            target: e.all(RANI)[0].key.clone(),
        })
        .unwrap();
        assert_eq!(sent_ids(e), ["test-0", "test-1", "test-0"]);
        e.online = false;
        e.input(From::SendFailed("test-1".into())).unwrap();
        assert_eq!(e.all(RANI)[1].status, Status::Pending);
    });
}

#[test]
fn own_messages_come_last_even_when_the_pc_clock_is_slow() {
    with_engine(|e, _| {
        let hours_ahead = now() + 7 * 3600;
        let mut m = inbound(RANI, RANI, "", "A", wa::Message::text("lama"));
        let mut info = (*m.info).clone();
        info.timestamp = whatsapp_rust::time::from_secs(hours_ahead).unwrap();
        m.info = Arc::new(info);
        e.receive(m);
        e.text(RANI, "baru");
        let all = e.all(RANI);
        assert_eq!(all[1].body, "baru");
        // WhatsApp's own time replaces our guess, and corrects the next one.
        let ack = whatsapp_rust::types::events::ServerAck::builder()
            .id(all[1].key.id.clone())
            .class("message".to_string())
            .timestamp(whatsapp_rust::time::from_secs(hours_ahead + 60).unwrap())
            .build();
        e.event(&Arc::new(Event::ServerAck(ack))).unwrap();
        let sent = &e.all(RANI)[1];
        assert_eq!(
            (sent.status, sent.cursor.timestamp),
            (Status::Sent, hours_ahead + 60)
        );
        assert!((e.server_now() - hours_ahead - 60).abs() <= 2);
    });
}

#[test]
fn forwarding_works_with_an_outdated_id_and_is_marked() {
    with_engine(|e, updates| {
        e.receive(inbound(
            RANI_LID,
            RANI_LID,
            "",
            "A",
            wa::Message::text("kabar"),
        ));
        let source = e.all(RANI_LID)[0].key.clone();
        e.ingest(|i| i.link(&jid(RANI_LID), &jid(RANI))).unwrap();
        e.store.upsert_chat(GROUP, "Grup", true).unwrap();
        e.connected().unwrap();
        e.command(Command::Forward {
            sources: vec![source.clone()],
            chats: vec![GROUP.into(), RANI_LID.into()],
        })
        .unwrap();
        for chat in [GROUP, RANI] {
            let m = e.all(chat).pop().unwrap();
            assert!(m.forwarded && m.body == "kabar" && m.key.from_me());
        }
        let sent = e.sent.borrow();
        let forwarded = |j: &&Job| {
            matches!(
                j,
                Job::Text {
                    forwarded: true,
                    ..
                }
            )
        };
        assert_eq!(sent.iter().filter(forwarded).count(), 2);
        drop(sent);
        // Never fail silently.
        updates.try_iter().for_each(drop);
        let missing = MessageKey {
            id: "x".into(),
            ..source
        };
        e.command(Command::Forward {
            sources: vec![missing],
            chats: vec![],
        })
        .unwrap();
        assert!(updates.try_iter().any(|u| matches!(u, UiUpdate::Error(_))));
    });
}

#[test]
fn members_are_offered_before_whatsapp_answers() {
    with_engine(|e, updates| {
        e.receive(inbound(
            GROUP,
            RANI_LID,
            RANI,
            "A",
            wa::Message::text("hai"),
        ));
        updates.try_iter().for_each(drop);
        e.command(Command::LoadMembers { chat: GROUP.into() })
            .unwrap();
        let expected = Mention {
            address: RANI_LID.into(),
            name: "~Rani".into(),
        };
        let offered = |u: UiUpdate| matches!(u, UiUpdate::Members { members, .. } if members == [expected.clone()]);
        assert!(updates.try_iter().any(offered));
    });
}

#[test]
fn group_ticks_wait_for_everyone() {
    with_engine(|e, _| {
        e.store.upsert_chat(GROUP, "Grup", true).unwrap();
        e.store.set_members(GROUP, 3).unwrap();
        e.text(GROUP, "halo");
        let status = |e: &Engine| e.all(GROUP)[0].status;
        let receipt = |person: &str, s| {
            e.store.group_receipt("test-0", person, s).unwrap();
            status(e)
        };
        assert_eq!(receipt("a", Status::Read), Status::Pending);
        assert_eq!(receipt("a", Status::Delivered), Status::Pending);
        assert_eq!(receipt("b", Status::Delivered), Status::Delivered);
        assert_eq!(receipt("b", Status::Read), Status::Read);
    });
}

#[test]
fn a_seen_status_is_reported_to_all_statuses_and_names_its_author() {
    let (rani, group, status) = (jid(RANI), jid(GROUP), jid(crate::model::STATUS));
    let to = |chat| outbox::receipt_for(chat, &rani);
    assert_eq!(to(&status), (&status, Some(&rani)));
    assert_eq!(to(&group), (&group, Some(&rani)));
    assert_eq!(to(&rani), (&rani, None));
}

#[test]
fn read_receipts_wait_for_a_connection_and_go_to_the_right_sender() {
    with_engine(|e, _| {
        let eve = "628333@s.whatsapp.net";
        for (sender, id) in [(RANI, "1"), (eve, "2"), (RANI, "3")] {
            e.receive(inbound(GROUP, sender, "", id, wa::Message::text("x")));
        }
        let read = Command::MarkRead { chat: GROUP.into() };
        e.command(read).unwrap();
        assert_eq!(e.store.chats().unwrap()[0].unread, 0);
        assert!(e.sent.borrow().is_empty());
        // Arrived after reading, so it must not be reported as read.
        e.receive(inbound(GROUP, eve, "", "4", wa::Message::text("x")));
        e.connected().unwrap();
        let sent = e.sent.borrow();
        let reads = sent.iter().find_map(|j| match j {
            Job::Read {
                count, by_sender, ..
            } => Some((*count, by_sender.clone())),
            _ => None,
        });
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let expected = vec![(jid(RANI), ids(&["3", "1"])), (jid(eve), ids(&["2"]))];
        assert_eq!(reads, Some((3, expected)));
        drop(sent);
        e.input(From::ReadsSent(GROUP.into(), 3)).unwrap();
        assert!(e.store.unsent_reads().unwrap().is_empty());
    });
}

/// What another of our devices says it read, or looked at.
fn read_self(chat: &str, ids: &[&str]) -> From {
    let source = MessageSource {
        chat: jid(chat),
        sender: jid(ME),
        is_from_me: true,
        ..Default::default()
    };
    let receipt = whatsapp_rust::types::events::Receipt::builder()
        .message_ids(ids.iter().map(|&i| i.into()).collect())
        .source(source)
        .timestamp(Default::default())
        .r#type(ReceiptType::ReadSelf)
        .offline(true)
        .build();
    From::Event(Arc::new(Event::Receipt(receipt)))
}

#[test]
fn a_read_on_the_phone_may_come_before_the_message() {
    with_engine(|e, _| {
        e.input(read_self(RANI, &["1", "2"])).unwrap();
        for id in ["1", "2", "3"] {
            e.receive(inbound(RANI, RANI, "", id, wa::Message::text("x")));
        }
        assert_eq!(e.store.chats().unwrap()[0].unread, 1);
    });
}

#[test]
fn a_status_looked_at_on_the_phone_may_come_before_the_status() {
    with_engine(|e, _| {
        let status = crate::model::STATUS;
        e.input(read_self(status, &["S"])).unwrap();
        e.receive(inbound(status, RANI, "", "S", wa::Message::text("pantai")));
        assert!(!e.store.see_status("S").unwrap(), "seen already");
    });
}

#[test]
fn reading_on_the_phone_leaves_only_newer_messages_unread() {
    with_engine(|e, _| {
        for id in ["1", "2", "3"] {
            e.receive(inbound(RANI, RANI, "", id, wa::Message::text("x")));
        }
        assert!(e.store.read_elsewhere(RANI, &["2".into()]).unwrap());
        assert_eq!(e.store.chats().unwrap()[0].unread, 1);
        e.receive(inbound(
            RANI,
            ME,
            "",
            "4",
            wa::Message::text("balas dari HP"),
        ));
        assert_eq!(e.store.chats().unwrap()[0].unread, 0);
    });
}

#[test]
fn mentions_are_shown_by_name_and_sent_by_id() {
    with_engine(|e, _| {
        e.store.link(RANI_LID, RANI).unwrap();
        e.store.set_person(RANI, "Rani Putri").unwrap();
        let mut context = wa::ContextInfo::default();
        context.mentioned_jid = vec![RANI_LID.into()];
        let m = wa::Message::text_with_context("halo @2, siap?", context);
        e.receive(inbound(GROUP, "628333@s.whatsapp.net", "", "A", m));
        let m = e.all(GROUP).remove(0);
        assert_eq!(m.body, "halo @Rani Putri, siap?");
        let sent = to_wire(m.body, m.mentions);
        assert_eq!(sent, ("halo @2, siap?".into(), vec![RANI_LID.into()]));
        let person = |name: &str, address: &str| Mention {
            name: name.into(),
            address: address.into(),
        };
        let people = vec![
            person("Ani", "5@lid"),
            person("Anita", "6@lid"),
            person("Budi", "7@lid"),
        ];
        let sent = to_wire("@Anita @Ani".into(), people);
        assert_eq!(sent, ("@6 @5".into(), vec!["6@lid".into(), "5@lid".into()]));
    });
}

#[test]
fn disappearing_messages_disappear_here_too() {
    with_engine(|e, _| {
        let mut m = inbound(RANI, RANI, "", "A", wa::Message::text("sebentar"));
        m.ephemeral_expiration = Some(60);
        e.receive(m);
        assert_eq!(e.store.expiration(RANI).unwrap(), 60);
        assert!(e.store.purge_expired(T + 59).unwrap().is_empty());
        assert_eq!(e.store.purge_expired(T + 60).unwrap(), [RANI]);
        assert!(e.all(RANI).is_empty());
    });
}

#[test]
fn history_keeps_order_status_and_reactions() {
    with_engine(|e, _| {
        let old = |id: &str, from_me: bool, t: i64, m: wa::Message| {
            let mut w = wa::WebMessageInfo::default();
            w.key = MessageField::some(key(from_me, None, id));
            w.message = MessageField::some(m);
            w.message_timestamp = Some(t as u64);
            w.status = Some(wa::web_message_info::Status::READ);
            w
        };
        let mut liked = old("2", true, T, wa::Message::text("dua"));
        let mut r = wa::Reaction::default();
        r.key = MessageField::some(key(false, None, "x"));
        r.text = Some("👍".into());
        liked.reactions = vec![r];
        let mut deleted = old("3", false, T + 5, wa::Message::default());
        deleted.message_stub_type = Some(wa::web_message_info::StubType::REVOKE);
        let newest_first = [
            deleted,
            liked,
            old("1", false, T, wa::Message::text("satu")),
        ];
        let mut c = wa::Conversation::default();
        c.id = RANI_LID.into();
        c.pn_jid = Some(RANI.into());
        c.name = Some("Rani".into());
        c.unread_count = Some(2);
        c.messages = newest_first
            .into_iter()
            .map(|w| {
                let mut m = wa::HistorySyncMsg::default();
                m.message = MessageField::some(w);
                m
            })
            .collect();
        for _ in 0..2 {
            e.ingest(|i| i.history(&c)).unwrap();
        }
        let m = e.all(RANI);
        let ids: Vec<_> = m.iter().map(|m| m.key.id.as_str()).collect();
        assert_eq!(ids, ["1", "2", "3"]);
        assert_eq!(m[1].status, Status::Read);
        assert_eq!(m[1].reactions, [("👍".to_string(), 1)]);
        assert!(m[2].revoked);
        let chat = &e.store.chats().unwrap()[0];
        assert_eq!((chat.name.as_str(), chat.unread), ("~Rani", 2));
    });
}

#[test]
fn only_our_own_sent_messages_can_be_changed() {
    with_engine(|e, updates| {
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("a")));
        e.online = true;
        let target = e.all(RANI)[0].key.clone();
        e.command(Command::Revoke {
            target: target.clone(),
        })
        .unwrap();
        assert!(updates.try_iter().any(|u| matches!(u, UiUpdate::Error(_))));
        assert!(e.sent.borrow().is_empty());
        e.command(Command::React {
            target,
            emoji: "👍".into(),
        })
        .unwrap();
        assert!(
            matches!(&e.sent.borrow()[..], [Job::Change { author: Some(a), .. }] if *a == jid(RANI))
        );
    });
}

// The app had that name on Windows only, and only there does an open file hold its folder.
#[cfg(windows)]
#[test]
fn data_of_the_old_app_is_moved_once_it_is_closed() {
    let root = std::env::temp_dir().join(format!("walrust-adopt-{}", std::process::id()));
    let (old, new) = (root.join("Enteng"), root.join("Walrust"));
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("session.db"), "sesi").unwrap();
    let open = lock(&old).unwrap();
    assert!(adopt_old_data(&new).is_err());
    assert!(old.exists() && !new.exists());
    drop(open);
    adopt_old_data(&new).unwrap();
    assert_eq!(std::fs::read(new.join("session.db")).unwrap(), b"sesi");
    assert!(!old.exists());
    // Never replaces data that is already there.
    std::fs::create_dir_all(&old).unwrap();
    adopt_old_data(&new).unwrap();
    assert!(old.exists() && new.join("session.db").exists());
    std::fs::remove_dir_all(&root).unwrap();
}

fn photo(caption: &str) -> wa::Message {
    let mut image = wa::message::ImageMessage::default();
    image.direct_path = Some("/v/foto".into());
    image.media_key = Some(vec![7; 32]);
    image.file_length = Some(1234);
    (image.width, image.height) = (Some(1600), Some(900));
    image.mimetype = Some("image/jpeg".into());
    image.caption = Some(caption.into());
    image.jpeg_thumbnail = Some(vec![1, 2, 3]);
    let mut context = wa::ContextInfo::default();
    context.stanza_id = Some("Q".into());
    image.context_info = MessageField::some(context);
    let mut m = wa::Message::default();
    m.image_message = MessageField::some(image);
    m
}

/// The second, sharp upload of a photo, or another one that belongs to it.
fn child_of(
    first: wa::MessageKey,
    kind: wa::message_association::AssociationType,
    path: &str,
) -> wa::Message {
    let mut sharp = photo("");
    let image = sharp.image_message.as_option_mut().unwrap();
    image.direct_path = Some(path.into());
    (image.width, image.height) = (Some(4000), Some(2250));
    image.jpeg_thumbnail = None;
    let mut link = wa::MessageAssociation::default();
    link.association_type = Some(kind);
    link.parent_message_key = MessageField::some(first);
    let mut context = wa::MessageContextInfo::default();
    context.message_association = MessageField::some(link);
    let mut around = wa::message::FutureProofMessage::default();
    around.message = MessageField::some(sharp);
    let mut m = wa::Message::default();
    m.associated_child_message = MessageField::some(around);
    m.message_context_info = MessageField::some(context);
    m
}

#[test]
fn a_photo_in_two_qualities_is_one_message() {
    use wa::message_association::AssociationType as A;
    let width = |e: &Engine, i: usize| e.all(RANI)[i].media.as_ref().unwrap().width;
    let sharp = |id: &str| child_of(key(true, None, id), A::HD_IMAGE_DUAL_UPLOAD, "/v/tajam");
    with_engine(|e, updates| {
        e.folder = std::env::temp_dir().join(format!("walrust-twin-{}", std::process::id()));
        // As it usually comes; the smaller one was looked at already.
        e.receive(inbound(RANI, ME, "", "SD", photo("pantai")));
        let row = e.all(RANI)[0].cursor.row;
        let first = e.store.media(row).unwrap().unwrap().source;
        let (name, path) = media::new_file(&e.folder, "", "image/jpeg").unwrap();
        e.fetched(row, &first, Some((name, None))).unwrap();
        for _ in 0..2 {
            e.receive(inbound(RANI, ME, "", "HD", sharp("SD")));
        }
        assert_eq!((e.all(RANI).len(), width(e, 0)), (1, 4000));
        let stored = e.store.media(row).unwrap().unwrap();
        let kept = (stored.file.as_str(), stored.thumbnail.as_slice());
        assert_eq!(kept, ("", &[1, 2, 3][..]));
        assert_eq!(e.all(RANI)[0].body, "pantai");
        e.tick(e.purge_at, T).unwrap();
        assert!(!path.exists());
        // The smaller one was still on its way.
        let (name, path) = media::new_file(&e.folder, "", "image/jpeg").unwrap();
        e.fetched(row, &first, Some((name, None))).unwrap();
        assert!(!path.exists());
        assert_eq!(e.store.media(row).unwrap().unwrap().file, "");
        std::fs::remove_dir_all(&e.folder).unwrap();

        // The other way around, from somebody else: told once, with its words.
        arrivals(updates);
        let theirs = |id| child_of(key(true, None, id), A::HD_IMAGE_DUAL_UPLOAD, "/v/tajam");
        e.receive(inbound(RANI, RANI, "", "HD2", theirs("SD2")));
        e.receive(inbound(RANI, RANI, "", "SD2", photo("senja")));
        assert_eq!(arrivals(updates).len(), 1);
        assert_eq!((e.all(RANI).len(), width(e, 1)), (2, 4000));
        let m = &e.all(RANI)[1];
        assert_eq!((m.key.id.as_str(), m.body.as_str()), ("SD2", "senja"));
        assert_eq!(e.store.unread(RANI).unwrap(), 1);

        // Other codings and originals add nothing, and photos of an album are their own.
        for (id, kind) in [("O", A::ORIGINAL_IMAGE_DUAL_UPLOAD), ("M", A::MOTION_PHOTO)] {
            let extra = child_of(key(true, None, "SD2"), kind, "/v/lain");
            e.receive(inbound(RANI, RANI, "", id, extra));
        }
        assert_eq!((e.all(RANI).len(), width(e, 1)), (2, 4000));
        let mut album = photo("");
        let link = child_of(key(true, None, "ALBUM"), A::MEDIA_ALBUM, "/v/album");
        album.message_context_info = link.message_context_info;
        e.receive(inbound(RANI, RANI, "", "A1", album));
        assert_eq!(e.all(RANI).len(), 3);

        // Deleted before the sharp one came: it stays deleted.
        e.receive(inbound(RANI, RANI, "", "SD3", photo("")));
        let revoke = wa::message::protocol_message::Type::REVOKE;
        let revoke = protocol(revoke, key(false, None, "SD3"), "");
        e.receive(inbound(RANI, RANI, "", "R", revoke));
        e.receive(inbound(RANI, RANI, "", "HD3", theirs("SD3")));
        let gone = &e.all(RANI)[3];
        assert!(gone.revoked && gone.media.is_none());
        assert_eq!(e.all(RANI).len(), 4);
    });
    // From the history of the phone, where the older one comes in a later part.
    with_engine(|e, _| {
        let old = |id: &str, m: wa::Message| {
            let mut info = wa::WebMessageInfo::default();
            info.key = MessageField::some(key(true, None, id));
            info.message = MessageField::some(m);
            info.message_timestamp = Some(T as u64);
            let mut part = wa::Conversation::default();
            part.id = RANI.into();
            let mut m = wa::HistorySyncMsg::default();
            m.message = MessageField::some(info);
            part.messages = vec![m];
            part
        };
        for part in [old("HD", sharp("SD")), old("SD", photo("pantai"))] {
            e.ingest(|i| i.history(&part)).unwrap();
        }
        let m = e.all(RANI);
        assert_eq!((m.len(), m[0].body.as_str()), (1, "pantai"));
        assert_eq!(width(e, 0), 4000);
    });
}

fn arrivals(updates: &Receiver<UiUpdate>) -> Vec<(String, String)> {
    let arrived = updates.try_iter().filter_map(|u| match u {
        UiUpdate::Arrived {
            chat_name, message, ..
        } => Some((chat_name, message.body)),
        _ => None,
    });
    arrived.collect()
}

#[test]
fn photos_keep_their_source_and_can_be_forwarded_without_uploading() {
    with_engine(|e, _| {
        e.clock_skew = T - now();
        e.receive(inbound(RANI, RANI, "", "P", photo("pantai")));
        let m = e.all(RANI).remove(0);
        let info = m.media.clone().unwrap();
        assert_eq!((m.kind, m.body.as_str()), (Kind::Image, "pantai"));
        assert_eq!((info.width, info.height, info.size), (1600, 900, 1234));
        let stored = e.store.media(m.cursor.row).unwrap().unwrap();
        assert_eq!(stored.thumbnail, [1, 2, 3]);
        // Neither the caption nor the quote may leak into a forwarded copy.
        let kept = files::message(&stored, String::new(), None).unwrap();
        let image = kept.image_message.as_option().unwrap();
        assert!(image.caption.is_none() && !image.context_info.is_set());

        e.online = true;
        e.store.upsert_chat(GROUP, "Arisan", true).unwrap();
        e.command(Command::Forward {
            sources: vec![m.key],
            chats: vec![GROUP.into()],
        })
        .unwrap();
        let sent = e.sent.borrow();
        let job = sent.iter().find_map(|j| match j {
            Job::Text {
                media: Some(media),
                body,
                forwarded: true,
                ..
            } => Some((media, body)),
            _ => None,
        });
        let (media, body) = job.expect("forwarded at once");
        assert_eq!(
            (media.source.clone(), body.as_str()),
            (stored.source, "pantai")
        );
        let wire = files::message(media, body.clone(), None).unwrap();
        let image = wire.image_message.as_option().unwrap();
        assert_eq!(image.direct_path.as_deref(), Some("/v/foto"));
        assert_eq!(image.caption.as_deref(), Some("pantai"));
    });
}

#[test]
fn view_once_photos_are_never_kept() {
    with_engine(|e, _| {
        let mut m = photo("rahasia");
        if let Some(image) = m.image_message.as_option_mut() {
            image.view_once = Some(true);
        }
        e.receive(inbound(RANI, RANI, "", "V", m));
        let m = e.all(RANI).remove(0);
        assert_eq!((m.kind, m.body.as_str()), (Kind::Once, ""));
        assert!(m.media.is_none());
    });
}

#[test]
fn our_files_wait_for_their_upload_and_keep_their_caption() {
    with_engine(|e, _| {
        e.online = true;
        let media = Media {
            name: "nota.pdf".into(),
            file: "a/nota.pdf".into(),
            ..Media::default()
        };
        let mut uploaded = wa::Message::default();
        let mut document = wa::message::DocumentMessage::default();
        document.direct_path = Some("/v/nota".into());
        document.media_key = Some(vec![7; 32]);
        document.file_name = Some("nota.pdf".into());
        uploaded.document_message = MessageField::some(document);
        let source = files::describe(&uploaded).unwrap().source;

        e.store.upsert_chat(RANI, "", false).unwrap();
        e.input(From::Prepared(Box::new(Outgoing {
            chat: RANI.into(),
            kind: Kind::Document,
            body: ingest::with_name("nota.pdf", "ini ya"),
            mentions: vec![],
            quoted_id: None,
            forwarded: false,
            media: Some(media),
        })))
        .unwrap();
        let m = e.all(RANI).remove(0);
        assert_eq!(m.status, Status::Pending);
        assert!(
            e.sent.borrow().is_empty(),
            "nothing to send before the upload"
        );
        // Text written meanwhile does not wait for the file.
        e.text(RANI, "duluan");
        assert_eq!(e.sent.borrow().len(), 1);

        e.input(From::Uploaded {
            row: m.cursor.row,
            id: m.key.id.clone(),
            source: Some(source),
        })
        .unwrap();
        let captions: Vec<_> = e
            .sent
            .borrow()
            .iter()
            .filter_map(|j| match j {
                Job::Text { media, body, .. } => media.as_ref().map(|_| body.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(captions, ["ini ya"]);
    });
}

#[test]
fn a_failed_upload_can_be_retried_but_not_while_offline() {
    with_engine(|e, _| {
        e.online = true;
        e.store.upsert_chat(RANI, "", false).unwrap();
        let outgoing = Outgoing {
            chat: RANI.into(),
            kind: Kind::Image,
            body: String::new(),
            mentions: vec![],
            quoted_id: None,
            forwarded: false,
            media: Some(Media::default()),
        };
        e.input(From::Prepared(Box::new(outgoing))).unwrap();
        let m = e.all(RANI).remove(0);
        let failed = || From::Uploaded {
            row: m.cursor.row,
            id: m.key.id.clone(),
            source: None,
        };
        e.online = false;
        e.input(failed()).unwrap();
        assert_eq!(e.all(RANI)[0].status, Status::Pending);
        assert!(e.uploading.is_empty());
        e.online = true;
        e.send_pending().unwrap();
        assert_eq!(e.uploading.len(), 1, "tried again after reconnecting");
        e.input(failed()).unwrap();
        assert_eq!(e.all(RANI)[0].status, Status::Failed);
    });
}

#[test]
fn only_new_messages_from_others_in_unmuted_chats_notify() {
    with_engine(|e, updates| {
        e.store.upsert_chat(GROUP, "Arisan", true).unwrap();
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("halo")));
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("halo")));
        e.receive(inbound(RANI, ME, "", "B", wa::Message::text("dari HP")));
        e.receive(inbound(GROUP, RANI, "", "C", wa::Message::text("arisan")));
        let expected = [("~Rani", "halo"), ("Arisan", "arisan")];
        assert_eq!(
            arrivals(updates),
            expected.map(|(a, b)| (a.into(), b.into()))
        );

        e.store.set_muted(GROUP, ingest::muted_until(-1)).unwrap();
        e.receive(inbound(GROUP, RANI, "", "D", wa::Message::text("sunyi")));
        let mut late = inbound(RANI, RANI, "", "E", wa::Message::text("tadi malam"));
        Arc::make_mut(&mut late.info).is_offline = true;
        e.receive(late);
        assert_eq!(arrivals(updates), []);
        assert_eq!(e.all(RANI).len(), 3, "stored all the same");

        e.store.set_muted(GROUP, 1).unwrap();
        e.receive(inbound(GROUP, RANI, "", "F", wa::Message::text("lagi")));
        assert_eq!(arrivals(updates).len(), 1, "a mute that ended");
    });
}

#[test]
fn a_missed_call_is_told_once_and_an_answered_one_not() {
    with_engine(|e, updates| {
        e.ring("c1", &jid(RANI), None, false, None).unwrap();
        e.ring("c1", &jid(RANI), None, false, None).unwrap();
        e.ring("own", &jid(ME), None, false, None).unwrap();
        let rings = |u: &UiUpdate| matches!(u, UiUpdate::Ringing { .. });
        assert_eq!(updates.try_iter().filter(rings).count(), 1);
        e.call_over("c1", true, T).unwrap();
        e.call_over("c1", true, T).unwrap();
        let notice = |u: &UiUpdate| matches!(u, UiUpdate::Notice { .. });
        assert_eq!(updates.try_iter().filter(notice).count(), 1);
        assert_eq!(e.all(RANI)[0].kind, Kind::Call);
        assert_eq!(e.store.chats().unwrap()[0].unread, 0);
        // Taken on the phone.
        e.ring("c2", &jid(RANI), None, true, None).unwrap();
        e.call_over("c2", false, T).unwrap();
        assert_eq!(updates.try_iter().filter(notice).count(), 0);
        assert_eq!(e.all(RANI).len(), 1);
        // The connection is gone: what still rings must stop.
        e.ring("c3", &jid(RANI), None, false, None).unwrap();
        e.stop_ringing();
        let over = |u: &UiUpdate| matches!(u, UiUpdate::RingingOver(_));
        assert_eq!(updates.try_iter().filter(over).count(), 1);
    });
}

#[test]
fn a_reaction_to_our_message_is_told_unless_the_chat_is_muted() {
    with_engine(|e, updates| {
        e.receive(inbound(RANI, ME, "", "m1", wa::Message::text("jadi ya")));
        let told = |id: &str, e: &mut Engine| {
            let emoji = reaction(key(false, None, "m1"), "👍");
            e.receive(inbound(RANI, RANI, "", id, emoji));
            let mut bodies = updates.try_iter().filter_map(|u| match u {
                UiUpdate::Notice { body, discreet, .. } => Some((body, discreet)),
                _ => None,
            });
            bodies.next()
        };
        let (body, discreet) = told("r1", e).expect("told");
        assert!(body.contains("👍") && body.contains("jadi ya"), "{body}");
        assert!(!discreet.contains("jadi ya"), "{discreet}");
        e.store.set_muted(RANI, i64::MAX).unwrap();
        assert_eq!(told("r2", e), None);
    });
}

#[test]
fn a_saved_contact_gets_its_name_and_a_wrong_number_a_reason() {
    with_engine(|e, updates| {
        e.receive(inbound(RANI, RANI, "", "m1", wa::Message::text("hai")));
        e.input(From::ContactKept(RANI.into(), "Rani Kos".into()))
            .unwrap();
        assert_eq!(e.store.chats().unwrap()[0].name, "Rani Kos");
        assert!(e.store.is_saved(RANI).unwrap());
        assert!(
            updates
                .try_iter()
                .any(|u| matches!(u, UiUpdate::ContactSaved))
        );
        for (who, name) in [
            ("abc", "Dina"),
            ("+62 812 3456 7890", "  "),
            (RANI_LID, "Dina"),
        ] {
            e.save_contact(who, name, "", true).unwrap();
            let told = updates.try_iter().any(|u| matches!(u, UiUpdate::Error(_)));
            assert!(told, "{who}");
        }
        e.input(From::ContactKept(RANI.into(), String::new()))
            .unwrap();
        assert!(!e.store.is_saved(RANI).unwrap());
    });
}

#[test]
fn a_number_with_dots_is_never_taken_for_a_name() {
    with_engine(|e, _| {
        let mut c = wa::Conversation::default();
        c.id = RANI.into();
        c.name = Some("+62∙∙∙∙∙∙∙22".into());
        e.ingest(|i| i.history(&c)).unwrap();
        assert_eq!(e.store.chat_name(RANI).unwrap(), "+62 8222");
    });
}

#[test]
fn mute_times_come_in_two_units() {
    assert_eq!(ingest::muted_until(-1), i64::MAX);
    assert_eq!(ingest::muted_until(1_767_225_600_000), 1_767_225_600);
    assert_eq!(ingest::muted_until(1_767_225_600), 1_767_225_600);
    assert_eq!(ingest::muted_until(0), 0);
}

#[test]
fn a_file_goes_away_with_its_message() {
    with_engine(|e, updates| {
        e.folder = std::env::temp_dir().join(format!("walrust-trash-{}", std::process::id()));
        let (name, path) = media::new_file(&e.folder, "", "image/jpeg").unwrap();
        e.receive(inbound(RANI, RANI, "", "P", photo("")));
        let row = e.all(RANI)[0].cursor.row;
        let source = e.store.media(row).unwrap().unwrap().source;
        e.fetched(row, &source, Some((name, None))).unwrap();
        assert!(path.exists());
        let revoke = protocol(
            wa::message::protocol_message::Type::REVOKE,
            key(false, None, "P"),
            "",
        );
        e.receive(inbound(RANI, RANI, "", "R", revoke));
        assert!(e.all(RANI)[0].media.is_none());
        e.tick(e.purge_at, T).unwrap();
        assert!(!path.exists());
        assert!(e.store.trash().unwrap().is_empty());

        // Deleted while the download was still running.
        let (name, path) = media::new_file(&e.folder, "", "image/jpeg").unwrap();
        e.fetched(row, &source, Some((name, None))).unwrap();
        assert!(!path.exists());
        std::fs::remove_dir_all(&e.folder).unwrap();

        updates.try_iter().for_each(drop);
        e.command(Command::LoadPicture {
            row,
            side: 100,
            full: false,
        })
        .unwrap();
        assert_eq!(
            updates.try_iter().last(),
            Some(UiUpdate::PictureFailed(row))
        );
    });
}

#[test]
fn typing_ends_with_the_connection_and_the_open_chat_is_watched_again() {
    with_engine(|e, updates| {
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("hai")));
        e.connected().unwrap();
        let open = Command::LoadMessages {
            chat: RANI.into(),
            before: None,
        };
        e.command(open).unwrap();
        let until = Instant::now() + TYPING_SHOWN;
        e.typing.insert((RANI.into(), RANI.into()), until);
        updates.try_iter().for_each(drop);
        let gone = whatsapp_rust::types::events::Disconnected::builder()
            .reason(whatsapp_rust::wacore::net::DisconnectReason::StreamEnded)
            .build();
        e.event(&Arc::new(Event::Disconnected(gone))).unwrap();
        let stopped = UiUpdate::Typing {
            chat: RANI.into(),
            names: vec![],
        };
        assert!(updates.try_iter().any(|u| u == stopped));
        e.connected().unwrap();
        let watched = |j: &&Job| matches!(j, Job::Watch(_));
        assert_eq!(e.sent.borrow().iter().filter(watched).count(), 2);
    });
}

#[test]
fn nobody_can_delete_our_message_in_a_direct_chat() {
    use wa::message::protocol_message::Type::REVOKE;
    with_engine(|e, _| {
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("hai")));
        e.text(RANI, "punyaku");
        let own = e.all(RANI).pop().unwrap();
        let fake = protocol(REVOKE, key(false, Some(ME), &own.key.id), "");
        e.receive(inbound(RANI, RANI, "", "B", fake));
        assert!(e.all(RANI).iter().all(|m| !m.revoked));
    });
}

#[test]
fn everyone_and_names_typed_by_hand_are_mentioned() {
    with_engine(|e, updates| {
        e.store.set_me(&[ME.into(), ME_LID.into()]);
        e.store.upsert_chat(GROUP, "Grup", true).unwrap();
        e.store.link(RANI_LID, RANI).unwrap();
        e.store.set_person(RANI, "Rani Putri").unwrap();
        let member = |id: &str, admin| Member {
            id: id.into(),
            admin,
            ..Default::default()
        };
        let few = [member("1@lid", false), member(RANI_LID, false)];
        e.store.set_member_list(GROUP, &few).unwrap();
        e.command(Command::LoadMembers { chat: GROUP.into() })
            .unwrap();
        let offered = |updates: &std::sync::mpsc::Receiver<UiUpdate>| {
            let mut told = updates.try_iter().filter_map(|u| match u {
                UiUpdate::Members { members, .. } => Some(members),
                _ => None,
            });
            told.next().unwrap()
        };
        let list = offered(updates);
        assert_eq!(list[0], Mention::everyone());
        assert_eq!(list[1].name, "Rani Putri");
        e.command(Command::SendText {
            chat: GROUP.into(),
            text: "@semua dan @rani, kumpul".into(),
            quoted: None,
            mentions: vec![Mention::everyone()],
        })
        .unwrap();
        let m = e.all(GROUP).remove(0);
        assert_eq!(m.body, "@semua dan @Rani Putri, kumpul");
        assert_eq!(
            to_wire(m.body, m.mentions).0,
            format!("@all dan {}, kumpul", mention_token(RANI_LID))
        );
        assert!(!m.tags_me, "our own message");
        // Typed, but not picked: just a word.
        assert_eq!(to_wire("@semua".into(), vec![]).1, Vec::<String>::new());
        // In a big group only admins may.
        let many = (0..40).map(|n| member(&format!("9{n}@lid"), n == 0));
        let mut many: Vec<_> = many.collect();
        many.push(member("1@lid", false));
        e.store.set_member_list(GROUP, &many).unwrap();
        e.show_members(GROUP).unwrap();
        assert_ne!(offered(updates)[0], Mention::everyone());
        many.last_mut().unwrap().admin = true;
        e.store.set_member_list(GROUP, &many).unwrap();
        e.show_members(GROUP).unwrap();
        assert_eq!(offered(updates)[0], Mention::everyone());
    });
}

#[test]
fn who_mentions_us_is_heard_in_a_quiet_group() {
    with_engine(|e, updates| {
        e.store.set_me(&[ME.into(), ME_LID.into()]);
        e.store.upsert_chat(GROUP, "Grup", true).unwrap();
        e.store.set_muted(GROUP, i64::MAX).unwrap();
        let mut say = |id: &str, text: &str, people: &[&str], all: bool| {
            let mut context = wa::ContextInfo::default();
            context.mentioned_jid = people.iter().map(|p| p.to_string()).collect();
            context.non_jid_mentions = all.then_some(1);
            let m = wa::Message::text_with_context(text, context);
            e.receive(inbound(GROUP, "628333@s.whatsapp.net", "", id, m));
            let heard = |u: UiUpdate| matches!(u, UiUpdate::Arrived { .. });
            let heard = updates.try_iter().any(heard);
            (heard, e.store.chats().unwrap()[0].tags.len())
        };
        assert_eq!(say("A", "halo", &[], false), (false, 0));
        assert_eq!(say("B", "@1 halo", &["1@lid"], false), (true, 1));
        assert_eq!(say("C", "@2 halo", &["2@lid"], false), (false, 1));
        assert_eq!(say("D", "@all halo", &[], true), (true, 2));
        let chat = e.store.chats().unwrap().remove(0);
        assert_eq!((chat.unread, chat.last_body.as_str()), (4, "@semua halo"));
        let first = e.store.messages(GROUP, None, 10).unwrap()[1].cursor;
        assert_eq!(chat.tags[0], first, "the oldest comes first");
        e.store.mark_read(GROUP).unwrap();
        assert_eq!(e.store.chats().unwrap()[0].tags, vec![]);
    });
}

#[test]
fn people_with_the_same_name_are_mentioned_separately() {
    with_engine(|e, _| {
        e.store.upsert_chat(GROUP, "Grup", true).unwrap();
        for id in ["628333@s.whatsapp.net", "628444@s.whatsapp.net"] {
            e.store.set_push_name(id, "Budi").unwrap();
        }
        let budi = |id: &str, name: &str| Mention {
            address: id.into(),
            name: name.into(),
        };
        e.command(Command::SendText {
            chat: GROUP.into(),
            text: "@Budi dan @Budi (2)".into(),
            quoted: None,
            mentions: vec![
                budi("628333@s.whatsapp.net", "Budi"),
                budi("628444@s.whatsapp.net", "Budi (2)"),
            ],
        })
        .unwrap();
        e.store.set_members(GROUP, 3).unwrap();
        e.connected().unwrap();
        let sent = e.sent.borrow();
        let body = sent.iter().find_map(|j| match j {
            Job::Text { body, mentions, .. } => Some((body.as_str(), mentions.len())),
            _ => None,
        });
        assert_eq!(body, Some(("@628333 dan @628444", 2)));
    });
}

#[test]
fn profile_photos_are_kept_and_asked_for_once_a_day() {
    with_engine(|e, updates| {
        let mut jpeg = Vec::new();
        let image = image::RgbImage::from_pixel(8, 8, image::Rgb([200, 30, 30]));
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode_image(&image)
            .unwrap();
        let load = || Command::LoadAvatar { id: RANI.into() };
        // Offline: remembered for later.
        e.command(load()).unwrap();
        assert!(e.faces.contains(RANI));
        let found = avatars::Found::New {
            picture: "7".into(),
            jpeg,
        };
        e.input(From::Avatar(RANI.into(), Some(found))).unwrap();
        e.faces.clear();
        updates.try_iter().for_each(drop);
        e.command(load()).unwrap();
        let shown = |u: UiUpdate| {
            matches!(
                u,
                UiUpdate::Avatar {
                    picture: Some(_),
                    ..
                }
            )
        };
        assert!(updates.try_iter().any(shown));
        assert!(e.faces.is_empty(), "still fresh");
        // Removed by its owner.
        e.input(From::Avatar(RANI.into(), Some(avatars::Found::Nothing)))
            .unwrap();
        let empty = |u: UiUpdate| matches!(u, UiUpdate::Avatar { picture: None, .. });
        assert!(updates.try_iter().any(empty));
        // A failure is no answer.
        e.input(From::Avatar(RANI.into(), None)).unwrap();
        assert!(e.faces.contains(RANI));
    });
}

#[test]
fn old_files_are_uploaded_again_when_forwarded() {
    with_engine(|e, updates| {
        let name = format!("walrust-old-{}", std::process::id());
        e.folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&e.folder).unwrap();
        e.store.upsert_chat(GROUP, "Grup", true).unwrap();
        // Sent at T, which is long ago.
        e.receive(inbound(RANI, RANI, "", "A", photo("lama")));
        let m = e.all(RANI).pop().unwrap();
        let forward = || Command::Forward {
            sources: vec![m.key.clone()],
            chats: vec![GROUP.into()],
        };
        e.command(forward()).unwrap();
        assert!(e.all(GROUP).is_empty(), "has to be downloaded first");
        assert!(updates.try_iter().any(|u| matches!(u, UiUpdate::Error(_))));

        std::fs::write(e.folder.join("a.jpg"), "isi").unwrap();
        e.store.set_file(m.cursor.row, "a.jpg").unwrap();
        e.command(forward()).unwrap();
        let copy = e.all(GROUP).pop().unwrap();
        let media = e.store.media(copy.cursor.row).unwrap().unwrap();
        assert!(media.source.is_empty() && media.file != "a.jpg");
        assert_eq!(std::fs::read(e.folder.join(&media.file)).unwrap(), b"isi");
        std::fs::remove_dir_all(&e.folder).unwrap();
    });
}

fn playable(kind: Kind) -> wa::Message {
    let (path, key) = (Some("/v/file".to_string()), Some(vec![7; 32]));
    let mut m = wa::Message::default();
    match kind {
        Kind::Video => {
            let mut v = wa::message::VideoMessage::default();
            (v.direct_path, v.media_key) = (path, key);
            (v.seconds, v.width, v.height) = (Some(83), Some(1280), Some(720));
            v.caption = Some("liburan".into());
            v.mimetype = Some("video/mp4".into());
            m.video_message = MessageField::some(v);
        }
        Kind::Audio => {
            let mut a = wa::message::AudioMessage::default();
            (a.direct_path, a.media_key) = (path, key);
            (a.seconds, a.ptt) = (Some(7), Some(true));
            // Never trusted to be more than sound.
            a.mimetype = Some("application/x-msdownload".into());
            m.audio_message = MessageField::some(a);
        }
        _ => {
            let mut s = wa::message::StickerMessage::default();
            (s.direct_path, s.media_key) = (path, key);
            m.sticker_message = MessageField::some(s);
        }
    }
    m
}

#[test]
fn videos_sounds_and_stickers_can_be_shown_and_forwarded() {
    with_engine(|e, _| {
        e.clock_skew = T - now();
        e.online = true;
        e.store.upsert_chat(GROUP, "Keluarga", true).unwrap();
        for kind in [Kind::Video, Kind::Audio, Kind::Sticker] {
            let id = format!("{kind:?}");
            e.receive(inbound(RANI, RANI, "", &id, playable(kind)));
            let m = e.all(RANI).into_iter().find(|m| m.key.id == id).unwrap();
            assert_eq!(m.kind, kind);
            let media = e.store.media(m.cursor.row).unwrap().unwrap();
            assert!(!media.source.is_empty() && media.name.is_empty());
            e.command(Command::Forward {
                sources: vec![m.key],
                chats: vec![GROUP.into()],
            })
            .unwrap();
        }
        let seconds: Vec<_> = e
            .all(RANI)
            .iter()
            .map(|m| m.media.as_ref().unwrap().seconds)
            .collect();
        assert_eq!(seconds, [83, 7, 0]);
        let row = e.all(RANI)[1].cursor.row;
        assert_eq!(e.store.media(row).unwrap().unwrap().mime, "audio/ogg");
        let sent = e.sent.borrow();
        let forwarded = sent.iter().filter_map(|job| match job {
            Job::Text {
                media: Some(m),
                body,
                ..
            } => files::message(m, body.clone(), None),
            _ => None,
        });
        let forwarded: Vec<_> = forwarded.collect();
        assert_eq!(forwarded.len(), 3);
        let caption = forwarded[0]
            .video_message
            .as_option()
            .unwrap()
            .caption
            .as_deref();
        assert_eq!(caption, Some("liburan"));
        assert!(forwarded[1].audio_message.is_set() && forwarded[2].sticker_message.is_set());
    });
}

#[test]
fn view_once_videos_and_sounds_are_never_kept() {
    with_engine(|e, _| {
        for kind in [Kind::Video, Kind::Audio] {
            let mut flagged = playable(kind);
            if let Some(v) = flagged.video_message.as_option_mut() {
                v.view_once = Some(true);
            }
            if let Some(a) = flagged.audio_message.as_option_mut() {
                a.view_once = Some(true);
            }
            let mut wrapped = wa::Message::default();
            let mut inner = wa::message::FutureProofMessage::default();
            inner.message = MessageField::some(playable(kind));
            wrapped.view_once_message_v2_extension = MessageField::some(inner);
            e.receive(inbound(RANI, RANI, "", &format!("{kind:?}1"), flagged));
            e.receive(inbound(RANI, RANI, "", &format!("{kind:?}2"), wrapped));
        }
        let all = e.all(RANI);
        assert_eq!(all.len(), 4);
        for m in all {
            assert!(m.kind == Kind::Once && m.media.is_none(), "{m:?}");
        }
    });
}

#[test]
fn chats_follow_what_the_phone_does_with_them() {
    use whatsapp_rust::types::events::{ArchiveUpdate, PinUpdate, StarUpdate};
    with_engine(|e, updates| {
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("halo")));
        let time = whatsapp_rust::time::from_secs(T).unwrap();
        let mut pin = wa::sync_action_value::PinAction::default();
        pin.pinned = Some(true);
        let mut archive = wa::sync_action_value::ArchiveChatAction::default();
        archive.archived = Some(true);
        let mut star = wa::sync_action_value::StarAction::default();
        star.starred = Some(true);
        let events = [
            Event::PinUpdate(
                PinUpdate::builder()
                    .jid(jid(RANI))
                    .timestamp(time)
                    .action(Box::new(pin))
                    .from_full_sync(false)
                    .build(),
            ),
            Event::ArchiveUpdate(
                ArchiveUpdate::builder()
                    .jid(jid(RANI))
                    .timestamp(time)
                    .action(Box::new(archive))
                    .from_full_sync(false)
                    .build(),
            ),
            Event::StarUpdate(
                StarUpdate::builder()
                    .chat_jid(jid(RANI))
                    .message_id("A".into())
                    .from_me(false)
                    .timestamp(time)
                    .action(Box::new(star))
                    .from_full_sync(false)
                    .build(),
            ),
        ];
        for event in events {
            e.input(From::Event(Arc::new(event))).unwrap();
        }
        let chat = &e.store.chats().unwrap()[0];
        assert!(chat.pinned && chat.archived);
        assert_eq!(e.store.starred(None).unwrap().len(), 1);
        // Archived chats stay quiet.
        while updates.try_recv().is_ok() {}
        e.receive(inbound(RANI, RANI, "", "B", wa::Message::text("lagi")));
        let arrived = |u: UiUpdate| matches!(u, UiUpdate::Arrived { .. });
        assert!(!updates.try_iter().any(arrived));
    });
}

/// A group in which Rani is an admin and we are what `own` says.
fn group(own: whatsapp_rust::ParticipantType) -> whatsapp_rust::GroupMetadata {
    use whatsapp_rust::{GroupMetadata, GroupParticipant, ParticipantType};
    let person = |id: &str, kind| {
        let mut person = GroupParticipant::new(jid(id));
        person.participant_type = kind;
        person
    };
    let mut group = GroupMetadata::new(jid(GROUP));
    group.subject = Some("Arisan".into());
    group.participants = vec![person(RANI, ParticipantType::Admin), person(ME, own)];
    group
}

#[test]
fn a_group_for_admins_takes_nothing_from_its_members() {
    use crate::model::Rules;
    use whatsapp_rust::{MemberAddMode, ParticipantType};
    with_engine(|e, updates| {
        e.store.set_me(&[ME.into(), ME_LID.into()]);
        let mut told = group(ParticipantType::Member);
        told.is_announcement = true;
        told.membership_approval = true;
        told.member_add_mode = Some(MemberAddMode::AllMemberAdd);
        e.groups_told(vec![told.clone()], vec![]).unwrap();
        let expected = Rules {
            locked: false,
            quiet: true,
            approval: true,
            open: true,
        };
        assert_eq!(e.store.rules(GROUP).unwrap(), expected);
        assert!(e.store.is_silent(GROUP).unwrap());
        while updates.try_recv().is_ok() {}
        e.text(GROUP, "halo");
        assert!(e.all(GROUP).is_empty());
        assert!(updates.try_iter().any(|u| matches!(u, UiUpdate::Error(_))));

        // An admin may, and so may everybody once the rule is gone.
        let mut admin = group(ParticipantType::Admin);
        admin.is_announcement = true;
        e.groups_told(vec![admin], vec![]).unwrap();
        e.text(GROUP, "dari admin");
        told.is_announcement = false;
        e.groups_told(vec![told], vec![]).unwrap();
        e.text(GROUP, "dari anggota");
        let written: Vec<_> = e.all(GROUP).into_iter().map(|m| m.body).collect();
        assert_eq!(written, ["dari admin", "dari anggota"]);
    });
}

#[test]
fn who_asks_to_join_is_told_by_name() {
    with_engine(|e, updates| {
        e.store.set_person(RANI, "Rani").unwrap();
        // The request came from the other id of somebody we know.
        let asking = vec![(jid(RANI_LID), Some(jid(RANI))), (jid("5@lid"), None)];
        e.requests_told(GROUP.into(), asking).unwrap();
        let told = updates.try_iter().find_map(|u| match u {
            UiUpdate::Requests { chat, people } => Some((chat, people)),
            _ => None,
        });
        let (chat, people) = told.unwrap();
        assert_eq!((chat.as_str(), people.len()), (GROUP, 2));
        // The answer goes to the id that asked.
        let first = (people[0].id.as_str(), people[0].name.as_str());
        assert_eq!(first, (RANI_LID, "Rani"));
        assert_eq!(people[1].number, "", "not a number we could know");
    });
}

#[test]
fn a_chat_locked_on_the_phone_is_locked_here() {
    use whatsapp_rust::types::events::LockChatUpdate;
    with_engine(|e, _| {
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("rahasia")));
        let mut tell = |locked| {
            let mut action = wa::sync_action_value::LockChatAction::default();
            action.locked = Some(locked);
            let event = LockChatUpdate::builder()
                .jid(jid(RANI))
                .timestamp(whatsapp_rust::time::from_secs(T).unwrap())
                .action(Box::new(action))
                .from_full_sync(false)
                .build();
            e.input(From::Event(Arc::new(Event::LockChatUpdate(event))))
                .unwrap();
            let found = e.store.search(None, "rahasia", 9).unwrap().len();
            (e.store.chats().unwrap()[0].locked, found)
        };
        assert_eq!(tell(true), (true, 0));
        assert_eq!(tell(false), (false, 1));
    });
}

#[test]
fn a_pin_told_before_its_chat_is_kept() {
    use whatsapp_rust::types::events::PinUpdate;
    // Right after linking: first the pin, under either id, and then the history.
    for told in [RANI, RANI_LID] {
        with_engine(|e, _| {
            let mut pin = wa::sync_action_value::PinAction::default();
            pin.pinned = Some(true);
            let pin = PinUpdate::builder()
                .jid(jid(told))
                .timestamp(whatsapp_rust::time::from_secs(T).unwrap())
                .action(Box::new(pin))
                .from_full_sync(true)
                .build();
            e.input(From::Event(Arc::new(Event::PinUpdate(pin))))
                .unwrap();
            let mut w = wa::WebMessageInfo::default();
            w.key = MessageField::some(key(false, None, "1"));
            w.message = MessageField::some(wa::Message::text("halo"));
            w.message_timestamp = Some(T as u64);
            let mut m = wa::HistorySyncMsg::default();
            m.message = MessageField::some(w);
            let mut c = wa::Conversation::default();
            c.id = RANI_LID.into();
            c.pn_jid = Some(RANI.into());
            c.pinned = Some(0);
            c.unread_count = Some(3);
            c.messages = vec![m];
            e.ingest(|i| i.history(&c)).unwrap();
            let chats = e.store.chats().unwrap();
            assert_eq!(chats.len(), 1, "{told}");
            assert!(chats[0].pinned, "{told}");
            assert_eq!(chats[0].unread, 3);
        });
    }
}

#[test]
fn being_logged_out_is_believed_only_the_second_time() {
    with_engine(|e, _| {
        e.sent_away(ConnectFailureReason::TempBanned).unwrap();
        assert_eq!(e.end, None, "nothing is deleted");
        e.sent_away(ConnectFailureReason::LoggedOut).unwrap();
        assert_eq!(e.end, Some(End::Doubted));
        e.past.doubted = true;
        e.sent_away(ConnectFailureReason::LoggedOut).unwrap();
        assert_eq!(e.end, Some(End::LoggedOut));
    });
}

#[test]
fn strangers_are_told_apart_from_contacts() {
    with_engine(|e, _| {
        e.receive(inbound(GROUP, RANI, "", "A", wa::Message::text("halo")));
        assert!(e.all(GROUP)[0].stranger);
        e.store.set_person(RANI, "Rani").unwrap();
        assert!(!e.all(GROUP)[0].stranger);
    });
}

#[test]
fn chat_actions_need_a_connection() {
    with_engine(|e, updates| {
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("halo")));
        let pin = || Command::Chat {
            chat: RANI.into(),
            action: ChatAction::Pin(true),
        };
        while updates.try_recv().is_ok() {}
        e.command(pin()).unwrap();
        assert!(matches!(updates.try_recv(), Ok(UiUpdate::Error(_))));
        assert!(!e.store.chats().unwrap()[0].pinned);
        e.online = true;
        e.command(pin()).unwrap();
        assert!(e.store.chats().unwrap()[0].pinned);
        e.command(Command::Chat {
            chat: RANI.into(),
            action: ChatAction::Archive(true),
        })
        .unwrap();
        let chat = &e.store.chats().unwrap()[0];
        assert!(chat.archived && !chat.pinned);
    });
}

#[test]
fn a_new_chat_is_listed_before_its_first_message() {
    with_engine(|e, updates| {
        e.command(Command::StartChat { who: RANI.into() }).unwrap();
        assert_eq!(e.store.chats().unwrap().len(), 1);
        assert_eq!(updates.try_recv(), Ok(UiUpdate::Started(RANI.into())));
    });
    let own = "628111";
    assert_eq!(full_number("0812-3456-7890", own).unwrap(), "6281234567890");
    assert_eq!(
        full_number("+62 812 3456 7890", own).unwrap(),
        "6281234567890"
    );
    assert_eq!(
        full_number("0044 20 7946 0000", own).unwrap(),
        "442079460000"
    );
    assert_eq!(full_number("0171 2345678", "49170"), None, "which country?");
    assert_eq!(full_number("Budi 0812 3456 789", own), None);
}

fn poll(options: &[&str], secret: &[u8]) -> wa::Message {
    let mut p = wa::message::PollCreationMessage::default();
    p.name = Some("Makan apa?".into());
    p.selectable_options_count = Some(1);
    for name in options {
        let mut option = wa::message::poll_creation_message::Option::default();
        option.option_name = Some((*name).into());
        p.options.push(option);
    }
    let mut context = wa::MessageContextInfo::default();
    context.message_secret = Some(secret.to_vec());
    let mut m = wa::Message::default();
    m.poll_creation_message_v3 = MessageField::some(p);
    m.message_context_info = MessageField::some(context);
    m
}

/// A vote as WhatsApp delivers it, encrypted for the ids given.
fn ballot(
    poll: &str,
    key: wa::MessageKey,
    option: &str,
    creator: &str,
    voter: &str,
) -> wa::Message {
    use whatsapp_rust::wacore::poll::{compute_option_hash, encrypt_poll_vote_with_secret};
    let chosen = [compute_option_hash(option).to_vec()];
    let (payload, iv) =
        encrypt_poll_vote_with_secret(&chosen, &[7; 32], poll, creator, voter).unwrap();
    let mut vote = wa::message::PollEncValue::default();
    vote.enc_payload = Some(payload);
    vote.enc_iv = Some(iv.to_vec());
    let mut update = wa::message::PollUpdateMessage::default();
    update.poll_creation_message_key = MessageField::some(key);
    update.vote = MessageField::some(vote);
    let mut m = wa::Message::default();
    m.poll_update_message = MessageField::some(update);
    m
}

#[test]
fn votes_are_counted_whichever_id_they_were_cast_under() {
    with_engine(|e, _| {
        e.receive(inbound(
            GROUP,
            RANI_LID,
            RANI,
            "P",
            poll(&["Soto", "Bakso"], &[7; 32]),
        ));
        let target = || key(false, Some(RANI_LID), "P");
        // Cast with the phone number, delivered under the hidden id.
        let vote = ballot("P", target(), "Soto", RANI_LID, RANI);
        e.receive(inbound(GROUP, RANI_LID, RANI, "V1", vote));
        let vote = ballot("P", target(), "Bakso", RANI_LID, ME_LID);
        e.receive(inbound(GROUP, ME_LID, "", "V2", vote));
        let all = e.all(GROUP);
        assert_eq!(all.len(), 1, "votes are not messages");
        let options = all[0].poll.clone().unwrap().options;
        let votes: Vec<_> = options.iter().map(|o| (o.votes, o.mine)).collect();
        assert_eq!(votes, [(1, false), (1, true)]);

        // Changing one's mind moves the vote; one for another poll does nothing.
        let vote = ballot("P", target(), "Bakso", RANI_LID, RANI);
        e.receive(inbound(GROUP, RANI_LID, RANI, "V3", vote));
        let vote = ballot("Q", target(), "Soto", RANI_LID, RANI);
        e.receive(inbound(GROUP, RANI_LID, RANI, "V4", vote));
        let options = e.all(GROUP)[0].poll.clone().unwrap().options;
        assert_eq!((options[0].votes, options[1].votes), (0, 2));
    });
}

#[test]
fn a_status_disappears_and_disturbs_nobody() {
    with_engine(|e, updates| {
        e.receive(inbound(STATUS, RANI, "", "S", wa::Message::text("libur")));
        let chat = &e.store.chats().unwrap()[0];
        assert_eq!((chat.name.as_str(), chat.unread), ("Status", 0));
        let told = |u: UiUpdate| matches!(u, UiUpdate::Arrived { .. });
        assert!(!updates.try_iter().any(told));
        assert_eq!(e.all(STATUS)[0].sender_name, "~Rani");

        // An answer is an ordinary message that quotes it.
        e.online = true;
        let quoted = Some(e.all(STATUS)[0].key.clone());
        e.command(Command::SendText {
            chat: STATUS.into(),
            text: "asik".into(),
            quoted,
            mentions: vec![],
        })
        .unwrap();
        assert_eq!(e.all(RANI)[0].quote.as_ref().unwrap().body, "libur");
        let sent = e.sent.borrow();
        let answer = sent.iter().find_map(|j| match j {
            Job::Text { chat, quoted, .. } => Some((chat.to_string(), quoted.as_ref()?.status)),
            _ => None,
        });
        assert_eq!(answer, Some((RANI.into(), true)));
        drop(sent);

        e.store.purge_expired(T + 24 * 3600 + 1).unwrap();
        assert!(e.all(STATUS).is_empty());
    });
}

#[test]
fn a_status_is_not_posted_without_knowing_who_may_see_it() {
    with_engine(|e, updates| {
        e.online = true;
        e.text(STATUS, "halo semua");
        assert!(e.all(STATUS).is_empty() && e.sent.borrow().is_empty());
        assert!(updates.try_iter().any(|u| matches!(u, UiUpdate::Error(_))));
    });
}

#[test]
fn a_status_goes_only_to_those_chosen_on_the_phone() {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
    use whatsapp_rust::StatusPrivacySetting as Rule;
    let contacts = [RANI.to_string(), "628333@s.whatsapp.net".into()];
    let to = |mode: Option<Mode>, listed: &[&str]| {
        let mut saved = wa::sync_action_value::StatusPrivacyAction::default();
        saved.mode = mode.map(Into::into);
        let listed: Vec<_> = listed.iter().map(|l| l.to_string()).collect();
        let found = status::people(&contacts, &listed, &saved)?;
        let all: Vec<_> = found.all.iter().map(|j| j.to_string()).collect();
        Some((all, found.rule))
    };
    let (all, rule) = to(Some(Mode::CONTACTS), &[]).unwrap();
    assert_eq!((all.len(), rule), (2, Rule::Contacts));
    let (all, rule) = to(Some(Mode::DENY_LIST), &[RANI]).unwrap();
    assert_eq!((all.as_slice(), rule), (&contacts[1..], Rule::DenyList));
    let (all, rule) = to(Some(Mode::ALLOW_LIST), &[RANI]).unwrap();
    assert_eq!((all.as_slice(), rule), (&contacts[..1], Rule::AllowList));
    assert_eq!(to(Some(Mode::CUSTOM_LIST), &[RANI]), None);
    assert_eq!(to(Some(Mode::ALLOW_LIST), &[]), None);
    assert_eq!(to(None, &[]), None);
}

#[test]
fn a_link_is_sent_with_the_card_that_was_shown() {
    use crate::model::Preview;
    with_engine(|e, updates| {
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("halo")));
        let url = "https://example.com/a";
        let send = |e: &mut Engine, text: &str| {
            e.command(Command::SendText {
                chat: RANI.into(),
                text: text.into(),
                quoted: None,
                mentions: vec![],
            })
            .unwrap();
            let last = e.all(RANI).pop().unwrap();
            (last.link.map(|l| l.title), e.unlooked.remove(&last.key.id))
        };
        // The page has not answered yet: the outbox asks it.
        assert_eq!(send(e, &format!("lihat {url}")), (None, Some(url.into())));
        let card = Preview {
            title: "Contoh".into(),
            url: url.into(),
            ..Default::default()
        };
        e.input(From::Looked(url.into(), Some(card))).unwrap();
        let told = |u: UiUpdate| matches!(u, UiUpdate::Card(c) if c.title == "Contoh");
        assert!(updates.try_iter().any(told));
        assert_eq!(
            send(e, &format!("ini {url}")),
            (Some("Contoh".into()), None)
        );
        e.command(Command::DropCard).unwrap();
        assert_eq!(send(e, &format!("tanpa {url}")), (None, None));
        // Only for the one message, and not at all if it is turned off.
        assert_eq!(send(e, url), (None, Some(url.into())));
        let mut settings = e.store.settings().unwrap();
        settings.cards = false;
        e.store.save_settings(&settings).unwrap();
        assert_eq!(send(e, url), (None, None));
        assert_eq!(send(e, "tanpa link"), (None, None));
    });
}

#[test]
fn the_user_can_hurry_a_connection_but_not_all_the_time() {
    with_engine(|e, updates| {
        let tries = |e: &mut Engine| {
            e.command(Command::Reconnect).unwrap();
            let tried = |u: UiUpdate| matches!(u, UiUpdate::Connection(Connection::Connecting));
            updates.try_iter().any(tried)
        };
        e.online = true;
        assert!(!tries(e));
        e.online = false;
        assert!(tries(e));
        assert!(!tries(e), "too soon");
        // The library gave up for good: only a new session connects.
        assert_eq!(e.end, None);
        e.input(From::Event(replaced())).unwrap();
        e.input(From::Ended).unwrap();
        assert_eq!((e.end.take(), e.again_at), (None, None), "not by itself");
        assert!(offline(updates, Trouble::Replaced));
        assert!(tries(e));
        let at = e.again_at.unwrap();
        assert!(at > Instant::now(), "too soon after the last time");
        e.tick(at, T).unwrap();
        assert_eq!(e.end, Some(End::Restart));
    });
}

fn replaced() -> Arc<Event> {
    use whatsapp_rust::types::events::StreamReplaced;
    Arc::new(Event::StreamReplaced(StreamReplaced::builder().build()))
}

fn offline(updates: &std::sync::mpsc::Receiver<UiUpdate>, why: Trouble) -> bool {
    let away = UiUpdate::Connection(Connection::Offline(why));
    updates.try_iter().any(|u| u == away)
}

#[test]
fn a_session_that_ends_by_itself_starts_again_each_time_later() {
    with_engine(|e, _| {
        for pause in AGAIN.iter().chain([&300]) {
            e.input(From::Ended).unwrap();
            let left = e.again_at.take().unwrap() - Instant::now();
            let pause = Duration::from_secs(*pause);
            assert!(left <= pause && left + Duration::from_secs(2) > pause);
            assert_eq!(e.end, None, "nothing is deleted");
        }
        e.answered();
        e.input(From::Ended).unwrap();
        assert!(e.again_at.unwrap() < Instant::now() + Duration::from_secs(6));
        // While logging out its answer is waited for instead.
        (e.again_at, e.logging_out) = (None, true);
        e.input(From::Ended).unwrap();
        assert_eq!(e.again_at, None);
    });
}

#[test]
fn a_version_that_is_too_old_is_looked_up_once() {
    use whatsapp_rust::types::events::ClientOutdated;
    with_engine(|e, updates| {
        let old = || Arc::new(Event::ClientOutdated(ClientOutdated::builder().build()));
        e.input(From::Event(old())).unwrap();
        e.input(From::Ended).unwrap();
        assert_eq!(e.end.take(), Some(End::Outdated));
        e.past.outdated = true;
        e.input(From::Ended).unwrap();
        assert_eq!((e.end.take(), e.again_at), (None, None));
        assert!(offline(updates, Trouble::Outdated));
    });
}

#[test]
fn a_code_that_is_being_scanned_is_left_alone() {
    use whatsapp_rust::types::events::{PairSuccess, PairingQrCode};
    with_engine(|e, updates| {
        let own = |last| Some(std::net::IpAddr::from([192, 168, 1, last]));
        let six = Some(std::net::IpAddr::from([0xfe80, 0, 0, 0, 0, 0, 0, 1]));
        let start = Instant::now();
        let after = |s| start + Duration::from_secs(s);
        let shown = |e: &mut Engine| {
            let code = PairingQrCode::builder().code("2@test".to_string());
            let code = code.timeout(Duration::from_secs(60)).build();
            e.event(&Arc::new(Event::PairingQrCode(code))).unwrap();
        };
        (e.away_since, e.hurried) = (start, start);
        e.look_around(after(1), [own(2), None], true);
        shown(e);
        updates.try_iter().for_each(drop);
        // All codes together are shown for less than three minutes.
        for s in (4..=180).step_by(4) {
            e.look_around(after(s), [own(2), None], false);
        }
        // Another way that came later leaves the one in use as it is.
        e.look_around(after(184), [own(2), six], false);
        assert_eq!((e.hurried, updates.try_iter().count()), (start, 0));
        // With another network the connection is gone, and the code with it.
        e.look_around(after(188), [own(77), None], false);
        assert_eq!(e.hurried, after(188));
        assert!(!offline(updates, Trouble::Unreachable));
        e.look_around(after(192), [None, None], false);
        assert!(updates.try_iter().count() > 0, "that is told all the same");

        // Scanned: from now on the connection matters again, but it has its time.
        shown(e);
        let own_id = jid(ME);
        let linked = PairSuccess::builder()
            .id(own_id.clone())
            .lid(jid(ME_LID))
            .business_name(String::new())
            .platform("android".to_string())
            .build();
        e.event(&Arc::new(Event::PairSuccess(linked))).unwrap();
        let (hurried, soon) = (e.hurried, Instant::now() + Duration::from_secs(8));
        updates.try_iter().for_each(drop);
        e.way_out = Some([own(2), None]);
        e.look_around(soon, [own(2), None], false);
        assert_eq!((e.hurried, updates.try_iter().count()), (hurried, 0));
        e.look_around(soon + HURRY, [own(2), None], false);
        assert!(e.hurried > hurried);
    });
}

#[test]
fn a_call_whose_end_never_comes_stops_ringing() {
    with_engine(|e, updates| {
        e.ring("c1", &jid(RANI), None, false, None).unwrap();
        let until = e.ringing["c1"].until;
        assert!(e.next_tick() <= until);
        e.tick(until - Duration::from_secs(1), T).unwrap();
        assert_eq!(e.ringing.len(), 1);
        updates.try_iter().for_each(drop);
        e.tick(until, T).unwrap();
        let told: Vec<_> = updates.try_iter().collect();
        assert!(told.contains(&UiUpdate::RingingOver("c1".into())));
        assert!(told.iter().any(|u| matches!(u, UiUpdate::Notice { .. })));
        assert!(e.ringing.is_empty());
        assert_eq!(e.all(RANI)[0].kind, Kind::Call);
    });
}

#[test]
fn it_is_told_why_there_is_no_connection() {
    with_engine(|e, updates| {
        let own = |last| Some(std::net::IpAddr::from([192, 168, 1, last]));
        let start = Instant::now();
        let after = |s| start + Duration::from_secs(s);
        (e.away_since, e.hurried) = (start, start);
        e.look_around(after(4), [own(2), None], false);
        assert_eq!(updates.try_iter().count(), 0, "it may still come");
        e.look_around(after(16), [own(2), None], false);
        assert!(offline(updates, Trouble::Unreachable));
        e.look_around(after(20), [None, None], false);
        assert!(offline(updates, Trouble::NoInternet));
        e.look_around(after(24), [None, None], false);
        assert_eq!(updates.try_iter().count(), 0, "said already");
        // Another network: at once, not when the library feels like it.
        e.look_around(after(28), [own(77), None], false);
        assert_eq!(e.hurried, after(28));
        assert!(
            updates
                .try_iter()
                .any(|u| u == UiUpdate::Connection(Connection::Connecting))
        );
        // Nobody answers, so waiting longer each time is of no use.
        e.look_around(after(60), [own(77), None], false);
        assert_eq!(e.hurried, after(28));
        e.look_around(after(74), [own(77), None], true);
        assert_eq!(
            e.hurried,
            after(28),
            "a server answered, and may want a pause"
        );
        e.look_around(after(78), [own(77), None], false);
        assert_eq!(e.hurried, after(78));
        // With the network back also a session that had ended.
        e.over = true;
        e.look_around(after(82), [None, None], false);
        e.look_around(after(86), [own(5), None], false);
        assert_eq!(e.end.take(), Some(End::Restart));
    });
}

#[tokio::test]
async fn commands_wait_while_the_data_cannot_be_opened() {
    let folder = std::env::temp_dir().join(format!("walrust-lock-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let held = lock(&folder).unwrap();
    assert!(lock_soon(&folder, Duration::ZERO).await.is_err());
    let (tx, next) = mpsc::unbounded_channel();
    let mut orders = Orders {
        held: VecDeque::new(),
        next,
    };
    for c in [Command::LoadChats, Command::Reconnect, Command::LoadLock] {
        tx.send(c).unwrap();
    }
    // Until the user asks, not for the whole time.
    assert!(orders.pause(Duration::from_secs(600)).await);
    drop(held);
    assert!(lock_soon(&folder, Duration::ZERO).await.is_ok());
    assert!(matches!(orders.recv().await, Some(Command::LoadChats)));
    assert!(matches!(orders.recv().await, Some(Command::LoadLock)));
    drop(tx);
    assert!(!orders.pause(Duration::from_secs(600)).await);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_number_is_linked_once_whatsapp_talks_to_us() {
    use crate::model::Secret;
    with_engine(|e, updates| {
        let ask = |e: &mut Engine, n: &str| e.command(Command::LinkNumber(Secret(n.into())));
        ask(e, "halo").unwrap();
        assert!(matches!(
            updates.try_recv(),
            Ok(UiUpdate::LinkCodeFailed(_))
        ));
        ask(e, "+62 812-3456-7890").unwrap();
        assert_eq!(e.past.number, Some(Secret("6281234567890".into())));
        assert_eq!(e.end, None);
        // The codes ran out and the library stopped: a new session asks for it.
        e.over = true;
        ask(e, "+62 812-3456-7890").unwrap();
        assert_eq!(e.end, Some(End::Restart));
    });
}

#[test]
fn the_window_hears_how_many_chats_of_a_new_phone_are_stored() {
    use wa::message::HistorySyncType as Part;
    let chat = |id: &str| {
        let mut c = wa::Conversation::default();
        c.id = id.into();
        History::Chat(Box::new(c))
    };
    let part = |kind: Part, percent| History::Part(kind as i32, percent);
    let first = || {
        [
            chat(RANI),
            chat("628333@s.whatsapp.net"),
            part(Part::INITIAL_BOOTSTRAP, Some(100)),
        ]
    };
    with_engine(|e, updates| {
        let told = |updates: &Receiver<UiUpdate>| -> Vec<_> {
            let all = updates.try_iter();
            all.filter_map(|u| match u {
                UiUpdate::History(p) => Some((p.chats, p.percent, p.last)),
                _ => None,
            })
            .collect()
        };
        // Nobody waits for what comes later on.
        for next in first() {
            e.history(next).unwrap();
        }
        assert_eq!(told(updates), []);

        e.past.coming = Some(Coming::default());
        for next in first() {
            e.history(next).unwrap();
        }
        // The first part is complete, but not everything. The second chat came so soon after
        // the first that it is told with the end of the part.
        assert_eq!(told(updates), [(1, None, false), (2, None, false)]);
        let rest = [
            part(Part::RECENT, Some(40)),
            chat(RANI),
            part(Part::PUSH_NAME, Some(100)),
            part(Part::RECENT, Some(100)),
            part(Part::FULL, Some(100)),
        ];
        for next in rest {
            e.history(next).unwrap();
        }
        let all = [(2, Some(40), false), (2, None, false), (2, Some(100), true)];
        assert_eq!(told(updates), all);
    });
    assert_eq!(part_told(Part::NO_HISTORY as i32, None), (None, true));
}

#[test]
fn updates_leave_no_files_once_nobody_looks() {
    with_engine(|e, _| {
        let folder = std::env::temp_dir().join(format!("walrust-status-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        e.folder = folder.clone();
        e.clock_skew = T - now();
        e.receive(inbound(STATUS, RANI, "", "S", photo("pantai")));
        e.receive(inbound(RANI, RANI, "", "C", photo("chat")));
        for (chat, file) in [(STATUS, "status.jpg"), (RANI, "chat.jpg")] {
            std::fs::write(folder.join(file), "x").unwrap();
            let row = e.all(chat)[0].cursor.row;
            assert!(e.store.set_file(row, file).unwrap());
        }
        e.command(Command::ForgetStatusFiles).unwrap();
        assert!(!folder.join("status.jpg").exists() && folder.join("chat.jpg").exists());
        // The update itself stays until its day is over, and can be fetched again.
        let row = e.all(STATUS)[0].cursor.row;
        let media = e.store.media(row).unwrap().unwrap();
        assert!(media.file.is_empty() && !media.source.is_empty());
        std::fs::remove_dir_all(&folder).unwrap();
    });
}

#[test]
fn summaries_take_the_messages_that_were_asked_for() {
    use crate::model::Span;
    with_engine(|e, _| {
        for id in ["A", "B", "C"] {
            e.receive(inbound(RANI, RANI, "", id, wa::Message::text(id)));
        }
        let all = e.all(RANI);
        let texts = |span: Span| -> Vec<String> {
            let found = e.store.messages_in(RANI, &span).unwrap();
            found.into_iter().map(|m| m.body).collect()
        };
        let time = all[0].cursor.timestamp;
        assert_eq!(texts(Span::Newest(2)), ["B", "C"]);
        assert_eq!(texts(Span::Between(time, time)), ["A", "B", "C"]);
        assert!(texts(Span::Between(time - 60, time - 1)).is_empty());
        let rows = vec![all[2].cursor.row, all[0].cursor.row, 9999];
        assert_eq!(texts(Span::Rows(rows)), ["A", "C"]);
    });
}

#[test]
fn pins_timers_and_link_previews_are_kept() {
    use wa::message::pin_in_chat_message::Type as Pin;
    let pin_of = |id, kind| {
        let mut p = wa::message::PinInChatMessage::default();
        p.key = MessageField::some(key(true, None, id));
        p.r#type = Some(kind);
        let mut m = wa::Message::default();
        m.pin_in_chat_message = MessageField::some(p);
        m
    };
    let pin = |kind| pin_of("A", kind);
    with_engine(|e, _| {
        let mut text = wa::message::ExtendedTextMessage::default();
        text.text = Some("lihat https://example.com".into());
        text.title = Some("Contoh".into());
        text.description = Some("Halaman contoh".into());
        text.matched_text = Some("https://example.com".into());
        text.thumbnail_direct_path = Some("/v/gambar".into());
        text.media_key = Some(vec![7; 32]);
        (text.thumbnail_width, text.thumbnail_height) = (Some(800), Some(420));
        let mut m = wa::Message::default();
        m.extended_text_message = MessageField::some(text);
        e.receive(inbound(RANI, RANI, "", "A", m));
        let link = e.all(RANI)[0].link.clone().unwrap();
        assert_eq!(
            (link.title.as_str(), link.text.as_str()),
            ("Contoh", "Halaman contoh")
        );
        assert_eq!((link.width, link.height), (800, 420));
        let row = e.all(RANI)[0].cursor.row;
        assert!(!e.store.preview(row).unwrap().unwrap().source.is_empty());
        e.store.sharpen_preview(row, b"gambar").unwrap();
        let sharp = e.store.preview(row).unwrap().unwrap();
        assert!(sharp.source.is_empty() && sharp.picture == b"gambar");

        e.receive(inbound(RANI, RANI, "", "B", pin(Pin::PIN_FOR_ALL)));
        let pinned = e.store.chats().unwrap()[0].pinned_message.clone().unwrap();
        assert_eq!(
            (pinned.key.id.as_str(), pinned.key.sender.as_str()),
            ("A", RANI)
        );
        // One that was pinned before it is let go of; the one on the bar stays.
        let other = pin_of("Z", Pin::UNPIN_FOR_ALL);
        e.receive(inbound(RANI, RANI, "", "B2", other));
        assert!(e.store.chats().unwrap()[0].pinned_message.is_some());
        e.receive(inbound(RANI, RANI, "", "C", pin(Pin::UNPIN_FOR_ALL)));
        assert_eq!(e.store.chats().unwrap()[0].pinned_message, None);

        let mut m = protocol(
            wa::message::protocol_message::Type::EPHEMERAL_SETTING,
            key(false, None, ""),
            "",
        );
        m.protocol_message
            .as_option_mut()
            .unwrap()
            .ephemeral_expiration = Some(86_400);
        e.receive(inbound(RANI, RANI, "", "D", m));
        assert_eq!(e.store.expiration(RANI).unwrap(), 86_400);
        assert_eq!(e.all(RANI).len(), 1);
    });
}

#[test]
fn posts_of_a_channel_are_listed_once_and_never_unread() {
    with_engine(|e, _| {
        let channel = "5@newsletter".to_string();
        e.input(From::Channels(vec![(channel.clone(), "Cuaca".into())]))
            .unwrap();
        let posts = || vec![(1, T as u64, Box::new(wa::Message::text("hujan")))];
        e.input(From::Posts(channel.clone(), posts())).unwrap();
        assert!(e.changed.contains(&channel));
        e.changed.clear();
        e.input(From::Posts(channel.clone(), posts())).unwrap();
        assert!(e.changed.is_empty(), "or the window would ask forever");
        assert_eq!(
            (e.all(&channel).len(), e.store.chats().unwrap()[0].unread),
            (1, 0)
        );
        e.input(From::Channels(vec![])).unwrap();
        assert!(e.store.chats().unwrap().is_empty());
    });
}

#[test]
fn only_admins_delete_what_others_wrote_in_a_group() {
    use wa::message::protocol_message::Type::REVOKE;
    const DINA: &str = "628333@s.whatsapp.net";
    with_engine(|e, _| {
        e.receive(inbound(GROUP, RANI, "", "A", wa::Message::text("penting")));
        let delete = |id: &str| {
            let fake = protocol(REVOKE, key(false, Some(RANI), "A"), "");
            inbound(GROUP, DINA, "", id, fake)
        };
        e.store.set_admins(GROUP, &[RANI.into()]).unwrap();
        e.receive(delete("B"));
        assert!(!e.all(GROUP)[0].revoked, "a member who is no admin");
        e.store
            .set_admins(GROUP, &[RANI.into(), DINA.into()])
            .unwrap();
        e.receive(delete("C"));
        assert!(e.all(GROUP)[0].revoked, "an admin");
    });
}

#[test]
fn without_a_key_or_a_connection_the_helper_answers_at_once() {
    use crate::model::{Span, Wish};
    with_engine(|e, updates| {
        e.receive(inbound(RANI, RANI, "", "A", wa::Message::text("halo")));
        let row = e.all(RANI)[0].cursor.row;
        let wish = Wish::Translate;
        e.command(Command::Ask { row, wish }).unwrap();
        let chat = RANI.to_string();
        e.command(Command::Digest {
            chat,
            span: Span::Newest(9),
        })
        .unwrap();
        let told: Vec<_> = updates.try_iter().collect();
        let waits = |u: &UiUpdate| {
            matches!(
                u,
                UiUpdate::Answer { text: None, .. } | UiUpdate::Digest { text: None, .. }
            )
        };
        assert_eq!(told.iter().filter(|u| waits(u)).count(), 2);
    });
}

#[tokio::test]
async fn logging_out_leaves_no_personal_file() {
    let folder = std::env::temp_dir().join(format!("walrust-logout-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("media")).unwrap();
    for file in ["session.db", "ai.key", "wallpaper.jpg", "media/foto.jpg"] {
        std::fs::write(folder.join(file), "x").unwrap();
    }
    delete_session(&folder).await.unwrap();
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    // And once more, when there is nothing left.
    delete_session(&folder).await.unwrap();
    std::fs::remove_dir(&folder).unwrap();
}

#[test]
fn goods_come_with_their_picture_and_answers_with_their_words() {
    with_engine(|e, _| {
        let mut picture = wa::message::ImageMessage::default();
        picture.direct_path = Some("/v/kue".into());
        picture.media_key = Some(vec![7; 32]);
        picture.mimetype = Some("image/jpeg".into());
        let mut goods = wa::message::product_message::ProductSnapshot::default();
        goods.title = Some("Kue lapis".into());
        goods.product_image = MessageField::some(picture);
        let mut p = wa::message::ProductMessage::default();
        p.product = MessageField::some(goods);
        let mut product = wa::Message::default();
        product.product_message = MessageField::some(p);
        let mut l = wa::message::ListResponseMessage::default();
        l.title = Some("Besok".into());
        let mut answer = wa::Message::default();
        answer.list_response_message = MessageField::some(l);
        e.receive(inbound(RANI, RANI, "", "A", product));
        e.receive(inbound(RANI, RANI, "", "B", answer));
        let all = e.all(RANI);
        let read = |i: usize| (all[i].kind, all[i].body.as_str());
        assert_eq!(read(0), (Kind::Image, "Produk: Kue lapis"));
        assert!(all[0].media.is_some(), "its picture can be loaded");
        assert_eq!(read(1), (Kind::Text, "Besok"));
    });
}

#[test]
fn answers_of_ai_agents_are_read_also_when_they_come_as_edits() {
    use wa::message::protocol_message::Type::MESSAGE_EDIT;
    let answer = |answer: wa::AIRichResponseMessage| {
        let mut m = wa::Message::default();
        m.rich_response_message = MessageField::some(answer);
        m
    };
    let text = |words: &str| {
        let mut part = wa::AIRichResponseSubMessage::default();
        part.message_text = Some(words.into());
        let mut a = wa::AIRichResponseMessage::default();
        a.submessages = vec![part];
        answer(a)
    };
    let json = |data: &str| {
        let mut u = wa::AIRichResponseUnifiedResponse::default();
        u.data = Some(data.as_bytes().to_vec());
        let mut a = wa::AIRichResponseMessage::default();
        a.unified_response = MessageField::some(u);
        answer(a)
    };
    let edit = |new: wa::Message| {
        let mut m = protocol(MESSAGE_EDIT, key(true, None, "A"), "");
        let p = m.protocol_message.as_option_mut().unwrap();
        p.edited_message = MessageField::some(new);
        m
    };
    with_engine(|e, _| {
        let read = |e: &Engine| (e.all(RANI)[0].kind, e.all(RANI)[0].body.clone());
        // The first piece holds nothing to read yet.
        e.receive(inbound(RANI, RANI, "", "A", answer(Default::default())));
        assert_eq!(read(e), (Kind::Unsupported, String::new()));
        e.receive(inbound(RANI, RANI, "", "E1", edit(text("Halo"))));
        assert_eq!(read(e), (Kind::Text, "Halo".into()));
        // A later piece that cannot be read takes nothing away.
        let nothing = answer(Default::default());
        e.receive(inbound(RANI, RANI, "", "E2", edit(nothing)));
        assert_eq!(read(e), (Kind::Text, "Halo".into()));
        let data = r#"{"sections":[{"primitive":{"text":"Halo juga"}},
            {"primitive":{"code_blocks":[{"content":"let "},{"content":"a;"}]}}]}"#;
        e.receive(inbound(RANI, RANI, "", "B", json(data)));
        assert_eq!(e.all(RANI)[1].body, "Halo juga\nlet a;");
    });
}
