//! What AI agents write. Their answers are not plain text but a list of pieces.
//! Everything comes from strangers, so links are always shown in full.
use serde_json::Value;
use whatsapp_rust::waproto::whatsapp as wa;

fn piece(part: &wa::AIRichResponseSubMessage) -> Vec<String> {
    let mut lines: Vec<String> = part.message_text.iter().cloned().collect();
    if let Some(code) = part.code_metadata.as_option() {
        let blocks = code.code_blocks.iter();
        lines.push(blocks.filter_map(|b| b.code_content.as_deref()).collect());
    }
    if let Some(table) = part.table_metadata.as_option() {
        lines.extend(table.title.clone());
        lines.extend(table.rows.iter().map(|row| row.items.join(" | ")));
    }
    if let Some(latex) = part.latex_metadata.as_option() {
        lines.extend(latex.text.clone());
    }
    if let Some(image) = part.image_metadata.as_option() {
        lines.extend(image.image_text.clone());
        lines.extend(image.tap_link_url.clone());
    }
    if let Some(map) = part.map_metadata.as_option() {
        for place in &map.annotations {
            lines.extend(place.title.clone());
            lines.extend(place.body.clone());
        }
    }
    lines
}

/// Newer answers hold only JSON, whose layout is not published: every `text` in it is
/// taken, and the pieces of a block of code are put back together.
fn gather(value: &Value, lines: &mut Vec<String>) {
    match value {
        Value::Array(all) => all.iter().for_each(|v| gather(v, lines)),
        Value::Object(fields) => {
            for (name, v) in fields {
                match (name.as_str(), v) {
                    ("text", Value::String(text)) => lines.push(text.clone()),
                    ("code_blocks", Value::Array(blocks)) => {
                        let parts = blocks.iter().filter_map(|b| b["content"].as_str());
                        lines.push(parts.collect());
                    }
                    _ => gather(v, lines),
                }
            }
        }
        _ => {}
    }
}

fn join(mut lines: Vec<String>) -> String {
    lines.retain(|l| !l.trim().is_empty());
    lines.join("\n")
}

/// The answer as text; `None` if there is nothing in it that can be read.
pub fn words(answer: &wa::AIRichResponseMessage) -> Option<String> {
    let mut text = join(answer.submessages.iter().flat_map(piece).collect());
    if text.is_empty() {
        let data = answer
            .unified_response
            .as_option()
            .and_then(|u| u.data.as_deref());
        if let Some(json) = data.and_then(|d| serde_json::from_slice(d).ok()) {
            let mut lines = vec![];
            gather(&json, &mut lines);
            text = join(lines);
        }
    }
    (!text.is_empty()).then_some(text)
}
