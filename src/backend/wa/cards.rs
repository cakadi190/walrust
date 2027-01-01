//! Messages without a file that are told in words, and polls.
use crate::lang::t;
use crate::model::Place;
use crate::say;
use whatsapp_rust::waproto::{protobuf::MessageField, whatsapp as wa};

fn lines(parts: &[&str]) -> String {
    let filled: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    filled.join("\n")
}

fn map(latitude: Option<f64>, longitude: Option<f64>) -> String {
    match (latitude, longitude) {
        (Some(y), Some(x)) => format!("https://www.google.com/maps?q={y:.6},{x:.6}"),
        _ => String::new(),
    }
}

/// Phone numbers in a vCard.
fn numbers(vcard: &str) -> Vec<&str> {
    let is_number = |line: &&str| {
        let field = line.split([':', ';']).next().unwrap_or_default();
        // Apps write "item1.TEL" too.
        field
            .rsplit('.')
            .next()
            .is_some_and(|f| f.eq_ignore_ascii_case("TEL"))
    };
    let value = |line: &'_ str| line.rfind(':').map(|i| i + 1);
    vcard
        .lines()
        .filter(is_number)
        .filter_map(|line| value(line).map(|i| line[i..].trim()))
        .filter(|n| !n.is_empty())
        .take(5)
        .collect()
}

fn contact(c: &wa::message::ContactMessage) -> String {
    let name = c.display_name.as_deref().unwrap_or(t("Tanpa nama"));
    let numbers = numbers(c.vcard.as_deref().unwrap_or_default()).join("\n");
    lines(&[&say!("Kontak: {name}", name), &numbers])
}

pub fn poll(m: &wa::Message) -> Option<&wa::message::PollCreationMessage> {
    let polls = [
        &m.poll_creation_message,
        &m.poll_creation_message_v2,
        &m.poll_creation_message_v3,
        &m.poll_creation_message_v5,
        &m.poll_creation_message_v6,
    ];
    polls.into_iter().find_map(|p| p.as_option())
}

/// The options of a poll, and whether more than one can be chosen.
pub fn poll_options(p: &wa::message::PollCreationMessage) -> (Vec<String>, bool) {
    let names = p.options.iter().filter_map(|o| o.option_name.clone());
    (names.collect(), p.selectable_options_count != Some(1))
}

/// Where a shared place is, and its name and address below each other.
pub fn place(m: &wa::Message) -> Option<(Place, String)> {
    let l = m.location_message.as_option()?;
    let place = crate::place::at(l.degrees_latitude?, l.degrees_longitude?)?;
    let name = l.name.as_deref().unwrap_or_default();
    // Some apps repeat the name there.
    let address = l.address.as_deref().filter(|a| *a != name);
    Some((place, lines(&[name, address.unwrap_or_default()])))
}

/// The map that its sender put into the message.
pub fn place_map(m: &wa::Message) -> Option<&[u8]> {
    let l = m.location_message.as_option()?;
    let map = l.jpeg_thumbnail.as_deref()?;
    (!map.is_empty() && map.len() < 200 << 10).then_some(map)
}

/// A message about a place, the other way round.
pub fn place_message(
    place: Place,
    body: &str,
    map: &[u8],
    context: Option<wa::ContextInfo>,
) -> wa::Message {
    let (north, east) = crate::place::north_east(place);
    let (name, address) = body.split_once('\n').unwrap_or((body, ""));
    let mut l = wa::message::LocationMessage::default();
    l.degrees_latitude = Some(north);
    l.degrees_longitude = Some(east);
    l.name = (!name.is_empty()).then(|| name.into());
    l.address = (!address.is_empty()).then(|| address.into());
    l.jpeg_thumbnail = crate::media::card_thumbnail(map);
    l.context_info = context.map(MessageField::some).unwrap_or_default();
    let mut message = wa::Message::default();
    message.location_message = MessageField::some(l);
    message
}

/// Something to meet for, in words.
pub fn event(
    name: &str,
    cancelled: bool,
    starts: Option<i64>,
    place: &str,
    about: &str,
    link: &str,
) -> String {
    let title = match cancelled {
        true => say!("Acara dibatalkan: {name}", name),
        false => say!("Acara: {name}", name),
    };
    let time = starts
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .map(|t| t.with_timezone(&chrono::Local).format("%d/%m/%Y %H.%M"))
        .map_or(String::new(), |t| t.to_string());
    lines(&[&title, &time, place, about, link])
}

/// The message in words, if it is one of these.
pub fn card(m: &wa::Message) -> Option<String> {
    if let Some(l) = m.live_location_message.as_option() {
        let link = map(l.degrees_latitude, l.degrees_longitude);
        let caption = l.caption.as_deref().unwrap_or_default();
        let title = t("Lokasi terkini (tidak diperbarui di sini)");
        return Some(lines(&[title, caption, &link]));
    }
    if let Some(c) = m.contact_message.as_option() {
        return Some(contact(c));
    }
    if let Some(c) = m.contacts_array_message.as_option() {
        let all: Vec<String> = c.contacts.iter().take(20).map(contact).collect();
        return Some(all.join("\n"));
    }
    if let Some(e) = m.event_message.as_option() {
        let place = e.location.as_option().and_then(|l| l.name.as_deref());
        return Some(event(
            e.name.as_deref().unwrap_or_default(),
            e.is_canceled == Some(true),
            e.start_time,
            place.unwrap_or_default(),
            e.description.as_deref().unwrap_or_default(),
            e.join_link.as_deref().unwrap_or_default(),
        ));
    }
    let g = m.group_invite_message.as_option()?;
    let name = g.group_name.as_deref().unwrap_or_default();
    let caption = g.caption.as_deref().unwrap_or_default();
    let how = t("Untuk bergabung, buka di HP.");
    Some(lines(&[&say!("Undangan grup: {name}", name), caption, how]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::prelude::MessageBuilderExt;

    #[test]
    fn places_contacts_and_polls_are_read() {
        let mut m = wa::Message::default();
        let mut l = wa::message::LocationMessage::default();
        l.degrees_latitude = Some(-6.2);
        l.degrees_longitude = Some(106.8);
        l.name = Some("Monas".into());
        m.location_message = MessageField::some(l);
        let (at, words) = place(&m).unwrap();
        assert_eq!((at.north, at.east), (-6_200_000, 106_800_000));
        assert_eq!(words, "Monas");
        // Sent on, it says the same.
        assert_eq!(
            place(&place_message(at, &words, &[], None)),
            Some((at, words))
        );

        let mut m = wa::Message::default();
        let mut c = wa::message::ContactMessage::default();
        c.display_name = Some("Dina".into());
        c.vcard = Some("BEGIN:VCARD\nFN:Dina\nitem1.TEL;waid=62811:+62 811\nEND:VCARD".into());
        m.contact_message = MessageField::some(c);
        assert_eq!(card(&m).unwrap(), "Kontak: Dina\n+62 811");

        let mut m = wa::Message::default();
        let mut p = wa::message::PollCreationMessage::default();
        p.name = Some("Makan?".into());
        let mut o = wa::message::poll_creation_message::Option::default();
        o.option_name = Some("Soto".into());
        p.options = vec![o];
        m.poll_creation_message_v3 = MessageField::some(p);
        assert_eq!(poll_options(poll(&m).unwrap()), (vec!["Soto".into()], true));
        assert!(card(&wa::Message::text("hai")).is_none());
    }
}
