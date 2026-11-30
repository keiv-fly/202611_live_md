use super::*;
use sha1::{Digest, Sha1};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    pub base_blob: String,
    pub start: usize,
    pub end: usize,
    pub quote: String,
    pub plain: String,
    pub prefix: String,
    pub suffix: String,
    pub headings: Vec<String>,
    pub block_kind: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passage {
    pub start: usize,
    pub end: usize,
}
#[derive(Debug, Serialize)]
pub struct Recovery {
    pub status: String,
    pub ranges: Vec<Passage>,
}

pub fn blob_id(source: &str) -> String {
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", source.len()));
    hash.update(source.as_bytes());
    format!("{:x}", hash.finalize())
}
fn structure(blocks: &[Block], pos: usize) -> (Vec<String>, String) {
    let mut headings: Vec<(u8, String)> = vec![];
    let mut kind = String::new();
    for b in blocks.iter().take_while(|b| b.start <= pos) {
        if b.level > 0 {
            while headings.last().is_some_and(|(level, _)| *level >= b.level) {
                headings.pop();
            }
            headings.push((
                b.level,
                b.id.as_ref()
                    .map(|id| format!("#{id}"))
                    .unwrap_or_else(|| b.text.clone()),
            ));
        }
        if b.end > pos {
            kind = b.kind.clone()
        }
    }
    (headings.into_iter().map(|(_, h)| h).collect(), kind)
}

// Keep a source range for every byte in the plain-text projection. Parsed
// entities can represent multiple source bytes and emphasis delimiters disappear.
fn projection(source: &str, blocks: &[Block]) -> (String, Vec<Passage>) {
    let mut plain = String::new();
    let mut map = vec![];
    for b in blocks {
        for span in &b.spans {
            let literal = source.get(span.start..span.end) == Some(span.text.as_str());
            for (i, c) in span.text.char_indices() {
                let r = if literal {
                    Passage {
                        start: span.start + i,
                        end: span.start + i + c.len_utf8(),
                    }
                } else {
                    Passage {
                        start: span.start,
                        end: span.end,
                    }
                };
                map.extend(std::iter::repeat_n(r, c.len_utf8()));
            }
            plain.push_str(&span.text);
        }
        plain.push('\n');
        map.push(Passage {
            start: b.end,
            end: b.end,
        });
    }
    (plain, map)
}

pub fn make_anchor(source: &str, start: usize, end: usize) -> Result<Anchor, String> {
    let quote = source
        .get(start..end)
        .filter(|q| !q.is_empty())
        .ok_or("Select a nonempty UTF-8 passage")?;
    let blocks = analyze_document(source, &[]).blocks;
    let (headings, block_kind) = structure(&blocks, start);
    let (projection, map) = projection(source, &blocks);
    let from = map.partition_point(|p| p.end <= start);
    let to = map.partition_point(|p| p.start < end);
    let plain = projection
        .get(from..to)
        .unwrap_or(quote)
        .trim_end_matches('\n')
        .to_owned();
    let prefix_start = source[..start]
        .char_indices()
        .rev()
        .nth(63)
        .map_or(0, |(i, _)| i);
    Ok(Anchor {
        base_blob: blob_id(source),
        start,
        end,
        quote: quote.into(),
        plain,
        prefix: source[prefix_start..start].into(),
        suffix: source[end..].chars().take(64).collect(),
        headings,
        block_kind,
    })
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn create_anchor(source: &str, start: usize, end: usize) -> Result<String, String> {
    serde_json::to_string(&make_anchor(source, start, end)?).map_err(|e| e.to_string())
}
fn attached(p: Passage) -> Recovery {
    Recovery {
        status: "attached".into(),
        ranges: vec![p],
    }
}
fn missing(candidates: Vec<Passage>) -> Recovery {
    Recovery {
        status: if candidates.is_empty() {
            "detached"
        } else {
            "ambiguous"
        }
        .into(),
        ranges: candidates,
    }
}
fn common<I: Iterator<Item = char>, J: Iterator<Item = char>>(a: I, b: J) -> usize {
    a.zip(b).take_while(|(x, y)| x == y).count()
}

pub fn recover(source: &str, a: &Anchor, base: Option<&str>) -> Recovery {
    if a.quote.is_empty() {
        return missing(vec![]);
    }
    if blob_id(source) == a.base_blob && source.get(a.start..a.end) == Some(&a.quote) {
        return attached(Passage {
            start: a.start,
            end: a.end,
        });
    }
    let base =
        base.filter(|s| blob_id(s) == a.base_blob && s.get(a.start..a.end) == Some(&a.quote));
    let blocks = analyze_document(source, &[]).blocks;
    let mut candidates: Vec<Passage> = source
        .match_indices(&a.quote)
        .map(|(i, q)| Passage {
            start: i,
            end: i + q.len(),
        })
        .collect();
    if !a.plain.is_empty() {
        let (plain, map) = projection(source, &blocks);
        for (i, q) in plain.match_indices(&a.plain) {
            candidates.push(Passage {
                start: map[i].start,
                end: map[i + q.len() - 1].end,
            });
        }
    }
    candidates.sort_by_key(|p| (p.start, p.end));
    candidates.dedup();
    // A unique match in the new document may still belong to another copy
    // in the original. Require corroboration when the base contained repeats.
    let repeated_base = base.is_some_and(|old| old.match_indices(&a.quote).nth(1).is_some());
    let mut ranked: Vec<_> = candidates
        .iter()
        .map(|p| {
            let (heads, kind) = structure(&blocks, p.start);
            let left = common(a.prefix.chars().rev(), source[..p.start].chars().rev());
            let right = common(a.suffix.chars(), source[p.end..].chars());
            let same = !heads.is_empty() && heads == a.headings;
            let available_context = a.prefix.chars().count() + a.suffix.chars().count();
            let all_context_matches = left + right > 0 && left + right == available_context;
            let entire_original = base.is_some_and(|old| old == a.quote);
            let evidence =
                same || left >= 6 || right >= 6 || all_context_matches || entire_original;
            (
                usize::from(same) * 64 + left + right + usize::from(kind == a.block_kind),
                evidence,
                p,
            )
        })
        .collect();
    ranked.sort_by_key(|(score, _, _)| std::cmp::Reverse(*score));
    if let Some((score, evidence, p)) = ranked.first() {
        if *evidence && ranked.get(1).is_none_or(|(next, _, _)| score - next >= 8) {
            // If an exact occurrence already existed at a different location in
            // the base, identical surrounding text cannot identify the author’s selection.
            if !repeated_base
                || base.is_some_and(|old| {
                    let old_blocks = analyze_document(old, &[]).blocks;
                    old.match_indices(&a.quote)
                        .filter(|(i, _)| *i != a.start)
                        .all(|(i, _)| {
                            let other_head = structure(&old_blocks, i).0;
                            let current_head = structure(&blocks, p.start).0;
                            other_head != current_head
                                || (common(old[..i].chars().rev(), source[..p.start].chars().rev())
                                    < common(
                                        a.prefix.chars().rev(),
                                        source[..p.start].chars().rev(),
                                    )
                                    && common(
                                        old[i + a.quote.len()..].chars(),
                                        source[p.end..].chars(),
                                    ) < common(a.suffix.chars(), source[p.end..].chars()))
                        })
                })
            {
                return attached((*p).clone());
            }
        }
    }
    if !candidates.is_empty() {
        return missing(candidates);
    }
    // Diff small documents by character. Only transport a rewritten range
    // when equal runs preserve characters on both sides of both boundaries.
    if let Some(old) = base.filter(|old| old.len() + source.len() <= 65536) {
        let old_offsets: Vec<usize> = old
            .char_indices()
            .map(|(i, _)| i)
            .chain([old.len()])
            .collect();
        let new_offsets: Vec<usize> = source
            .char_indices()
            .map(|(i, _)| i)
            .chain([source.len()])
            .collect();
        let diff = similar::TextDiff::configure()
            .algorithm(similar::Algorithm::Patience)
            .diff_chars(old, source);
        let map_boundary = |byte: usize| {
            let i = old_offsets.binary_search(&byte).ok()?;
            diff.ops()
                .iter()
                .filter(|op| op.tag() == similar::DiffTag::Equal)
                .find_map(|op| {
                    let range = op.old_range();
                    let left = range.start == 0 && i == 0 || i >= range.start + 3;
                    let right =
                        range.end == old_offsets.len() - 1 && i == range.end || i + 3 <= range.end;
                    (left && right && range.start <= i && i <= range.end)
                        .then(|| new_offsets[op.new_range().start + (i - range.start)])
                })
        };
        if let (Some(start), Some(end)) = (map_boundary(a.start), map_boundary(a.end)) {
            if start < end && end - start <= a.quote.len().saturating_mul(4).saturating_add(32) {
                return attached(Passage { start, end });
            }
        }
    }
    // In-block rewrites: require two surviving pieces of context, ordered
    // around a nonempty replacement. Reject implausibly distant boundaries.
    let before: String = a
        .prefix
        .chars()
        .rev()
        .take(24)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let after: String = a.suffix.chars().take(24).collect();
    if before.trim().chars().count() >= 3 && after.trim().chars().count() >= 3 {
        for (i, _) in source.match_indices(&before) {
            let start = i + before.len();
            if let Some(len) = source[start..].find(&after) {
                let end = start + len;
                if len <= a.quote.len().saturating_mul(4).saturating_add(32)
                    && !source[start..end].trim().is_empty()
                {
                    candidates.push(Passage { start, end })
                }
            }
        }
    }
    if candidates.len() == 1 {
        return attached(candidates.remove(0));
    }
    missing(candidates)
}

pub fn repair_sidecar(
    sidecar: &mut Sidecar,
    source: &str,
    mut lookup: impl FnMut(&str) -> Option<String>,
) -> bool {
    let current = blob_id(source);
    let mut changed = false;
    for thread in sidecar.threads.values_mut() {
        if thread.anchor.base_blob == current {
            continue;
        }
        let result = recover(
            source,
            &thread.anchor,
            lookup(&thread.anchor.base_blob).as_deref(),
        );
        if result.status == "attached" {
            let p = &result.ranges[0];
            if let Ok(repaired) = make_anchor(source, p.start, p.end) {
                thread.anchor = repaired;
                changed = true
            }
        }
    }
    changed
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn recover_anchor(source: &str, json: &str, base: Option<String>) -> Result<String, String> {
    let a = serde_json::from_str(json).map_err(|e| e.to_string())?;
    serde_json::to_string(&recover(source, &a, base.as_deref())).map_err(|e| e.to_string())
}
