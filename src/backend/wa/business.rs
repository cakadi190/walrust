//! What businesses write: goods, orders, messages with buttons, and their profile.
//! Everything comes from strangers, so links are always shown in full.
use crate::lang::t;
use crate::model::{Business, Open};
use crate::{say, view};
use serde_json::Value;
use whatsapp_rust::wacore::iq::business::{BusinessHourMode, BusinessProfile, DayOfWeek};
use whatsapp_rust::waproto::{protobuf::MessageField, whatsapp as wa};

use wa::message::interactive_message::{NativeFlowMessage, header};
use wa::message::template_message::{HydratedFourRowTemplate, hydrated_four_row_template};
use wa::message::{
    ButtonsMessage, InteractiveMessage, ListMessage, OrderMessage, ProductMessage, buttons_message,
};

/// How many choices, or cards beside each other, are told.
const MOST: usize = 30;

fn lines<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let filled = parts.into_iter().map(str::trim).filter(|p| !p.is_empty());
    filled.collect::<Vec<_>>().join("\n")
}

fn or_empty(text: &Option<String>) -> &str {
    text.as_deref().unwrap_or_default()
}

fn web(link: &str) -> bool {
    link.starts_with("https://") || link.starts_with("http://")
}

/// The number in the address of a business; `None` for one that hides it.
fn number(address: &str) -> Option<&str> {
    let (user, server) = address.split_once('@')?;
    let user = user.split(':').next()?;
    let known = matches!(server, "s.whatsapp.net" | "c.us");
    let digits = !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit());
    (known && digits).then_some(user)
}

/// Opens everything that a business sells, in WhatsApp itself. This is the address that
/// WhatsApp gives out for it.
fn catalog(address: &str) -> String {
    number(address).map_or(String::new(), |n| format!("https://wa.me/c/{n}"))
}

/// What can be pressed below a message. Links, numbers and codes are told in full; the rest
/// answers for the user, which only the phone can do.
#[derive(Default)]
struct Buttons {
    lines: Vec<String>,
    pick: bool,
}

impl Buttons {
    fn push(&mut self, line: String) {
        if self.lines.len() < MOST {
            self.lines.push(line);
        }
    }

    fn tell(&mut self, label: &str, what: &str) {
        match (label.trim(), what.trim()) {
            (label, "") => self.choice(label, ""),
            ("", what) => self.push(what.into()),
            (label, what) => self.push(format!("{label}: {what}")),
        }
    }

    fn link(&mut self, label: &str, url: &str) {
        self.tell(label, if web(url) { url } else { "" });
    }

    fn choice(&mut self, label: &str, more: &str) {
        match (label.trim(), more.trim()) {
            ("", _) => return,
            (label, "") => self.push(format!("• {label}")),
            (label, more) => self.push(format!("• {label}: {more}")),
        }
        self.pick = true;
    }

    fn flow(&mut self, flow: &NativeFlowMessage) {
        for b in &flow.buttons {
            let params = or_empty(&b.button_params_json);
            let params: Value = serde_json::from_str(params).unwrap_or_default();
            let word = |name: &str| params[name].as_str().unwrap_or_default();
            let label = word("display_text");
            match or_empty(&b.name) {
                "cta_url" => self.link(label, word("url")),
                "cta_call" => self.tell(label, word("phone_number")),
                "cta_copy" => self.tell(label, word("copy_code")),
                "single_select" => {
                    let sections = params["sections"].as_array().into_iter().flatten();
                    let rows = sections.flat_map(|s| s["rows"].as_array().into_iter().flatten());
                    for row in rows {
                        let word = |name: &str| row[name].as_str().unwrap_or_default();
                        self.choice(word("title"), word("description"));
                    }
                }
                _ => self.choice(label, ""),
            }
        }
    }

    /// `said`, and below it what can be pressed.
    fn below(self, said: String) -> String {
        let how = if self.pick {
            t("Untuk memilih, buka di HP.")
        } else {
            ""
        };
        let below = lines(self.lines.iter().map(String::as_str).chain([how]));
        match (said.is_empty(), below.is_empty()) {
            (_, true) => said,
            (true, _) => below,
            _ => format!("{said}\n\n{below}"),
        }
    }
}

/// An amount as WhatsApp counts, in thousandths; empty if there is none.
fn money(thousandths: Option<i64>, currency: &str) -> String {
    let Some(amount) = thousandths.and_then(|a| u64::try_from(a).ok()) else {
        return String::new();
    };
    if amount == 0 {
        return String::new();
    }
    // As they are written where the language is spoken.
    let (group, point) = match crate::lang::now() {
        "id" | "es" => ('.', ','),
        _ => (',', '.'),
    };
    let whole = (amount / 1000).to_string();
    let mut text = String::new();
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            text.push(group);
        }
        text.push(digit);
    }
    let cents = amount % 1000 / 10;
    if cents > 0 {
        text += &format!("{point}{cents:02}");
    }
    match currency.trim() {
        "" => text,
        "IDR" => format!("Rp {text}"),
        other => format!("{other} {text}"),
    }
}

fn product(p: &ProductMessage) -> String {
    let owner = or_empty(&p.business_owner_jid);
    let (body, footer) = (or_empty(&p.body), or_empty(&p.footer));
    let Some(s) = p.product.as_option() else {
        let c = p.catalog.as_option();
        let name = c.map_or("", |c| or_empty(&c.title));
        let about = c.map_or("", |c| or_empty(&c.description));
        let title = say!("Katalog: {name}", name);
        return lines([title.as_str(), about, body, footer, &catalog(owner)]);
    };
    let name = or_empty(&s.title);
    let currency = or_empty(&s.currency_code);
    let usual = money(s.price_amount1000, currency);
    let now = money(s.sale_price_amount1000, currency);
    let price = match (now.is_empty(), usual.is_empty() || now == usual) {
        (true, _) => usual,
        (_, true) => now,
        _ => say!("{now} (harga biasa {usual})", now, usual),
    };
    let id = or_empty(&s.product_id);
    let known = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    let page = match number(owner).filter(|_| known) {
        Some(n) => format!("https://wa.me/p/{id}/{n}"),
        None => String::new(),
    };
    let own = Some(or_empty(&s.url)).filter(|u| web(u));
    let title = say!("Produk: {name}", name);
    let about = or_empty(&s.description);
    let own = own.unwrap_or_default();
    lines([title.as_str(), &price, about, body, footer, own, &page])
}

fn order(o: &OrderMessage) -> String {
    let name = or_empty(&o.order_title);
    let title = say!("Pesanan: {name}", name);
    let count = match o.item_count {
        Some(n) if n > 0 => say!("{n} barang", n),
        _ => String::new(),
    };
    let total = money(o.total_amount1000, or_empty(&o.total_currency_code));
    let total = match total.is_empty() {
        true => total,
        false => say!("Total: {total}", total),
    };
    let how = t("Isi pesanannya bisa dilihat di HP.");
    lines([title.as_str(), &count, &total, or_empty(&o.message), how])
}

fn interactive(m: &wa::Message) -> Option<&InteractiveMessage> {
    use wa::message::template_message::Format;
    m.interactive_message
        .as_option()
        .or_else(|| match &m.template_message.as_option()?.format {
            Some(Format::InteractiveMessageTemplate(i)) => Some(i),
            _ => None,
        })
}

fn template(m: &wa::Message) -> Option<&HydratedFourRowTemplate> {
    use wa::message::template_message::Format;
    let all = m.template_message.as_option()?;
    all.hydrated_template.as_option().or(match &all.format {
        Some(Format::HydratedFourRowTemplate(h)) => Some(h),
        _ => None,
    })
}

/// One message with buttons, or one card of several.
fn card(i: &InteractiveMessage) -> String {
    use wa::message::interactive_message::InteractiveMessage as Kind;
    let head = i.header.as_option();
    let goods = match head.and_then(|h| h.media.as_ref()) {
        Some(header::Media::ProductMessage(p)) => product(p),
        _ => String::new(),
    };
    let said = lines([
        head.map_or("", |h| or_empty(&h.title)),
        head.map_or("", |h| or_empty(&h.subtitle)),
        goods.as_str(),
        i.body.as_option().map_or("", |b| or_empty(&b.text)),
        i.footer.as_option().map_or("", |f| or_empty(&f.text)),
    ]);
    let mut buttons = Buttons::default();
    if let Some(Kind::NativeFlowMessage(flow)) = &i.interactive_message {
        buttons.flow(flow);
    }
    buttons.below(said)
}

fn cards(i: &InteractiveMessage) -> String {
    use wa::message::interactive_message::InteractiveMessage as Kind;
    let mut all = vec![card(i)];
    if let Some(Kind::CarouselMessage(more)) = &i.interactive_message {
        all.extend(more.cards.iter().take(MOST).map(card));
    }
    all.retain(|c| !c.is_empty());
    all.join("\n\n")
}

fn rows(h: &HydratedFourRowTemplate) -> String {
    use wa::hydrated_template_button::HydratedButton as Button;
    let title = match &h.title {
        Some(hydrated_four_row_template::Title::HydratedTitleText(title)) => title,
        _ => "",
    };
    let said = lines([
        title,
        or_empty(&h.hydrated_content_text),
        or_empty(&h.hydrated_footer_text),
    ]);
    let mut buttons = Buttons::default();
    for b in &h.hydrated_buttons {
        match &b.hydrated_button {
            Some(Button::UrlButton(b)) => buttons.link(or_empty(&b.display_text), or_empty(&b.url)),
            Some(Button::CallButton(b)) => {
                buttons.tell(or_empty(&b.display_text), or_empty(&b.phone_number));
            }
            Some(Button::QuickReplyButton(b)) => buttons.choice(or_empty(&b.display_text), ""),
            _ => {}
        }
    }
    buttons.below(said)
}

fn asks(b: &ButtonsMessage) -> String {
    let title = match &b.header {
        Some(buttons_message::Header::Text(title)) => title,
        _ => "",
    };
    let said = lines([title, or_empty(&b.content_text), or_empty(&b.footer_text)]);
    let mut buttons = Buttons::default();
    for b in &b.buttons {
        let text = b.button_text.as_option();
        buttons.choice(text.map_or("", |b| or_empty(&b.display_text)), "");
    }
    buttons.below(said)
}

fn list(l: &ListMessage) -> String {
    let goods = l.product_list_info.as_option();
    let shop = goods.map_or(String::new(), |g| catalog(or_empty(&g.business_owner_jid)));
    let said = lines([
        or_empty(&l.title),
        or_empty(&l.description),
        or_empty(&l.footer_text),
        &shop,
    ]);
    let mut buttons = Buttons::default();
    for row in l.sections.iter().flat_map(|s| &s.rows) {
        buttons.choice(or_empty(&row.title), or_empty(&row.description));
    }
    for part in goods.iter().flat_map(|g| &g.product_sections) {
        buttons.choice(or_empty(&part.title), "");
    }
    buttons.below(said)
}

/// What someone chose from such a message.
fn answer(m: &wa::Message) -> Option<&str> {
    use wa::message::buttons_response_message::Response;
    if let Some(l) = m.list_response_message.as_option() {
        return l.title.as_deref();
    }
    if let Some(b) = m.buttons_response_message.as_option() {
        return match &b.response {
            Some(Response::SelectedDisplayText(text)) => Some(text),
            _ => None,
        };
    }
    if let Some(b) = m.template_button_reply_message.as_option() {
        return b.selected_display_text.as_deref();
    }
    let i = m.interactive_response_message.as_option()?;
    i.body.as_option()?.text.as_deref()
}

/// The message in words, if it is one of these.
pub fn words(m: &wa::Message) -> Option<String> {
    let said = if let Some(p) = m.product_message.as_option() {
        product(p)
    } else if let Some(o) = m.order_message.as_option() {
        order(o)
    } else if let Some(i) = interactive(m) {
        cards(i)
    } else if let Some(h) = template(m) {
        rows(h)
    } else if let Some(b) = m.buttons_message.as_option() {
        asks(b)
    } else if let Some(l) = m.list_message.as_option() {
        list(l)
    } else {
        answer(m)?.trim().to_string()
    };
    (!said.is_empty()).then_some(said)
}

/// The picture, video or document on top of such a message, as a message of its own;
/// `None` if there is none that can be loaded.
pub fn file(m: &wa::Message) -> Option<wa::Message> {
    use buttons_message::Header as Asked;
    use header::Media as Shown;
    use hydrated_four_row_template::Title as Told;
    let mut top = wa::Message::default();
    let goods = |p: &ProductMessage| match p.product.as_option() {
        Some(s) => s.product_image.clone(),
        None => (p.catalog.as_option()).map_or(MessageField::none(), |c| c.catalog_image.clone()),
    };
    if let Some(p) = m.product_message.as_option() {
        top.image_message = goods(p);
    } else if let Some(i) = interactive(m) {
        match i.header.as_option()?.media.as_ref()? {
            Shown::ImageMessage(i) => top.image_message = MessageField::some((**i).clone()),
            Shown::VideoMessage(v) => top.video_message = MessageField::some((**v).clone()),
            Shown::DocumentMessage(d) => top.document_message = MessageField::some((**d).clone()),
            Shown::ProductMessage(p) => top.image_message = goods(p),
            _ => return None,
        }
    } else if let Some(h) = template(m) {
        match h.title.as_ref()? {
            Told::ImageMessage(i) => top.image_message = MessageField::some((**i).clone()),
            Told::VideoMessage(v) => top.video_message = MessageField::some((**v).clone()),
            Told::DocumentMessage(d) => top.document_message = MessageField::some((**d).clone()),
            _ => return None,
        }
    } else {
        match m.buttons_message.as_option()?.header.as_ref()? {
            Asked::ImageMessage(i) => top.image_message = MessageField::some((**i).clone()),
            Asked::VideoMessage(v) => top.video_message = MessageField::some((**v).clone()),
            Asked::DocumentMessage(d) => top.document_message = MessageField::some((**d).clone()),
            _ => return None,
        }
    }
    let there = |path: &Option<String>, key: &Option<Vec<u8>>| path.is_some() && key.is_some();
    let image = top.image_message.as_option();
    let video = top.video_message.as_option();
    let document = top.document_message.as_option();
    let loadable = image.is_some_and(|i| there(&i.direct_path, &i.media_key))
        || video.is_some_and(|v| there(&v.direct_path, &v.media_key))
        || document.is_some_and(|d| there(&d.direct_path, &d.media_key));
    loadable.then_some(top)
}

/// What a business tells about itself on its page. `id` is how its chat is stored.
pub fn profile(id: &str, p: BusinessProfile) -> Business {
    let tidy = |text: Option<String>| text.unwrap_or_default().trim().to_string();
    let kinds = p.categories.iter().map(|c| c.name.trim());
    let kinds: Vec<_> = kinds.filter(|k| !k.is_empty()).collect();
    let sites = p.website.iter().map(|s| s.trim()).filter(|s| !s.is_empty());
    let sites = sites.map(|s| match web(s) {
        true => s.to_string(),
        false => format!("https://{s}"),
    });
    let hours = p.business_hours.business_config.unwrap_or_default();
    let hours = hours.into_iter().filter_map(|h| {
        let day = match h.day_of_week {
            DayOfWeek::Monday => 0,
            DayOfWeek::Tuesday => 1,
            DayOfWeek::Wednesday => 2,
            DayOfWeek::Thursday => 3,
            DayOfWeek::Friday => 4,
            DayOfWeek::Saturday => 5,
            DayOfWeek::Sunday => 6,
            _ => return None,
        };
        let when = match h.mode {
            BusinessHourMode::Open24H => Open::Always,
            BusinessHourMode::AppointmentOnly => Open::Asked,
            BusinessHourMode::SpecificHours => Open::Between(h.open_time?, h.close_time?),
            _ => return None,
        };
        Some((day, when))
    });
    Business {
        kind: kinds.join(", "),
        about: p.description.trim().to_string(),
        address: tidy(p.address),
        email: tidy(p.email),
        sites: sites.take(5).collect(),
        hours: view::hours(&hours.collect::<Vec<_>>()),
        catalog: catalog(id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::wacore::iq::{business::BusinessProfileSpec, spec::IqSpec};
    use whatsapp_rust::wacore_binary::builder::NodeBuilder;

    const SHOP: &str = "6280012345678@s.whatsapp.net";

    fn picture(name: &str) -> wa::message::ImageMessage {
        let mut i = wa::message::ImageMessage::default();
        i.direct_path = Some(format!("/v/{name}"));
        i.media_key = Some(vec![7; 32]);
        i.mimetype = Some("image/jpeg".into());
        i
    }

    fn goods() -> ProductMessage {
        let mut s = wa::message::product_message::ProductSnapshot::default();
        s.title = Some("Kue lapis".into());
        s.product_id = Some("4494325000580545".into());
        s.currency_code = Some("IDR".into());
        s.price_amount1000 = Some(1_250_000_000);
        s.description = Some("Isi 20 potong".into());
        s.product_image = MessageField::some(picture("kue"));
        let mut p = ProductMessage::default();
        p.product = MessageField::some(s);
        p.business_owner_jid = Some(SHOP.into());
        p
    }

    #[test]
    fn goods_and_orders_are_told() {
        let mut m = wa::Message::default();
        m.product_message = MessageField::some(goods());
        let link = "https://wa.me/p/4494325000580545/6280012345678";
        assert_eq!(
            words(&m).unwrap(),
            format!("Produk: Kue lapis\nRp 1.250.000\nIsi 20 potong\n{link}")
        );
        let shown = file(&m).unwrap();
        assert_eq!(
            shown.image_message.as_option().unwrap().direct_path,
            Some("/v/kue".into())
        );

        let p = m.product_message.as_option_mut().unwrap();
        let s = p.product.as_option_mut().unwrap();
        s.sale_price_amount1000 = Some(999_500);
        s.product_image.as_option_mut().unwrap().media_key = None;
        // One that hides its number has no such link.
        p.business_owner_jid = Some("77@lid".into());
        assert_eq!(
            words(&m).unwrap(),
            "Produk: Kue lapis\nRp 999,50 (harga biasa Rp 1.250.000)\nIsi 20 potong"
        );
        assert!(file(&m).is_none(), "without a key it cannot be loaded");

        let mut c = wa::message::product_message::CatalogSnapshot::default();
        c.title = Some("Toko Kue".into());
        let mut p = ProductMessage::default();
        p.catalog = MessageField::some(c);
        p.business_owner_jid = Some(SHOP.into());
        let mut m = wa::Message::default();
        m.product_message = MessageField::some(p);
        assert_eq!(
            words(&m).unwrap(),
            "Katalog: Toko Kue\nhttps://wa.me/c/6280012345678"
        );

        let mut o = OrderMessage::default();
        o.order_title = Some("Toko Kue".into());
        o.item_count = Some(3);
        o.total_amount1000 = Some(75_000_000);
        o.total_currency_code = Some("IDR".into());
        o.message = Some("Tolong diantar".into());
        let mut m = wa::Message::default();
        m.order_message = MessageField::some(o);
        assert_eq!(
            words(&m).unwrap(),
            "Pesanan: Toko Kue\n3 barang\nTotal: Rp 75.000\nTolong diantar\nIsi pesanannya bisa dilihat di HP."
        );
    }

    #[test]
    fn buttons_are_told_with_where_they_lead() {
        use wa::message::interactive_message as im;
        let button = |name: &str, params: &str| {
            let mut b = im::native_flow_message::NativeFlowButton::default();
            b.name = Some(name.into());
            b.button_params_json = Some(params.into());
            b
        };
        let mut flow = NativeFlowMessage::default();
        flow.buttons = vec![
            button(
                "cta_url",
                r#"{"display_text":"Lacak","url":"https://example.com/1"}"#,
            ),
            button(
                "cta_url",
                r#"{"display_text":"Buka","url":"file:///C:/x.exe"}"#,
            ),
            button(
                "cta_copy",
                r#"{"display_text":"Salin kode","copy_code":"123-456"}"#,
            ),
            button(
                "single_select",
                r#"{"sections":[{"rows":[{"title":"Ambil","description":"di toko"},{"title":"Kirim"}]}]}"#,
            ),
            button("quick_reply", "not json"),
        ];
        let mut body = im::Body::default();
        body.text = Some("Paketmu dikirim".into());
        let mut head = im::Header::default();
        head.title = Some("Toko Kue".into());
        head.media = Some(header::Media::ImageMessage(Box::new(picture("paket"))));
        let mut i = InteractiveMessage::default();
        i.header = MessageField::some(head);
        i.body = MessageField::some(body);
        i.interactive_message = Some(im::InteractiveMessage::NativeFlowMessage(Box::new(flow)));
        let told = "Toko Kue\nPaketmu dikirim\n\nLacak: https://example.com/1\n• Buka\nSalin kode: 123-456\n• Ambil: di toko\n• Kirim\nUntuk memilih, buka di HP.";
        let mut m = wa::Message::default();
        m.interactive_message = MessageField::some(i.clone());
        assert_eq!(words(&m).unwrap(), told);
        assert!(file(&m).unwrap().image_message.is_set());

        // The same in a template, and as the card of a row of cards.
        let mut t = wa::message::TemplateMessage::default();
        t.format = Some(
            wa::message::template_message::Format::InteractiveMessageTemplate(Box::new(i.clone())),
        );
        let mut m = wa::Message::default();
        m.template_message = MessageField::some(t);
        assert_eq!(words(&m).unwrap(), told);
        let mut row = im::CarouselMessage::default();
        row.cards = vec![i.clone(), i];
        let mut i = InteractiveMessage::default();
        i.interactive_message = Some(im::InteractiveMessage::CarouselMessage(Box::new(row)));
        let mut m = wa::Message::default();
        m.interactive_message = MessageField::some(i);
        assert_eq!(words(&m).unwrap(), format!("{told}\n\n{told}"));
        assert!(file(&m).is_none());
    }

    #[test]
    fn older_kinds_and_answers_are_told() {
        use wa::hydrated_template_button as button;
        let mut url = button::HydratedURLButton::default();
        url.display_text = Some("Situs".into());
        url.url = Some("https://example.com".into());
        let mut b = wa::HydratedTemplateButton::default();
        b.hydrated_button = Some(button::HydratedButton::UrlButton(Box::new(url)));
        let mut h = HydratedFourRowTemplate::default();
        h.title = Some(hydrated_four_row_template::Title::HydratedTitleText(
            "Struk".into(),
        ));
        h.hydrated_content_text = Some("Lunas".into());
        h.hydrated_buttons = vec![b];
        let mut t = wa::message::TemplateMessage::default();
        t.hydrated_template = MessageField::some(h);
        let mut m = wa::Message::default();
        m.template_message = MessageField::some(t);
        assert_eq!(
            words(&m).unwrap(),
            "Struk\nLunas\n\nSitus: https://example.com"
        );

        let mut row = wa::message::list_message::Row::default();
        row.title = Some("Besok".into());
        let mut section = wa::message::list_message::Section::default();
        section.rows = vec![row];
        let mut l = ListMessage::default();
        l.description = Some("Kapan?".into());
        l.sections = vec![section];
        let mut m = wa::Message::default();
        m.list_message = MessageField::some(l);
        assert_eq!(
            words(&m).unwrap(),
            "Kapan?\n\n• Besok\nUntuk memilih, buka di HP."
        );

        let mut l = wa::message::ListResponseMessage::default();
        l.title = Some("Besok".into());
        let mut m = wa::Message::default();
        m.list_response_message = MessageField::some(l);
        assert_eq!(words(&m).unwrap(), "Besok");
        // Something empty stays a message that only the phone can show.
        let mut m = wa::Message::default();
        m.interactive_message = MessageField::some(InteractiveMessage::default());
        assert!(words(&m).is_none());
        assert!(words(&wa::Message::default()).is_none());
    }

    #[test]
    fn a_profile_is_read_as_whatsapp_sends_it() {
        let text = |tag: &'static str, text: &str| {
            NodeBuilder::new(tag)
                .string_content(text.to_string())
                .build()
        };
        let day = |day: &str, mode: &str| {
            NodeBuilder::new("business_hours_config")
                .attr("day_of_week", day)
                .attr("mode", mode)
        };
        let open = |name: &str| {
            day(name, "specific_hours")
                .attr("open_time", "480")
                .attr("close_time", "1020")
                .build()
        };
        let kind = NodeBuilder::new("category")
            .attr("id", "1")
            .string_content("Toko roti".to_string())
            .build();
        let mut hours: Vec<_> = ["mon", "tue", "wed", "thu", "fri"].map(open).into();
        hours.push(day("sat", "appointment_only").build());
        let profile_node = NodeBuilder::new("profile")
            .attr("jid", SHOP)
            .children([
                text("description", " Roti tiap pagi \n"),
                text("address", "Jl. Contoh 1"),
                text("email", "halo@example.com"),
                text("website", "example.com"),
                text("website", "https://example.com/toko"),
                NodeBuilder::new("categories").children([kind]).build(),
                NodeBuilder::new("business_hours")
                    .attr("timezone", "Asia/Jakarta")
                    .children(hours)
                    .build(),
            ])
            .build();
        let reply = NodeBuilder::new("iq")
            .children([NodeBuilder::new("business_profile")
                .children([profile_node])
                .build()])
            .build();
        let spec = BusinessProfileSpec::new(&SHOP.parse().unwrap());
        let read = spec.parse_response(&reply.as_node_ref()).unwrap().unwrap();
        let b = profile(SHOP, read);
        assert_eq!(
            (b.kind.as_str(), b.about.as_str()),
            ("Toko roti", "Roti tiap pagi")
        );
        assert_eq!(b.sites, ["https://example.com", "https://example.com/toko"]);
        assert_eq!(b.catalog, "https://wa.me/c/6280012345678");
        assert_eq!(
            b.hours,
            "Senin–Jumat: 08.00–17.00\nSabtu: Dengan janji\nMinggu: Libur"
        );
        assert_eq!(catalog("77@lid"), "");
    }
}
