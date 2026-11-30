use live_document::*;

#[test]
fn nested_columns_have_unique_ownership() {
    let md = "# Journey\n## A {.stage}\na\n### A1 {.stage}\na1\n### A2\na2\n## Notes\nn\n";
    let doc = analyze_document(md, &["stage".into()]);
    let body = |i: usize| {
        doc.columns[i]
            .blocks
            .iter()
            .map(|j| doc.blocks[*j].text.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(body(0), ["a", "A2", "a2"]);
    assert_eq!(body(1), ["a1"]);
}
#[test]
fn editor_offsets() {
    let s = "🚦\r\né";
    for (offset, byte) in [(0, 0), (2, 4), (3, 6), (4, 8)] {
        assert_eq!(editor_to_byte(s, offset), byte);
        assert_eq!(byte_to_editor(s, byte), offset);
    }
}
#[test]
fn moved_formatted_and_rewritten() {
    let old = "## Rules\n\nThe group approves refunds from Tuesday.\n";
    let start = old.find("approves").unwrap();
    let a = make_anchor(old, start, start + 16).unwrap();
    for (insert, expected) in [
        ("approves refunds", "approves refunds"),
        ("approves **refunds**", "approves **refunds"),
        ("approves all refunds", "approves all refunds"),
    ] {
        let current = format!(
            "## Other\n\nIntro.\n\n{}",
            old.replace("approves refunds", insert)
        );
        let r = recover(&current, &a, Some(old));
        assert_eq!(r.status, "attached");
        assert_eq!(&current[r.ranges[0].start..r.ranges[0].end], expected);
    }
}
#[test]
fn surviving_duplicate_does_not_steal_deleted_anchor() {
    let old = "## Alpha\n\nNeed review.\n\n## Beta\n\nNeed review.\n";
    let start = old.find("Need").unwrap();
    let a = make_anchor(old, start, start + 12).unwrap();
    assert_ne!(
        recover("## Beta\n\nNeed review.\n", &a, Some(old)).status,
        "attached"
    );
}
#[test]
fn no_base_and_deleted() {
    let old = "## Rules\nThe group approves refunds from Tuesday.";
    let start = old.find("approves").unwrap();
    let a = make_anchor(old, start, start + 16).unwrap();
    assert_eq!(
        recover(&format!("New intro\n{old}"), &a, None).status,
        "attached"
    );
    assert_eq!(recover("Other material.", &a, None).status, "detached");
}

#[test]
fn yjs_preserves_both_crlf_code_units() {
    let s = "🌱\r\né";
    for (pos, byte) in [(0, 0), (2, 4), (3, 5), (4, 6), (5, 8)] {
        assert_eq!(raw_utf16_to_byte(s, pos), byte);
        assert_eq!(byte_to_raw_utf16(s, byte), pos);
    }
}

#[test]
fn equally_supported_relocations_stay_ambiguous() {
    let padding = "shared context ".repeat(8);
    let section = format!("## Policy\n{padding}refund review{padding}\n");
    let anchor_start = section.find("refund review").unwrap();
    let anchor = make_anchor(&section, anchor_start, anchor_start + 13).unwrap();
    let result = recover(&format!("{section}\n{section}"), &anchor, Some(&section));
    assert_eq!(result.status, "ambiguous");
    assert_eq!(result.ranges.len(), 2);
}

#[test]
fn serialized_repair_reopens_with_no_base_blob() {
    let old = "# Policy\nRefunds require a review.\n";
    let current = format!("Intro\n\n{old}");
    let start = old.find("review").unwrap();
    let thread = Thread {
        anchor: make_anchor(old, start, start + 6).unwrap(),
        resolved: false,
        messages: vec![],
    };
    let mut side = Sidecar {
        version: 1,
        document_id: "doc".into(),
        threads: [("thread".into(), thread)].into(),
    };
    assert!(repair_sidecar(&mut side, &current, |_| Some(
        old.to_owned()
    )));
    let serialized = serialize_sidecar(&side).unwrap();
    let restored: Sidecar = serde_json::from_str(&serialized).unwrap();
    let anchor = &restored.threads["thread"].anchor;
    assert_eq!(anchor.base_blob, blob_id(&current));
    assert_eq!(
        recover(&current, anchor, None).ranges,
        vec![Passage {
            start: start + 7,
            end: start + 13
        }]
    );
    assert_eq!(normalize_sidecar(&serialized).unwrap(), serialized);
}

#[test]
fn standalone_passage_survives_an_inserted_introduction() {
    let old = "Whole document";
    let current = format!("Introduction.\n\n{old}");
    let anchor = make_anchor(old, 0, old.len()).unwrap();
    let result = recover(&current, &anchor, Some(old));
    assert_eq!(result.status, "attached");
    assert_eq!(&current[result.ranges[0].start..result.ranges[0].end], old);
}
