//! Sending contacts, and messages that WhatsApp accepted before they were stored here.
use super::*;
use whatsapp_rust::SecurityCodeVersion;
use whatsapp_rust::waproto::protobuf::MessageField;

/// A contact as phones write it into messages.
fn vcard(name: &str, number: &str) -> String {
    let mut safe = String::new();
    for c in name.chars().filter(|c| !c.is_control()) {
        if matches!(c, '\\' | ',' | ';') {
            safe.push('\\');
        }
        safe.push(c);
    }
    format!(
        "BEGIN:VCARD\nVERSION:3.0\nN:;{safe};;;\nFN:{safe}\n\
         item1.TEL;waid={number}:+{number}\nitem1.X-ABLabel:Ponsel\nEND:VCARD"
    )
}

pub(super) fn message(person: &Mention) -> Option<wa::Message> {
    let number = crate::view::digits(&person.address);
    let name = person.name.trim_start_matches('~');
    let mut contact = wa::message::ContactMessage::default();
    contact.display_name = Some(name.into());
    contact.vcard = Some(vcard(name, number?));
    let mut message = wa::Message::default();
    message.contact_message = MessageField::some(contact);
    Some(message)
}

/// What the phone takes as the first name. A name saved before stands whole in the first
/// field, and without a last name only its first word counts. With only a last name there is
/// none.
fn first_name(first: &str, last: &str) -> Option<String> {
    match last.is_empty() {
        true => first.split_whitespace().next().map(str::to_string),
        false => Some(first.to_string()).filter(|f| !f.is_empty()),
    }
}

impl Engine<'_> {
    pub(super) fn send_contacts(&mut self, chat: &str, people: Vec<Mention>) -> Result<()> {
        let chat = self.store.canonical(chat)?;
        let (true, Ok(to)) = (self.connected_or_error(), chat.parse::<Jid>()) else {
            return Ok(());
        };
        let Some(n) = &self.network else {
            return Ok(());
        };
        let (client, inbox) = (n.client.clone(), n.inbox.clone());
        tokio::spawn(async move {
            for person in people {
                let Some(message) = message(&person) else {
                    continue;
                };
                let body = cards::card(&message).unwrap_or_default();
                let answer = match client.send(SendRequest::new(&to, message)).await {
                    Ok(sent) => From::Made(chat.clone(), sent.message_id.to_string(), body),
                    Err(_) => From::Problem("Kontak belum terkirim. Coba lagi.".into()),
                };
                if inbox.send(answer).is_err() {
                    return;
                }
            }
        });
        Ok(())
    }

    /// `who` is an id, or a phone number as people write it.
    pub(super) fn save_contact(
        &mut self,
        who: &str,
        first: &str,
        last: &str,
        on_phone: bool,
    ) -> Result<()> {
        let (first, last) = (first.trim(), last.trim());
        let name = format!("{first} {last}").trim().to_string();
        let first = first_name(first, last);
        let id = match who.contains('@') {
            true => self.store.canonical(who)?,
            false => match full_number(who, &self.own_number()) {
                Some(number) => format!("{number}@s.whatsapp.net"),
                None => {
                    self.error("Tulis nomor dengan kode negara, misalnya +62 812 3456 7890.");
                    return Ok(());
                }
            },
        };
        if name.is_empty() {
            self.error("Tulis dulu namanya.");
            return Ok(());
        }
        let jid = match id.parse::<Jid>() {
            Ok(jid) if jid.server == Server::Pn => jid,
            _ => {
                self.error("Nomor orang ini tidak dibagikan ke kamu, jadi belum bisa disimpan.");
                return Ok(());
            }
        };
        if !self.connected_or_error() {
            return Ok(());
        }
        self.ask(move |client| async move {
            let actions = client.chat_actions();
            let saved = actions.save_contact(&jid, Some(name.clone()), first, on_phone);
            Some(match saved.await {
                Ok(()) => From::ContactKept(id, name),
                Err(_) => From::Problem("Kontak belum tersimpan. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    pub(super) fn forget_contact(&mut self, id: &str) -> Result<()> {
        let id = self.store.canonical(id)?;
        let (true, Ok(jid)) = (self.connected_or_error(), id.parse::<Jid>()) else {
            return Ok(());
        };
        self.ask(move |client| async move {
            let removed = client.chat_actions().remove_contact(&jid).await;
            Some(match removed {
                Ok(()) => From::ContactKept(id, String::new()),
                Err(_) => From::Problem("Kontak belum terhapus. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    /// Asks for the numbers to compare. WhatsApp's library computes them from the keys of
    /// every device of both; nothing is marked as verified.
    pub(super) fn security_code(&mut self, id: String) {
        let jid = id.parse::<Jid>().ok().filter(|_| self.connected_or_error());
        let Some(jid) = jid else {
            let codes = Default::default();
            return (self.updates)(UiUpdate::SecurityCode { id, codes });
        };
        self.ask(move |client| async move {
            let signal = client.signal();
            // By phone number first, then by the id that hides it.
            let by_number = signal.security_code(&jid, SecurityCodeVersion::V3).await;
            let by_id = signal.security_code(&jid, SecurityCodeVersion::V4).await;
            let codes = [by_number, by_id].map(Result::unwrap_or_default);
            Some(From::SecurityCode(id, codes))
        });
    }

    /// WhatsApp says which of its bots an account gets, if any.
    pub(super) fn start_meta(&self) {
        if !self.connected_or_error() {
            return;
        }
        self.ask(|client| async move {
            let Ok(list) = client.bots().list().await else {
                return Some(From::Problem(
                    "Meta AI belum bisa dibuka. Coba lagi.".into(),
                ));
            };
            let bots = list.sections.into_iter().flat_map(|s| s.bots);
            let first = list.default_bot.map(|b| b.jid);
            Some(match first.or_else(|| bots.map(|b| b.jid).next()) {
                Some(bot) => From::Meta(bot),
                None => From::Problem("WhatsApp belum membuka Meta AI untuk akun ini.".into()),
            })
        });
    }

    /// Stores a message of ours that is already sent.
    pub(super) fn made(
        &mut self,
        chat: String,
        id: String,
        kind: Kind,
        body: String,
    ) -> Result<MessageKey> {
        let expiration = self.store.expiration(&chat)?;
        let timestamp = self.server_now().max(self.store.newest(&chat)?);
        let key = MessageKey {
            chat: chat.clone(),
            sender: String::new(),
            id,
        };
        self.store.insert_message(&NewMessage {
            key: key.clone(),
            timestamp,
            kind,
            body,
            quoted_id: None,
            status: Status::Sent,
            address: String::new(),
            mentions: vec![],
            forwarded: false,
            expires_at: (expiration > 0).then(|| timestamp + i64::from(expiration)),
            media: None,
        })?;
        self.changed.insert(chat);
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_gets_one_word_as_first_name_unless_told_more() {
        assert_eq!(first_name("Budi Santoso", "").as_deref(), Some("Budi"));
        assert_eq!(
            first_name("Bu Ratna", "Wulandari").as_deref(),
            Some("Bu Ratna")
        );
        assert_eq!(first_name("", "Santoso"), None);
        assert_eq!(first_name("", ""), None);
    }

    #[test]
    fn a_sent_contact_reads_like_a_received_one() {
        let person = |address: &str| Mention {
            address: address.into(),
            name: "Dina; Kos\n2".into(),
        };
        let sent = message(&person("62811@s.whatsapp.net")).unwrap();
        let card = sent.contact_message.vcard.as_deref().unwrap();
        assert!(card.contains("FN:Dina\\; Kos2\n") && card.lines().count() == 7);
        assert!(cards::card(&sent).unwrap().ends_with("+62811"));
        assert!(message(&person("7@lid")).is_none(), "no number to pass on");
    }
}
