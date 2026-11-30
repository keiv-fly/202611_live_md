import { api, HttpError } from './dom';
export interface Span {
  text: string;
  start: number;
  end: number;
  style: string;
}
export interface Block {
  kind: string;
  text: string;
  start: number;
  end: number;
  level: number;
  classes: string[];
  lang: string;
  spans: Span[];
}
export interface Parsed {
  blocks: Block[];
  columns: { heading: number; blocks: number[] }[];
}
export interface Anchor {
  start: number;
  end: number;
  quote: string;
  baseBlob: string;
}
export interface Message {
  id: string;
  author: string;
  timestamp: string;
  body: string;
}
export interface Thread {
  anchor: Anchor;
  resolved: boolean;
  messages: Message[];
}
export interface Sidecar {
  version: number;
  documentId: string;
  threads: Record<string, Thread>;
}
interface Rust {
  default(): Promise<unknown>;
  analyze(s: string, classes: string): string;
  create_anchor(s: string, start: number, end: number): string;
  recover_anchor(s: string, a: string, base?: string): string;
  raw_utf16_to_byte(s: string, n: number): number;
  byte_to_raw_utf16(s: string, n: number): number;
  normalize_sidecar(s: string): string;
}
const moduleUrl = '/wasm/live_document.js';
export let rust: Rust;
export async function loadRust() {
  rust = await import(/* @vite-ignore */ moduleUrl);
  await rust.default();
}
export function parse(s: string, classes: string[]): Parsed {
  return JSON.parse(rust.analyze(s, JSON.stringify(classes)));
}
export function anchor(s: string, start: number, end: number): Anchor {
  return JSON.parse(
    rust.create_anchor(s, rust.raw_utf16_to_byte(s, start), rust.raw_utf16_to_byte(s, end)),
  );
}
export function recover(
  s: string,
  a: Anchor,
  base?: string,
): { status: string; ranges: { start: number; end: number }[] } {
  return JSON.parse(rust.recover_anchor(s, JSON.stringify(a), base));
}
export function sibling(path: string) {
  return path.replace(/\.(md|markdown)$/i, '') + '.comments.json';
}
export async function readThreads(
  path: string,
): Promise<{ previous: string | null; sidecar: Sidecar }> {
  try {
    const { text } = await api<{ text: string }>('file?path=' + encodeURIComponent(sibling(path)));
    return { previous: text, sidecar: JSON.parse(text) };
  } catch (e) {
    if (!(e instanceof HttpError) || e.status !== 404) throw e;
    return {
      previous: null,
      sidecar: { version: 1, documentId: crypto.randomUUID(), threads: {} },
    };
  }
}
export async function changeThreads(path: string, change: (value: Sidecar) => void) {
  for (let attempt = 0; attempt < 3; attempt++) {
    const { sidecar, previous } = await readThreads(path);
    change(sidecar);
    const text = rust.normalize_sidecar(JSON.stringify(sidecar));
    try {
      await api('file', { path: sibling(path), previous, text }, 'PUT');
      return;
    } catch (e) {
      if (!(e instanceof HttpError) || e.status !== 409 || attempt === 2) throw e;
    }
  }
}
