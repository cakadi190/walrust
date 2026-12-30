//! Everything we send, one at a time so messages keep their order.
use super::{Client, From, cards, files, ingest, status};
use crate::lang::t;
use crate::model::{EVERYONE, Kind, Media, MessageKey, Paper, Place, Preview, Quote};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use whatsapp_rust::PinDuration;
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::types::message::AddressingMode;
use whatsapp_rust::waproto::{protobuf::MessageField, whatsapp as wa};

/// A reply's target as WhatsApp addresses it.
#[derive(Debug, PartialEq)]
pub struct Quoted {
    pub id: String,
    /// It is a status, and this an answer to it.
    pub status: bool,
    /// `None` when we wrote it.
    pub author: Option<Jid>,
    /// Boxed, so that a message without one stays small.
    pub quote: Box<Quote>,
}

pub enum Job {
    Text {
        id: String,
        chat: Jid,
        body: String,
        mentions: Vec<String>,
        quoted: Option<Quoted>,
        forwarded: bool,
        expiration: u32,
        /// Already uploaded; `body` is then its caption.
        media: Option<Media>,
        /// `body` is then its name and address.
        place: Option<Place>,
        /// The map there, or empty.
        map: Box<[u8]>,
        /// To draw the map with, and the row to keep it for.
        draw: Option<Box<(Arc<crate::map::Maps>, i64)>>,
        /// The card of the link in it.
        card: Option<Box<Preview>>,
        /// A link whose page has not been asked yet, and where to keep its card.
        look: Option<Box<(MessageKey, String)>>,
    },
    Change {
        chat: Jid,
        /// `None` for our own message.
        author: Option<Jid>,
        target: MessageKey,
        change: Change,
        /// Of a photo or video whose caption is edited: it is sent along again, or the
        /// message would turn into text.
        media: Option<Box<Media>>,
        /// Of a reaction: the one that was there, to put back if this one is not sent.
        before: Option<String>,
    },
    Read {
        chat: String,
        jid: Jid,
        count: u32,
        by_sender: Vec<(Jid, Vec<String>)>,
    },
    Typing {
        chat: Jid,
        active: bool,
    },
    /// To our own status.
    Status {
        id: String,
        body: String,
        media: Option<Media>,
        /// For words without a file.
        paper: Paper,
        people: status::People,
    },
    Online(bool),
    /// Ask to be told when this person is typing.
    Watch(Jid),
}

/// A change to an existing message; stored only once WhatsApp has accepted it.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    React(String),
    Edit { body: String, mentions: Vec<String> },
    Revoke,
    Pin(bool),
}

const TIMEOUT: Duration = Duration::from_secs(90);

pub async fn run(
    client: Arc<Client>,
    mut jobs: UnboundedReceiver<Job>,
    inbox: UnboundedSender<From>,
) {
    while let Some(job) = jobs.recv().await {
        let failed_id = match &job {
            Job::Text { id, .. } | Job::Status { id, .. } => Some(id.clone()),
            _ => None,
        };
        let undo = match &job {
            Job::Change {
                target,
                change: Change::React(sent),
                before: Some(before),
                ..
            } => Some(From::Unreacted {
                target: target.clone(),
                sent: sent.clone(),
                before: before.clone(),
            }),
            _ => None,
        };
        let result = tokio::time::timeout(TIMEOUT, send(&client, job)).await;
        if undo.is_some() {
            // Success was shown before it was sent.
            if !matches!(result, Ok(Ok(_)))
                && let Some(undo) = undo
                && inbox.send(undo).is_err()
            {
                return;
            }
            continue;
        }
        let answer = match (result, failed_id) {
            (Ok(Ok(answer)), _) => answer,
            // Errors can quote message content, so only the fact is reported.
            (_, Some(id)) => Some(From::SendFailed(id)),
            (Ok(Err(e)), None) => e.map(|e| From::Problem(e.into())),
            (Err(_), None) => Some(From::Problem("WhatsApp tidak menjawab. Coba lagi.".into())),
        };
        if let Some(answer) = answer
            && inbox.send(answer).is_err()
        {
            return;
        }
    }
}

/// `Err(None)` is a failure not worth telling the user about.
async fn send(client: &Client, job: Job) -> Result<Option<From>, Option<&'static str>> {
    let ok = |sent: bool, problem| if sent { Ok(None) } else { Err(problem) };
    match job {
        Job::Text {
            id,
            chat,
            body,
            mentions,
            quoted,
            forwarded,
            expiration,
            media,
            place,
            mut map,
            draw,
            card,
            look,
        } => {
            let (card, mut found) = match look {
                Some(look) => {
                    let (key, url) = *look;
                    let work = tokio::task::spawn_blocking(move || crate::unfurl::look(&url));
                    // The message must not wait for a slow page.
                    let card = tokio::time::timeout(Duration::from_secs(6), work).await;
                    let card = card.ok().and_then(Result::ok).flatten();
                    (
                        card.clone().map(Box::new),
                        card.map(|c| From::Carded(key, c)),
                    )
                }
                None => (card, None),
            };
            if let (Some(place), Some(draw)) = (place, draw) {
                let (maps, row) = *draw;
                let work = tokio::task::spawn_blocking(move || maps.small(place));
                // Most of it was just on the screen.
                let drawn = tokio::time::timeout(Duration::from_secs(6), work).await;
                if let Some(drawn) = drawn.ok().and_then(Result::ok).flatten() {
                    found = Some(From::Mapped(row, Some(drawn.clone())));
                    map = drawn.into();
                }
            }
            let own = match &quoted {
                Some(q) if q.author.is_none() => own_address(client, &chat).await,
                _ => None,
            };
            let mut message = match media {
                None if let Some(place) = place => {
                    cards::place_message(place, &body, &map, context(mentions, quoted, own))
                }
                None => {
                    let mut message = text_message(body.clone(), mentions, quoted, own);
                    if let Some(card) = card {
                        files::add_card(client, &mut message, *card, &body).await;
                    }
                    message
                }
                Some(m) => files::message(&m, body, context(mentions, quoted, own)).ok_or(None)?,
            };
            if forwarded {
                message = message.prepare_for_forward();
            }
            let mut options =
                SendOptions::default().with_message_id(MessageId::new(id).map_err(|_| None)?);
            options.ephemeral_expiration = (expiration > 0).then_some(expiration);
            // Success is reported by the server's acknowledgement, not here.
            let sent = client
                .send(SendRequest::new(&chat, message).with_options(options))
                .await;
            sent.map(|_| found).map_err(|_| None)
        }
        Job::Change {
            chat,
            author,
            target,
            change,
            media,
            ..
        } => {
            let id = MessageId::new(&target.id).map_err(|_| None)?;
            let to = MessageRef::new(&chat, id, author.as_ref(), author.is_none())
                .map_err(|_| Some(t("Pesan ini tidak bisa diubah.")))?;
            let (sent, problem) = match &change {
                Change::React(emoji) => (
                    client.send_reaction(&to, emoji).await.is_ok(),
                    t("Reaksi gagal dikirim. Coba lagi."),
                ),
                Change::Edit { body, mentions } => {
                    let new = match media {
                        Some(m) => {
                            let context = context(mentions.clone(), None, None);
                            files::message(&m, body.clone(), context).ok_or(None)?
                        }
                        None => text_message(body.clone(), mentions.clone(), None, None),
                    };
                    (
                        client.edit_message(EditRequest::new(to, new)).await.is_ok(),
                        t(
                            "Pesan gagal diedit. WhatsApp hanya mengizinkannya dalam 15 menit setelah terkirim.",
                        ),
                    )
                }
                Change::Pin(on) => {
                    let sent = match on {
                        true => client.pin_message(&to, PinDuration::Days30).await,
                        false => client.unpin_message(&to).await,
                    };
                    let problem =
                        t("Sematan gagal diubah. Di grup, mungkin hanya admin yang boleh.");
                    (sent.is_ok(), problem)
                }
                Change::Revoke => (
                    client.revoke_message(&to).await.is_ok(),
                    t("Pesan gagal dihapus untuk semua orang."),
                ),
            };
            if sent {
                Ok(Some(From::Changed(target, change)))
            } else {
                Err(Some(problem))
            }
        }
        Job::Read {
            chat,
            jid,
            count,
            by_sender,
        } => {
            for (sender, ids) in &by_sender {
                let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
                let (to, participant) = receipt_for(&jid, sender);
                client
                    .mark_as_read(to, participant, &ids)
                    .await
                    .map_err(|_| None)?;
            }
            Ok(Some(match chat.as_str() {
                crate::model::STATUS => {
                    From::ViewsSent(by_sender.into_iter().flat_map(|s| s.1).collect())
                }
                _ => From::ReadsSent(chat, count),
            }))
        }
        Job::Typing { chat, active } => {
            let state = client.chatstate();
            let sent = if active {
                state.send_composing(&chat).await
            } else {
                state.send_paused(&chat).await
            };
            ok(sent.is_ok(), None)
        }
        Job::Status {
            id,
            body,
            media,
            paper,
            people,
        } => {
            let sent = status::send(client, &id, body, media, paper, &people).await;
            ok(sent, None)
        }
        Job::Online(online) => {
            let presence = client.presence();
            let sent = if online {
                presence.set_available().await
            } else {
                presence.set_unavailable().await
            };
            ok(sent.is_ok(), None)
        }
        Job::Watch(person) => ok(client.presence().subscribe(person).await.is_ok(), None),
    }
}

/// Where to say that something from `sender` was read, and whom to name there. A direct
/// receipt goes to the address the messages came from.
pub fn receipt_for<'a>(chat: &'a Jid, sender: &'a Jid) -> (&'a Jid, Option<&'a Jid>) {
    if chat.server == Server::Group || ingest::is_status(chat) {
        (chat, Some(sender))
    } else {
        (sender, None)
    }
}

/// How the other members of `chat` see us.
pub async fn own_address(client: &Client, chat: &Jid) -> Option<Jid> {
    let by_lid = chat.server == Server::Lid
        || chat.server == Server::Group
            && client
                .groups()
                .routing_info(chat)
                .await
                .is_ok_and(|g| g.addressing_mode == AddressingMode::Lid);
    let own = if by_lid { client.lid() } else { None };
    own.or_else(|| client.pn()).map(|j| j.to_non_ad())
}

fn text_message(
    body: String,
    mentions: Vec<String>,
    quoted: Option<Quoted>,
    own: Option<Jid>,
) -> wa::Message {
    match context(mentions, quoted, own) {
        Some(context) => wa::Message::text_with_context(body, context),
        None => wa::Message::text(body),
    }
}

/// `None` when there is nothing to say about the message.
fn context(
    mut mentions: Vec<String>,
    quoted: Option<Quoted>,
    own: Option<Jid>,
) -> Option<wa::ContextInfo> {
    if mentions.is_empty() && quoted.is_none() {
        return None;
    }
    let mut context = wa::ContextInfo::default();
    let people = mentions.len();
    mentions.retain(|m| m != EVERYONE);
    context.non_jid_mentions = (mentions.len() < people).then_some(1);
    context.mentioned_jid = mentions;
    if let Some(q) = quoted {
        context.stanza_id = Some(q.id);
        context.remote_jid = q.status.then(|| crate::model::STATUS.into());
        context.participant = q.author.or(own).map(|j| j.to_non_ad_string());
        context.quoted_message = MessageField::some(quoted_content(*q.quote));
    }
    Some(context)
}

/// Apps show their own copy of the quoted message; this is for those that lack it.
fn quoted_content(quote: Quote) -> wa::Message {
    let mut message = wa::Message::default();
    match quote.kind {
        Some(Kind::Image) => {
            let mut image = wa::message::ImageMessage::default();
            image.caption = Some(quote.body);
            message.image_message = MessageField::some(image);
        }
        Some(Kind::Document) => {
            let mut document = wa::message::DocumentMessage::default();
            document.file_name = Some(quote.body);
            message.document_message = MessageField::some(document);
        }
        _ => message.conversation = Some(quote.body),
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_and_mentions_carry_their_context() {
        let own: Jid = "628111@s.whatsapp.net".parse().unwrap();
        let quoted = |author| Quoted {
            id: "Q".into(),
            status: false,
            author,
            quote: Box::new(Quote {
                kind: Some(Kind::Text),
                body: "asli".into(),
                ..Quote::default()
            }),
        };
        let mentions = vec!["7@lid".to_string()];
        let author: Jid = "9@lid".parse().unwrap();
        let m = text_message(
            "halo @7".into(),
            mentions.clone(),
            Some(quoted(Some(author))),
            None,
        );
        let c = m.context_info().unwrap();
        assert_eq!(m.text_content(), Some("halo @7"));
        assert_eq!(c.mentioned_jid, mentions);
        assert_eq!(c.non_jid_mentions, None);
        let all = context(vec!["7@lid".into(), EVERYONE.into()], None, None).unwrap();
        assert_eq!(
            (all.mentioned_jid, all.non_jid_mentions),
            (mentions, Some(1))
        );
        assert_eq!(c.stanza_id.as_deref(), Some("Q"));
        assert_eq!(c.participant.as_deref(), Some("9@lid"));
        assert_eq!(c.quoted_message.text_content(), Some("asli"));

        let m = text_message("ya".into(), vec![], Some(quoted(None)), Some(own));
        let participant = m.context_info().unwrap().participant.clone();
        assert_eq!(participant.as_deref(), Some("628111@s.whatsapp.net"));
        assert!(
            text_message("polos".into(), vec![], None, None)
                .context_info()
                .is_none()
        );
    }
}
