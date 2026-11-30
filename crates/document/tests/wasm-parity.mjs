// After building WASM: cargo run -q -p live-document --example parity_fixture | node crates/document/tests/wasm-parity.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import init, * as doc from '../../../web/public/wasm/live_document.js';
const fixture = JSON.parse(readFileSync(0, 'utf8'));
await init({ module_or_path: readFileSync(new URL('../../../web/public/wasm/live_document_bg.wasm', import.meta.url)) });
const { source, classes, updated, anchor, sidecar, start, end } = fixture;
assert.equal(doc.analyze(source, classes), fixture.parsed);
assert.equal(doc.create_anchor(source, start, end), anchor);
assert.equal(doc.recover_anchor(updated, anchor, source), fixture.recovery);
assert.equal(doc.normalize_sidecar(sidecar), fixture.serialized);
assert.equal(doc.byte_to_editor(source, start), fixture.editor);
assert.equal(doc.editor_to_byte(source, fixture.editor), start);
console.log('Native and WebAssembly document results match');
