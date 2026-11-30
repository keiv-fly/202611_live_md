//! Source positions are half-open UTF-8 byte ranges. Browser editor positions
//! count UTF-16 code units and treat CRLF as one newline.
mod anchors;
pub use anchors::*;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};
use serde::{Deserialize, Serialize};
use std::ops::Range;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

#[derive(Debug, Clone, Serialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub style: String,
}

#[derive(Default, Debug, Serialize)]
pub struct Block {
    pub kind: String,
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub level: u8,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub lang: String,
    pub spans: Vec<Span>,
}
#[derive(Debug, Serialize)]
pub struct Column {
    pub heading: usize,
    pub blocks: Vec<usize>,
}
#[derive(Debug, Serialize)]
pub struct Document {
    pub blocks: Vec<Block>,
    pub columns: Vec<Column>,
}

fn block(tag: &Tag<'_>, range: Range<usize>) -> Block {
    let mut b = Block {
        start: range.start,
        end: range.end,
        ..Default::default()
    };
    b.kind = match tag {
        Tag::Heading {
            level, id, classes, ..
        } => {
            b.level = *level as u8;
            b.id = id.as_ref().map(ToString::to_string);
            b.classes = classes.iter().map(ToString::to_string).collect();
            "heading"
        }
        Tag::CodeBlock(code) => {
            if let CodeBlockKind::Fenced(info) = code {
                b.lang = info.split_whitespace().next().unwrap_or("").into();
            }
            "code"
        }
        Tag::BlockQuote(_) => "quote",
        Tag::List(_) => "list",
        Tag::Table(_) => "table",
        Tag::HtmlBlock => "html",
        _ => "paragraph",
    }
    .into();
    b
}

pub fn analyze_document(source: &str, classes: &[String]) -> Document {
    let options = Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH;
    let mut blocks = Vec::new();
    let mut styles = Vec::new();
    for (event, r) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(t) => {
                if styles.is_empty() {
                    blocks.push(block(&t, r));
                }
                styles.push(match t {
                    Tag::Strong => "bold",
                    Tag::Emphasis => "italic",
                    Tag::Link { .. } => "link",
                    _ => "",
                });
            }
            Event::End(_) => {
                styles.pop();
            }
            Event::Rule if styles.is_empty() => blocks.push(Block {
                kind: "rule".into(),
                start: r.start,
                end: r.end,
                ..Default::default()
            }),
            e => {
                let Some(b) = blocks.last_mut() else { continue };
                let style = styles
                    .iter()
                    .rev()
                    .find(|s| !s.is_empty())
                    .copied()
                    .unwrap_or("plain");
                let (txt, style) = match e {
                    Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => {
                        (t.to_string(), style)
                    }
                    Event::Code(t) => (t.to_string(), "code"),
                    Event::SoftBreak | Event::HardBreak => ("\n".into(), "plain"),
                    Event::TaskListMarker(v) => (if v { "☑" } else { "☐" }.into(), "plain"),
                    _ => continue,
                };
                let mut start = r.start;
                let mut end = r.end;
                if let Some(offset) = source[r.clone()].find(&txt) {
                    start += offset;
                    end = start + txt.len();
                }
                b.text.push_str(&txt);
                b.spans.push(Span {
                    text: txt,
                    style: style.into(),
                    start,
                    end,
                });
            }
        }
    }
    let mut columns: Vec<Column> = vec![];
    let mut active: Vec<(u8, usize)> = vec![];
    for (i, b) in blocks.iter().enumerate() {
        if b.level > 0 {
            while active.last().is_some_and(|(level, _)| *level >= b.level) {
                active.pop();
            }
            if b.classes.iter().any(|c| classes.contains(c)) {
                active.push((b.level, columns.len()));
                columns.push(Column {
                    heading: i,
                    blocks: vec![],
                });
                continue;
            }
        }
        if let Some((_, col)) = active.last() {
            columns[*col].blocks.push(i);
        }
    }
    Document { blocks, columns }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn analyze(source: &str, classes_json: &str) -> Result<String, String> {
    let classes = serde_json::from_str::<Vec<String>>(classes_json).map_err(|e| e.to_string())?;
    serde_json::to_string(&analyze_document(source, &classes)).map_err(|e| e.to_string())
}

fn positions(s: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut skip = false;
    let mut pos = 0;
    s.char_indices().filter_map(move |(i, c)| {
        if skip && c == '\n' {
            skip = false;
            return None;
        }
        skip = c == '\r';
        let old = pos;
        pos += c.len_utf16();
        Some((i, old))
    })
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn editor_to_byte(source: &str, pos: usize) -> usize {
    positions(source)
        .find(|(_, p)| *p >= pos)
        .map_or(source.len(), |(b, _)| b)
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn byte_to_editor(source: &str, byte: usize) -> usize {
    positions(source).find(|(b, _)| *b >= byte).map_or_else(
        || source.encode_utf16().count() - source.matches("\r\n").count(),
        |(_, p)| p,
    )
}

/// Yjs offsets are measured in the original text, including both CRLF units.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn raw_utf16_to_byte(source: &str, pos: usize) -> usize {
    let mut units = 0;
    for (byte, ch) in source.char_indices() {
        if units >= pos {
            return byte;
        }
        units += ch.len_utf16();
    }
    source.len()
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn byte_to_raw_utf16(source: &str, byte: usize) -> usize {
    source
        .char_indices()
        .take_while(|(i, _)| *i < byte)
        .map(|(_, ch)| ch.len_utf16())
        .sum()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sidecar {
    pub version: u32,
    pub document_id: String,
    pub threads: std::collections::BTreeMap<String, Thread>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Thread {
    pub anchor: Anchor,
    pub resolved: bool,
    pub messages: Vec<Message>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub author: String,
    pub timestamp: String,
    pub body: String,
}
pub fn serialize_sidecar(s: &Sidecar) -> Result<String, String> {
    if s.version != 1 {
        return Err("Unsupported comment sidecar version".into());
    }
    serde_json::to_string_pretty(s)
        .map(|s| s + "\n")
        .map_err(|e| e.to_string())
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn normalize_sidecar(json: &str) -> Result<String, String> {
    serialize_sidecar(&serde_json::from_str(json).map_err(|e| e.to_string())?)
}
