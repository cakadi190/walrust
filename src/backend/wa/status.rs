//! Status updates and channels.
use super::{Engine, From, Result, files, ingest};
use super::{Job, Outgoing, UiUpdate};
use crate::lang::t;
use crate::model::{Kind, Media, Message, MessageKey, NewMessage, Paper, STATUS, Status};
use crate::say;
use wa::message::extended_text_message::FontType;
use whatsapp_rust::prelude::*;
use whatsapp_rust::waproto::protobuf::Enumeration;
use whatsapp_rust::waproto::{protobuf::MessageField, whatsapp as wa};
use whatsapp_rust::{StatusPrivacySetting, StatusSendOptions};

type Saved = wa::sync_action_value::StatusPrivacyAction;

/// Whom a status goes to.
#[derive(Clone, Debug, PartialEq)]
pub struct People {
    pub all: Vec<Jid>,
    pub rule: StatusPrivacySetting,
}

/// Follows what was chosen on the phone. `None` when that is unknown or of a kind we do
/// not know: then nothing may be sent, or someone could see what they should not.
pub fn people(contacts: &[String], listed: &[String], saved: &Saved) -> Option<People> {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
    let mode = match saved.modes.as_slice() {
        [] => saved.mode?.as_known(),
        [one] => one.as_known(),
        _ => return None,
    };
    let contacts = contacts.iter();
    let (all, rule): (Vec<&String>, _) = match mode? {
        Mode::CONTACTS => (contacts.collect(), StatusPrivacySetting::Contacts),
        Mode::DENY_LIST => (
            contacts.filter(|c| !listed.contains(c)).collect(),
            StatusPrivacySetting::DenyList,
        ),
        Mode::ALLOW_LIST => (listed.iter().collect(), StatusPrivacySetting::AllowList),
        _ => return None,
    };
    let all: Vec<Jid> = all.into_iter().filter_map(|c| c.parse().ok()).collect();
    (!all.is_empty()).then_some(People { all, rule })
}

pub async fn send(
    client: &Client,
    id: &str,
    body: String,
    media: Option<Media>,
    paper: Paper,
    to: &People,
) -> bool {
    let message = match media {
        Some(media) => files::message(&media, body, None),
        None => {
            let mut text = wa::message::ExtendedTextMessage::default();
            text.text = Some(body);
            text.background_argb = Some(0xff00_0000 | paper.color);
            text.font = <FontType as Enumeration>::from_i32(paper.font);
            text.text_argb = Some(0xffff_ffff);
            let mut message = wa::Message::default();
            message.extended_text_message = MessageField::some(text);
            Some(message)
        }
    };
    let (Some(message), Ok(id)) = (message, MessageId::new(id)) else {
        return false;
    };
    let options = StatusSendOptions::default()
        .with_privacy(to.rule)
        .with_message_id(id);
    client
        .status()
        .send_raw(message, &to.all, options)
        .await
        .is_ok()
}

pub async fn revoke(client: &Client, id: &str, to: &People) -> bool {
    let Ok(id) = MessageId::new(id) else {
        return false;
    };
    let options = StatusSendOptions::default().with_privacy(to.rule);
    client.status().revoke(id, &to.all, options).await.is_ok()
}

/// A message of a channel: its number there, its time and what it says.
pub type Post = (u64, u64, Box<wa::Message>);

impl Engine<'_> {
    pub fn status_people(&self) -> Result<Option<People>> {
        let Some(saved) = self
            .network
            .as_ref()
            .and_then(|n| n.client.status().audience())
        else {
            return Ok(None);
        };
        let listed = saved.user_jid.iter().map(|j| self.store.canonical(j));
        let listed: Vec<String> = listed.collect::<Result<_>>()?;
        Ok(people(&self.store.contacts()?, &listed, &saved))
    }

    /// Says who will see a new status.
    pub fn tell_audience(&self) -> Result<()> {
        let told = match self.status_people()? {
            None => String::new(),
            Some(People { all, rule }) => {
                let which = match rule {
                    StatusPrivacySetting::AllowList => t("Hanya yang dipilih"),
                    StatusPrivacySetting::DenyList => t("Kontak, dengan pengecualian"),
                    _ => t("Kontak"),
                };
                say!("{which} ({count} orang)", which, count = all.len())
            }
        };
        (self.updates)(UiUpdate::StatusAudience(told));
        Ok(())
    }

    pub fn post_status(&mut self, text: String, paper: Paper) -> Result<()> {
        if !self.may_post(STATUS)? {
            return Ok(());
        }
        let key = self.queue(Outgoing {
            chat: STATUS.into(),
            kind: Kind::Text,
            body: text,
            mentions: vec![],
            quoted_id: None,
            forwarded: false,
            media: None,
        })?;
        self.store.set_paper(&key, paper)?;
        self.send_pending()
    }

    /// Whoever posted it is told that we looked, unless read receipts are off.
    pub fn see_status(&mut self, target: MessageKey) -> Result<()> {
        let key = self.current_key(target)?;
        let Some(m) = self.store.message(&key)? else {
            return Ok(());
        };
        if !self.store.see_status(&key.id)? {
            return Ok(());
        }
        self.changed.insert(STATUS.into());
        self.store.queue_view(&key.id, &m.address)?;
        if self.online {
            self.send_views()?;
        }
        Ok(())
    }

    /// Tells the authors of statuses that we looked, those from while offline too.
    pub fn send_views(&self) -> Result<()> {
        let views = self.store.unsent_views()?;
        let Ok(jid) = STATUS.parse::<Jid>() else {
            return Ok(());
        };
        for (id, address) in views {
            if let Ok(author) = address.parse() {
                self.job(Job::Read {
                    chat: STATUS.into(),
                    jid: jid.clone(),
                    count: 0,
                    by_sender: vec![(author, vec![id])],
                });
            }
        }
        Ok(())
    }

    /// An answer to a status goes to whoever posted it, as an ordinary message.
    pub fn answer_status(&self, chat: String, quoted: Option<&MessageKey>) -> Result<String> {
        match quoted {
            Some(q) if chat == STATUS && !q.from_me() => {
                let author = self.store.canonical(&q.sender)?;
                // We may never have written to each other.
                self.store.upsert_chat(&author, "", false)?;
                Ok(author)
            }
            _ => Ok(chat),
        }
    }

    /// `false` after telling why it cannot be posted.
    pub fn may_post(&self, chat: &str) -> Result<bool> {
        if self.store.is_silent(chat)? {
            self.error("Hanya admin yang bisa mengirim pesan di grup ini.");
            return Ok(false);
        }
        let known = chat != STATUS || self.status_people()?.is_some();
        if !known {
            self.error(
                "Walrust belum tahu siapa yang boleh melihat statusmu. Buka privasi status di HP, simpan sekali, lalu coba lagi.",
            );
        }
        Ok(known)
    }

    pub fn revoke_status(&mut self, m: &Message) -> Result<()> {
        let Some(to) = self.status_people()? else {
            self.may_post(STATUS)?;
            return Ok(());
        };
        let key = m.key.clone();
        self.ask(move |client| async move {
            Some(match revoke(&client, &key.id, &to).await {
                true => From::Changed(key, super::Change::Revoke),
                false => From::Problem("Status gagal dihapus. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    pub fn load_channels(&mut self) {
        if !self.connected_or_error() {
            return;
        }
        self.ask(|client| async move {
            let Ok(found) = client.newsletter().list_subscribed().await else {
                return Some(From::Problem(
                    "Saluran belum bisa dimuat. Coba lagi.".into(),
                ));
            };
            let found = found.into_iter().map(|c| (ingest::id(&c.jid), c.name));
            Some(From::Channels(found.collect()))
        });
    }

    /// Fetched when looked at: following many channels must not cost anything.
    pub fn load_posts(&self, chat: &str) {
        let (true, Ok(jid)) = (self.online, chat.parse::<Jid>()) else {
            return;
        };
        let chat = chat.to_string();
        self.ask(|client| async move {
            let found = client.newsletter().get_messages(jid, 50, None).await.ok()?;
            let posts = found.into_iter().filter_map(|m| {
                let message = m.message?;
                Some((m.server_id, m.timestamp, Box::new(message)))
            });
            Some(From::Posts(chat, posts.collect()))
        });
    }

    pub fn posts(&mut self, chat: String, posts: Vec<Post>) -> Result<()> {
        let mut any = false;
        self.ingest(|i| {
            for (number, time, message) in &posts {
                any |= i.post(&chat, *number, *time as i64, message)?;
            }
            Ok(())
        })?;
        // Telling it without news would make the window ask again, without end.
        if any {
            self.changed.insert(chat);
        }
        Ok(())
    }
}

impl ingest::Ingest<'_> {
    fn post(&mut self, chat: &str, number: u64, time: i64, message: &wa::Message) -> Result<bool> {
        let Some((kind, body)) = ingest::told(message) else {
            return Ok(false);
        };
        let key = MessageKey {
            chat: chat.into(),
            sender: chat.into(),
            id: number.to_string(),
        };
        let media = files::describe_channel(message.get_base_message());
        if self.store.message(&key)?.is_some() {
            // Earlier versions kept only the words.
            return match media {
                Some(media) => self.store.add_media(&key, &media),
                None => Ok(false),
            };
        }
        // Votes of channels are open on the phone only.
        let kind = if kind == Kind::Poll { Kind::Card } else { kind };
        self.store.insert_message(&NewMessage {
            key,
            timestamp: time,
            kind,
            body,
            quoted_id: None,
            status: Status::Sent,
            address: chat.into(),
            mentions: vec![],
            forwarded: false,
            expires_at: None,
            media,
        })
    }
}
