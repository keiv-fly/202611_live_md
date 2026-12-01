import * as Y from 'yjs';
import { api, ask, button, el, icon, report } from './dom';
import {
  anchor,
  changeThreads,
  readThreads,
  recover,
  rust,
  type Anchor,
  type Thread,
} from './model';
import { Session } from './editor';
type Relative = { start: Y.RelativePosition; end: Y.RelativePosition; fingerprint: string };
const live = new WeakMap<Session, Map<string, Relative>>();
function positions(s: Session) {
  let map = live.get(s);
  if (!map) {
    map = new Map();
    live.set(s, map);
  }
  return map;
}
function bind(s: Session, key: string, a: Anchor, start: number, end: number) {
  positions(s).set(key, {
    fingerprint: JSON.stringify(a),
    start: Y.createRelativePositionFromTypeIndex(s.text, start),
    end: Y.createRelativePositionFromTypeIndex(s.text, end, -1),
  });
}
export async function comments(container: HTMLElement, s: Session) {
  let serial = 0;
  const refresh = async () => {
    const turn = ++serial;
    const { sidecar } = await readThreads(s.path);
    if (turn !== serial || !container.isConnected) return;
    const list = el('div', 'threadlist');
    const add = button(
      'New comment',
      async () => {
        const r = s.currentSelection();
        if (r.from === r.to) throw Error('Select a passage in the document first.');
        const start = Y.createRelativePositionFromTypeIndex(s.text, r.from),
          end = Y.createRelativePositionFromTypeIndex(s.text, r.to, -1);
        const body = await ask('New comment', 'Comment', '', true);
        if (!body) return;
        const a = Y.createAbsolutePositionFromRelativePosition(start, s.doc),
          b = Y.createAbsolutePositionFromRelativePosition(end, s.doc);
        if (!a || !b || a.index >= b.index) throw Error('The selected passage was removed.');
        const key = crypto.randomUUID(),
          updated = anchor(s.value, a.index, b.index);
        await changeThreads(s.path, (doc) => {
          doc.threads[key] = { anchor: updated, resolved: false, messages: [message(body)] };
        });
        bind(s, key, updated, a.index, b.index);
        await refresh();
      },
      'primary',
    );
    add.prepend(icon('comment-add'));
    container.replaceChildren(add, list);
    const message = (body: string) => ({
      id: crypto.randomUUID(),
      author: s.email,
      timestamp: new Date().toISOString(),
      body,
    });
    async function update(id: string, apply: (thread: Thread) => void) {
      await changeThreads(s.path, (doc) => {
        const thread = doc.threads[id];
        if (!thread) throw Error('Thread removed');
        apply(thread);
      });
      await refresh();
    }
    const entries = Object.entries(sidecar.threads);
    if (!entries.length) list.append(el('p', 'empty', 'Select a passage to start a discussion.'));
    const bases = new Map<string, string | undefined>();
    for (const [id, thread] of entries) {
      const saved = thread.anchor;
      const rel = positions(s).get(id);
      let start: number | undefined, end: number | undefined;
      if (rel?.fingerprint === JSON.stringify(saved)) {
        start = Y.createAbsolutePositionFromRelativePosition(rel.start, s.doc)?.index;
        end = Y.createAbsolutePositionFromRelativePosition(rel.end, s.doc)?.index;
      }
      if (start === undefined || end === undefined || end <= start) {
        start = end = undefined;
        if (!bases.has(saved.baseBlob)) {
          let base: string | undefined;
          try {
            base = (await api<{ text: string }>('blob?id=' + encodeURIComponent(saved.baseBlob)))
              .text;
          } catch {}
          bases.set(saved.baseBlob, base);
        }
        const match = recover(s.value, saved, bases.get(saved.baseBlob));
        if (match.status === 'attached' && match.ranges.length === 1) {
          start = rust.byte_to_raw_utf16(s.value, match.ranges[0].start);
          end = rust.byte_to_raw_utf16(s.value, match.ranges[0].end);
          bind(s, id, saved, start, end);
        }
      }
      if (turn !== serial || !container.isConnected) return;
      const card = el('article', 'thread');
      card.append(
        el(
          'small',
          'sectionlabel',
          thread.resolved ? 'Resolved' : start === undefined ? 'Detached' : 'Open discussion',
        ),
      );
      const quote = button(
        saved.quote,
        () => {
          const pair = positions(s).get(id);
          if (pair) {
            const a = Y.createAbsolutePositionFromRelativePosition(pair.start, s.doc),
              b = Y.createAbsolutePositionFromRelativePosition(pair.end, s.doc);
            if (a && b) s.jump(a.index, b.index);
          }
        },
        'quotebtn',
      );
      card.append(quote);
      for (const msg of thread.messages) {
        card.append(el('strong', 'author', msg.author), el('p', '', msg.body));
      }
      const acts = el('div', 'actions');
      acts.append(
        button(
          'Reply',
          async () => {
            const body = await ask('Reply', 'Message', '', true);
            if (body) await update(id, (t) => t.messages.push(message(body)));
          },
          'quiet',
        ),
        button(
          thread.resolved ? 'Reopen' : 'Resolve',
          () =>
            update(id, (t) => {
              t.resolved = !t.resolved;
            }),
          'quiet',
        ),
        button(
          'Reattach',
          async () => {
            const r = s.currentSelection();
            if (r.from >= r.to) throw Error('Select the new passage first.');
            const a = anchor(s.value, r.from, r.to);
            await update(id, (t) => {
              t.anchor = a;
            });
          },
          'quiet',
        ),
      );
      if (
        start !== undefined &&
        end !== undefined &&
        (saved.start !== rust.raw_utf16_to_byte(s.value, start) ||
          saved.quote !== s.value.slice(start, end) ||
          saved.baseBlob !== anchor(s.value, start, end).baseBlob)
      ) {
        acts.append(
          button(
            'Save recovered anchor',
            async () => {
              const rel = positions(s).get(id)!;
              const a = Y.createAbsolutePositionFromRelativePosition(rel.start, s.doc),
                b = Y.createAbsolutePositionFromRelativePosition(rel.end, s.doc);
              if (!a || !b || b.index <= a.index) throw Error('Select a passage to reattach.');
              const fixed = anchor(s.value, a.index, b.index);
              await update(id, (t) => {
                t.anchor = fixed;
              });
            },
            'quiet',
          ),
        );
      }
      card.append(acts);
      list.append(card);
    }
  };
  await refresh();
  const timer = window.setInterval(() => {
    if (!container.isConnected) {
      clearInterval(timer);
      return;
    }
    void refresh().catch(report);
  }, 6000);
}
