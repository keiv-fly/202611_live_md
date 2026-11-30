//! Emit native results for the Node/WebAssembly parity test.
use live_document::*;
use serde_json::json;

fn main() {
    let source =
        "## Start {.stage}\r\n\r\n🚦 Begin **here**.\r\n\r\n## End {.stage}\r\nBegin here.\r\n";
    let classes = r#"["stage"]"#;
    let start = source.find("Begin").unwrap();
    let end = start + "Begin **here**".len();
    let anchor = create_anchor(source, start, end).unwrap();
    let updated = format!("An introduction.\r\n\r\n{source}");
    let sidecar=json!({"version":1,"documentId":"d","threads":{"t":{"anchor":serde_json::from_str::<serde_json::Value>(&anchor).unwrap(),"resolved":false,"messages":[]}}}).to_string();
    println!(
        "{}",
        json!({
           "source":source,"classes":classes,"updated":updated,"sidecar":sidecar,"start":start,"end":end,
           "parsed":analyze(source,classes).unwrap(),"anchor":anchor,
           "recovery":recover_anchor(&updated,&anchor,Some(source.into())).unwrap(),
           "serialized":normalize_sidecar(&sidecar).unwrap(),"editor":byte_to_editor(source,start)
        })
    );
}
