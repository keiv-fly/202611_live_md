import * as Y from 'yjs';
import { WebsocketProvider } from 'y-websocket';
import { EditorView, keymap } from '@codemirror/view';
import { Compartment, EditorState, Prec, type StateCommand } from '@codemirror/state';
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language';
import { tags } from '@lezer/highlight';
import { isDark } from './theme';
import { search } from '@codemirror/search';
import { basicSetup } from 'codemirror';
import { continueOrderedList, indentOrderedItem, outdentOrderedItem } from './ordered-list';
import { markdown } from '@codemirror/lang-markdown';
import { yCollab, yUndoManagerKeymap } from 'y-codemirror.next';
import DOMPurify from 'dompurify';
import { marked } from 'marked';
import { button, el, icon, iconButton, report } from './dom';
import { parse, rust, type Block } from './model';
import { clipboardMd, markdownHtml } from './clipboard';

export type Mode = 'Source' | 'Edit' | 'Preview' | 'Columns';
export const modes: Mode[] = ['Source', 'Edit', 'Preview', 'Columns'];
type Range = { from: number; to: number };
export interface Layout {
  mode: Mode;
  split: boolean;
  classes: string[];
}
const editorScheme = () => EditorView.theme({}, { dark: isDark() });
const markdownColors = syntaxHighlighting(HighlightStyle.define([
  { tag: tags.heading, color: 'var(--syntax-heading)', fontWeight: 'bold' },
  { tag: tags.emphasis, color: 'var(--syntax-emphasis)', fontStyle: 'italic' },
  { tag: tags.strong, color: 'var(--syntax-emphasis)', fontWeight: 'bold' },
  { tag: tags.strikethrough, textDecoration: 'line-through' },
  { tag: [tags.link, tags.url], color: 'var(--link)', textDecoration: 'underline' },
  { tag: tags.monospace, color: 'var(--syntax-heading)' },
  { tag: tags.quote, color: 'var(--syntax-quote)' },
  { tag: tags.string, color: 'var(--syntax-string)' },
  { tag: [tags.processingInstruction, tags.meta, tags.comment], color: 'var(--syntax-comment)' },
  { tag: tags.keyword, color: 'var(--syntax-keyword)' },
]));
let diagramID = 0;
const getScheme = () => (location.protocol === 'https:' ? 'wss:' : 'ws:');

export class Session {
  readonly doc = new Y.Doc();
  readonly text = this.doc.getText('markdown');
  readonly provider: WebsocketProvider;
  readonly undo = new Y.UndoManager(this.text);
  readonly root = el('div', 'session');
  readonly source = el('div', 'source');
  readonly visual = el('div', 'visual');
  readonly tools = el('div', 'viewtools');
  readonly panes = el('div', 'panes');
  readonly cm: EditorView;
  selected: Range = { from: 0, to: 0 };
  layout: Layout;
  private appearance = new Compartment();
  private onTheme = () => {
    this.cm.dispatch({ effects: this.appearance.reconfigure(editorScheme()) });
    this.render();
  };
  private timer = 0;
  private stallScroll = 0;
  private richCaret: number | undefined;
  private disposed = false;
  private byText = new WeakMap<Node, Range>();
  private liveCaret?: { a: Y.RelativePosition; b: Y.RelativePosition };
  private richActive = false;
  private priorSource = '';
  private composing = false;
  private compositionRange?: { a: Y.RelativePosition; b: Y.RelativePosition };
  private onMouseSelection = () => this.readSelection();
  constructor(
    readonly path: string,
    readonly email: string,
    layout: Layout,
    private callback: () => void,
    private status: (s: string) => void,
  ) {
    this.layout = layout;
    this.undo.addTrackedOrigin(this);
    this.provider = new WebsocketProvider(
      getScheme() + '//' + location.host + '/api',
      'live',
      this.doc,
      {
        params: { path, workspace:new URLSearchParams(location.search).get('workspace') || 'default', branch: new URLSearchParams(location.search).get('branch') || '' },
        connect: false,
        disableBc: true,
      },
    );
    const colors = ['#398174', '#9564ac', '#bf7741', '#4272ac', '#a54b69'];
    const color =
      colors[Array.from(email).reduce((n, c) => n + c.charCodeAt(0), 0) % colors.length];
    this.provider.awareness.setLocalStateField('user', {
      name: email,
      color,
      colorLight: color + '33',
    });
    this.provider.on('status', ({ status }: { status: string }) =>
      this.status(status === 'connected' ? 'Synchronizing…' : 'Reconnecting…'),
    );
    this.provider.on('sync', (ready: boolean) => {
      if (ready) this.status('Live');
    });
    this.provider.awareness.on('change', () => {
      this.showParticipants();
      this.drawCursors();
    });
    this.cm = new EditorView({
      parent: this.source,
      state: EditorState.create({
        extensions: [
          EditorState.lineSeparator.of('\n'),
          Prec.highest(keymap.of([
            { key: 'Tab', run: indentOrderedItem, shift: outdentOrderedItem },
            { key: 'Enter', run: continueOrderedList },
          ])),
          keymap.of(yUndoManagerKeymap),
          basicSetup,
          search({ top: true }),
          this.appearance.of(editorScheme()),
          markdownColors,
          markdown(),
          EditorView.lineWrapping,
          yCollab(this.text, this.provider.awareness, { undoManager: this.undo }),
          EditorView.updateListener.of((u) => {
            if (u.selectionSet && u.view.hasFocus) {
              this.richActive = false;
              const r = u.state.selection.main;
              this.selected = { from: r.from, to: r.to };
            }
          }),
          EditorView.domEventHandlers({
            paste: (e, view) => {
              if (!e.clipboardData?.getData('text/html')) return false;
              e.preventDefault();
              view.dispatch(view.state.replaceSelection(clipboardMd(e.clipboardData)));
              return true;
            },
          }),
        ],
      }),
    });
    this.cm.scrollDOM.addEventListener('scroll', () => this.syncFromSource(), { passive: true });
    this.visual.addEventListener('scroll', () => this.syncFromVisual(), { passive: true });
    this.visual.addEventListener('mouseup', () => {
      if(!this.readSelection()||!this.layout.split||this.layout.mode==='Edit')return;
      const {from,to}=this.currentSelection();
      this.cm.dispatch({selection:{anchor:from,head:to},effects:EditorView.scrollIntoView(from,{y:'nearest'})});
    });
    this.visual.addEventListener('keyup', () => this.readSelection());
    this.visual.addEventListener('keydown',e=>{
      if (this.layout.mode === 'Edit' && e.key === 'Tab' && !e.isComposing &&
          !e.ctrlKey && !e.altKey && !e.metaKey && this.readSelection() &&
          this.visualListCommand(e.shiftKey ? outdentOrderedItem : indentOrderedItem)) {
        e.preventDefault();
      }
      if(this.layout.mode==='Edit'&&(e.metaKey||e.ctrlKey)&&e.key.toLowerCase()==='z'){
        e.preventDefault();if(e.shiftKey)this.undo.redo();else this.undo.undo();
      }
    });
    this.visual.addEventListener('dblclick', () => this.jump(this.selected.from, this.selected.to));
    this.visual.addEventListener('copy', (e) => {
      const content = this.richCopy();
      if (content && e.clipboardData) {
        e.preventDefault();
        e.clipboardData.setData('text/plain', content);
      }
    });
    this.root.append(this.tools, this.panes);
    this.panes.append(this.source, this.visual);
    this.text.observe(() => {
      clearTimeout(this.timer);
      this.timer = window.setTimeout(() => this.render(), 35);
    });
    document.addEventListener('themechange', this.onTheme);
    document.addEventListener('selectionchange', this.onMouseSelection);
    this.applyLayout();
    this.provider.connect();
  }
  get value() {
    return this.text.toString();
  }
  setMode(mode: Mode) {
    this.layout.mode = mode;
    this.applyLayout();
    this.callback();
  }
  setSplit() {
    this.layout.split = !this.layout.split;
    this.applyLayout();
    this.callback();
  }
  private applyLayout() {
    const { mode, split } = this.layout;
    this.source.hidden = mode !== 'Source' && !split;
    this.visual.hidden = mode === 'Source' && !split;
    this.panes.classList.toggle('split', split);
    this.tools.replaceChildren();
    for (const m of modes) {
      const control = button(m, () => this.setMode(m), 'mode ' + (m === mode ? 'chosen' : ''));
      control.setAttribute('aria-pressed', String(m === mode));
      this.tools.append(control);
    }
    const splitButton = button(
      'Split',
      () => this.setSplit(),
      'mode split-button ' + (split ? 'chosen' : ''),
    );
    splitButton.prepend(icon('split-horizontal'));
    splitButton.setAttribute('aria-pressed', String(split));
    splitButton.title = 'Toggle synchronized source and rendered panes';
    this.tools.append(splitButton);
    this.render();
    this.cm.requestMeasure();
  }
  private showParticipants() {
    if (this.disposed) return;
    const names = [...this.provider.awareness.getStates().values()]
      .map((s) => s.user?.name)
      .filter(Boolean);
    if (this.provider.synced)
      this.status(names.length > 1 ? 'Live · ' + names.length + ' editors' : 'Live');
  }
  private drawCursors() {
    if (!this.visual.isConnected) return;
    this.visual.querySelectorAll('.remote').forEach((e) => e.remove());
    for (const [id, s] of this.provider.awareness.getStates()) {
      if (id === this.doc.clientID || !s.cursor?.head) continue;
      const p = Y.createAbsolutePositionFromRelativePosition(
        Y.createRelativePositionFromJSON(s.cursor.head),
        this.doc,
      );
      if (!p) continue;
      const block = this.blockAt(p.index);
      if (block) {
        const tag = el('span', 'remote', typeof s.user?.name === 'string' ? s.user.name.split('@')[0] : 'Editor');
        tag.contentEditable = 'false';
        if (typeof s.user?.color === 'string' && /^#[0-9a-f]{6}$/i.test(s.user.color))
          tag.style.setProperty('--participant', s.user.color);
        const point=this.domAt(block,p.index);
        if(point){
          const range=document.createRange();range.setStart(...point);range.collapse(true);
          const rect=range.getBoundingClientRect(),parent=block.getBoundingClientRect();
          tag.style.left=(rect.left-parent.left)+'px';
          tag.style.top=(rect.top-parent.top)+'px';
          tag.style.right='auto';
          tag.classList.add('at-caret');tag.style.height=rect.height+'px';tag.setAttribute('aria-label',tag.textContent||'Editor');
        }
        block.append(tag);
      }
    }
  }
  private makeBlock(block: Block, s: string, edit: boolean, caret?: number) {
    const node = el('div', 'md-block');
    const from = rust.byte_to_raw_utf16(s, block.start),
      to = rust.byte_to_raw_utf16(s, block.end);
    node.dataset.from = String(from);
    node.dataset.to = String(to);
    const raw = s.slice(from, to);
    let markup = raw;
    // Give an empty marker a caret position even when the renderer would
    // otherwise fold it into the preceding paragraph.
    let emptyItem: number | undefined;
    if (edit && block.kind === 'list' && caret !== undefined && from <= caret && caret <= to) {
      const line = this.cm.state.doc.lineAt(caret);
      if (/^ *\d+[.)] *\r?$/.test(line.text) && caret === line.to - Number(line.text.endsWith('\r'))) {
        emptyItem = caret;
        markup = raw.slice(0, caret - from) + '\u200b' + raw.slice(caret - from);
      }
    }
    if (block.kind === 'heading') markup = raw.replace(/[ \t]+\{[^{}\n]*\}(?=\s*$)/, '');
    node.innerHTML = DOMPurify.sanitize(marked.parse(markup, { async: false }) as string);
    if (block.kind === 'html' && edit) {
      node.replaceChildren(el('pre', '', raw));
    }
    const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
    let pos = from,
      complete = true;
    const spans = block.spans.map((span) => ({
      from: rust.byte_to_raw_utf16(s, span.start),
      to: rust.byte_to_raw_utf16(s, span.end),
    }));
    for (let t = walker.nextNode(); t; t = walker.nextNode()) {
      const text = t.textContent || '';
      if (emptyItem !== undefined && text === '\u200b' && pos <= emptyItem) {
        this.byText.set(t, { from: emptyItem, to: emptyItem });
        pos = emptyItem;
        continue;
      }
      if (!text.trim()) continue;
      const candidate = spans.find(
        (span) => span.to > pos && s.slice(Math.max(pos, span.from), span.to).includes(text),
      );
      const found = candidate
        ? s.indexOf(text, Math.max(pos, candidate.from))
        : s.indexOf(text, pos);
      if (found >= pos && found + text.length <= to && (!edit || candidate)) {
        this.byText.set(t, { from: found, to: found + text.length });
        pos = found + text.length;
      } else complete = false;
    }
    // Escapes, entities, tables with complex markup and raw HTML sometimes render
    // a different number of characters. Use exact editable source for these blocks.
    if (edit && (!complete || block.kind === 'html' || !node.textContent?.trim())) {
      const pre = el('pre', 'editable-source', raw);
      node.replaceChildren(pre);
      if (pre.firstChild) this.byText.set(pre.firstChild, { from, to });
      else node.dataset.caret = String(from);
    }
    if (block.kind === 'code' && block.lang === 'mermaid') {
      const code = node.querySelector('code')?.textContent?.trim() ?? block.text;
      if (!edit) void this.diagram(node, code);
    }
    if (edit) {
      node.contentEditable = 'true';
      node.spellcheck = true;
      node.addEventListener('beforeinput', (e) => this.visualInput(e as InputEvent, node));
      node.addEventListener('compositionstart', () => {
        this.readSelection();
        const r = this.currentSelection();
        this.composing = true;
        this.compositionRange = {
          a: Y.createRelativePositionFromTypeIndex(this.text, r.from),
          b: Y.createRelativePositionFromTypeIndex(this.text, r.to, -1),
        };
      });
      node.addEventListener('compositionend', (e) => {
        const saved = this.compositionRange;
        this.composing = false;
        this.compositionRange = undefined;
        if (!saved) {
          this.render();
          return;
        }
        const a = Y.createAbsolutePositionFromRelativePosition(saved.a, this.doc),
          b = Y.createAbsolutePositionFromRelativePosition(saved.b, this.doc);
        if (a && b && e.data)
          this.replace(e.data, { from: a.index, to: Math.max(a.index, b.index) });
        else this.render();
      });
      node.addEventListener('paste', (e) => {
        if (!e.clipboardData) return;
        e.preventDefault();
        this.readSelection();
        this.replace(clipboardMd(e.clipboardData));
      });
      node.addEventListener('drop', (e) => e.preventDefault());
    }
    return node;
  }
  private async diagram(node: HTMLElement, src: string) {
    try {
      const { default: mermaid } = await import('mermaid');
      if (!node.isConnected) return;
      const style = getComputedStyle(this.root);
      const color = (name: string) => style.getPropertyValue(name).trim();
      mermaid.initialize({
        startOnLoad: false,
        securityLevel: 'strict',
        htmlLabels: false,
        theme: 'base',
        themeVariables: {
          darkMode: isDark(), fontFamily: style.fontFamily, background: color('--surface'),
          primaryColor: color('--widget'), primaryTextColor: color('--ink'),
          primaryBorderColor: color('--muted'), lineColor: color('--muted'),
          secondaryColor: color('--code-bg'), tertiaryColor: color('--shell'),
        },
        suppressErrorRendering: true,
      });
      const { svg } = await mermaid.render('diagram-' + ++diagramID, src);
      if (node.isConnected)
        node.innerHTML = DOMPurify.sanitize(svg, { USE_PROFILES: { svg: true, svgFilters: true } });
    } catch {
      if (node.isConnected) node.prepend(el('small', 'diagram-error', 'Diagram syntax error'));
    }
  }
  render() {
    if (this.disposed || this.visual.hidden || this.composing) return;
    const s = this.value;
    const parsed = parse(s, this.layout.classes);
    const prevScroll = this.visual.scrollTop,
      active = this.visual.contains(document.activeElement);
    this.visual.replaceChildren();
    this.byText = new WeakMap();
    this.priorSource = s;
    if (this.layout.mode === 'Columns') {
      const options = el('div', 'classes');
      options.append(el('small', '', 'Heading classes'));
      const classes = [...new Set(parsed.blocks.flatMap((b) => b.classes ?? []))];
      for (const c of classes) {
        const selected = this.layout.classes.includes(c);
        const chip = button('.' + c, () => {
          const list = this.layout.classes;
          this.layout.classes = list.includes(c) ? list.filter((x) => x !== c) : [...list, c];
          this.render();
          this.callback();
        }, 'chip ' + (selected ? 'selected' : ''));
        chip.setAttribute('aria-pressed', String(selected));
        options.append(chip);
      }
      this.visual.append(options);
      if (!parsed.columns.length)
        this.visual.append(
          el(
            'p',
            'empty',
            classes.length
              ? 'Select a heading class to show its sections.'
              : 'Add a heading class in source, for example ## Discover {.stage}.',
          ),
        );
      const cols = el('div', 'columns');
      for (const c of parsed.columns) {
        const column = el('section', 'column');
        for (const i of [c.heading, ...c.blocks])
          column.append(this.makeBlock(parsed.blocks[i], s, false));
        cols.append(column);
      }
      this.visual.append(cols);
    } else {
      const edit = this.layout.mode === 'Edit';
      if (edit) {
        const bar = el('div', 'formatbar');
        for (const [label, mark] of [
          ['Bold', '**'],
          ['Italic', '*'],
          ['Code', '`'],
        ]) {
          const b = iconButton(
            label.toLowerCase(), label,
            () => {
              const r = this.currentSelection();
              this.replace(mark + s.slice(r.from, r.to) + mark);
            },
          );
          b.onmousedown = (e) => e.preventDefault();
          bar.append(b);
        }
        this.visual.append(bar);
      }
      const page = el('article', 'paper');
      const target = this.richCaret ?? (active ? this.currentSelection().to : undefined);
      const blocks = parsed.blocks.map((b) => this.makeBlock(b, s, edit, target));
      page.append(...blocks);
      if (
        edit &&
        (!blocks.length ||
          (target !== undefined && !blocks.some((block) => this.domAt(block, target))))
      ) {
        const at = target ?? 0;
        const blank = el('div', 'md-block');
        blank.dataset.from = blank.dataset.to = blank.dataset.caret = String(at);
        blank.contentEditable = 'true';
        blank.addEventListener('beforeinput', (e) => this.visualInput(e as InputEvent, blank));
        blank.addEventListener('paste', (e) => {
          if (e.clipboardData) {
            e.preventDefault();
            this.replace(clipboardMd(e.clipboardData), { from: at, to: at });
          }
        });
        page.insertBefore(blank, blocks.find((b) => Number(b.dataset.from) >= at) ?? null);
      }
      this.visual.append(page);
    }
    this.visual.scrollTop = prevScroll;
    this.drawCursors();
    if (active || this.richCaret !== undefined) {
      const p = this.richCaret ?? this.currentSelection().to;
      this.richCaret = undefined;
      this.restoreCaret(p);
    }
  }
  private endpoint(node: Node | null, offset: number) {
    if (!node) return;
    const r = this.byText.get(node);
    if (r) return Math.min(r.to, r.from + offset);
    const elem = node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement;
    const owner = elem?.closest<HTMLElement>('.md-block');
    if (!owner) return;
    if (node.nodeType === Node.ELEMENT_NODE && node.childNodes.length) {
      const atEnd = offset >= node.childNodes.length;
      const child = node.childNodes[Math.min(offset, node.childNodes.length - 1)];
      const walker = document.createTreeWalker(child, NodeFilter.SHOW_TEXT);
      if (child.nodeType === Node.TEXT_NODE) return this.byText.get(child)?.[atEnd ? 'to' : 'from'];
      const ranges = [];
      for (let t = walker.nextNode(); t; t = walker.nextNode()) {
        const span = this.byText.get(t);
        if (span) ranges.push(span);
      }
      return atEnd ? ranges.at(-1)?.to : ranges[0]?.from;
    }
    if (owner.dataset.caret !== undefined) return Number(owner.dataset.caret);
  }
  private readSelection() {
    if (this.priorSource !== this.value || this.composing) return false;
    const selection = window.getSelection();
    if (
      !selection ||
      !this.visual.contains(selection.anchorNode) ||
      !this.visual.contains(selection.focusNode)
    )
      return;
    const a = this.endpoint(selection.anchorNode, selection.anchorOffset),
      b = this.endpoint(selection.focusNode, selection.focusOffset);
    if (a === undefined || b === undefined) return;
    this.richActive = true;
    this.selected = { from: Math.min(a, b), to: Math.max(a, b) };
    this.liveCaret = {
      a: Y.createRelativePositionFromTypeIndex(this.text, this.selected.from),
      b: Y.createRelativePositionFromTypeIndex(this.text, this.selected.to),
    };
    this.provider.awareness.setLocalStateField('cursor', {
      anchor: this.liveCaret.a,
      head: this.liveCaret.b,
    });
    return true;
  }
  currentSelection(): Range {
    if (this.richActive && this.liveCaret) {
      const a = Y.createAbsolutePositionFromRelativePosition(this.liveCaret.a, this.doc);
      const b = Y.createAbsolutePositionFromRelativePosition(this.liveCaret.b, this.doc);
      if (a && b) return { from: a.index, to: b.index };
    }
    const r = this.cm.state.selection.main;
    return { from: r.from, to: r.to };
  }
  private visualListCommand(command: StateCommand) {
    const { from, to } = this.currentSelection();
    if (from !== to || this.cm.state.doc.length !== this.text.length) return false;
    const state = this.cm.state.update({ selection: { anchor: from } }).state;
    return command({
      state,
      dispatch: (tr) => {
        this.cm.dispatch({ changes: tr.changes, selection: tr.newSelection });
        this.setVisualCaret(tr.newSelection.main.head);
      },
    });
  }
  private visualInput(e: InputEvent, owner: HTMLElement) {
    if (this.composing && e.isComposing) return;
    e.preventDefault();
    const mapped = this.readSelection();
    if (!mapped && this.priorSource === this.value && owner.dataset.caret === undefined) {
      report('Select editable text to change this passage.');
      return;
    }
    const r =
      mapped || this.richActive
        ? this.currentSelection()
        : { from: Number(owner.dataset.caret), to: Number(owner.dataset.caret) };
    if (e.inputType === 'historyUndo') {
      this.undo.undo();
      return;
    }
    if (e.inputType === 'historyRedo') {
      this.undo.redo();
      return;
    }
    if (e.inputType === 'insertParagraph' && this.visualListCommand(continueOrderedList)) return;
    let insert = e.data ?? '';
    if (e.inputType === 'insertParagraph' || e.inputType === 'insertLineBreak') {
      const eol = this.value.includes('\r\n') ? '\r\n' : '\n';
      insert = e.inputType === 'insertParagraph' && !owner.querySelector('pre') ? eol + eol : eol;
    } else if (e.inputType.startsWith('delete')) {
      if (r.from === r.to) {
        if (e.inputType.includes('Backward'))
          r.from -= Array.from(this.value.slice(0, r.from)).pop()?.length ?? 0;
        else r.to += Array.from(this.value.slice(r.to))[0]?.length ?? 0;
      }
    } else if (
      !['insertText', 'insertReplacementText', 'insertCompositionText'].includes(e.inputType)
    )
      return;
    this.replace(insert, r);
  }
  private replace(insert: string, r = this.currentSelection()) {
    this.doc.transact(() => {
      this.text.delete(r.from, r.to - r.from);
      this.text.insert(r.from, insert);
    }, this);
    this.setVisualCaret(r.from + insert.length);
  }
  private setVisualCaret(position: number) {
    this.richCaret = position;
    this.richActive = true;
    this.liveCaret = {
      a: Y.createRelativePositionFromTypeIndex(this.text, this.richCaret),
      b: Y.createRelativePositionFromTypeIndex(this.text, this.richCaret),
    };
    clearTimeout(this.timer);
    this.render();
  }
  private domAt(block: HTMLElement, p: number): [Node, number] | undefined {
    if (block.dataset.caret === String(p)) return [block, 0];
    const walker = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      const r = this.byText.get(n);
      if (r && r.from <= p && r.to >= p) return [n, p - r.from];
    }
  }
  private restoreCaret(p: number) {
    for (const block of this.visual.querySelectorAll<HTMLElement>(
      '.md-block[contenteditable="true"]',
    )) {
      const mapped = this.domAt(block, p);
      if (mapped) {
        block.focus({ preventScroll: true });
        window.getSelection()?.collapse(...mapped);
        break;
      }
    }
  }
  private blockAt(p: number) {
    return [...this.visual.querySelectorAll<HTMLElement>('.md-block')].find(
      (b) => Number(b.dataset.from) <= p && p <= Number(b.dataset.to),
    );
  }
  private syncFromSource() {
    if (!this.layout.split || performance.now() < this.stallScroll) return;
    this.stallScroll = performance.now() + 100;
    const pos = this.cm.lineBlockAtHeight(this.cm.scrollDOM.scrollTop).from;
    this.blockAt(pos)?.scrollIntoView({ block: 'nearest' });
  }
  private syncFromVisual() {
    if (!this.layout.split || performance.now() < this.stallScroll) return;
    this.stallScroll = performance.now() + 100;
    const top = this.visual.getBoundingClientRect().top;
    const first = [...this.visual.querySelectorAll<HTMLElement>('.md-block')].find(
      (n) => n.getBoundingClientRect().bottom > top,
    );
    if (first)
      this.cm.dispatch({
        effects: EditorView.scrollIntoView(Number(first.dataset.from), { y: 'start' }),
      });
  }
  jump(from: number, to = from) {
    if (this.source.hidden) this.setSplit();
    const end = this.cm.state.doc.length;
    from = Math.min(end, from);
    to = Math.min(end, to);
    this.cm.dispatch({
      selection: { anchor: from, head: to },
      effects: EditorView.scrollIntoView(from, { y: 'center' }),
    });
    this.cm.focus();
    this.selected = { from, to };
    this.richActive = false;
  }
  richCopy() {
    const sel = window.getSelection();
    if (
      this.richActive &&
      sel?.rangeCount &&
      this.visual.contains(sel.anchorNode) &&
      !sel.isCollapsed
    ) {
      const r = this.currentSelection(),
        block = this.blockAt(r.from);
      if (block?.querySelector('svg'))
        return this.value.slice(Number(block.dataset.from), Number(block.dataset.to));
      const d = el('div'),
        range = sel.getRangeAt(0);
      d.append(range.cloneContents());
      const parent = range.commonAncestorContainer.parentElement;
      const style = parent?.closest('strong,em,code');
      if (style && style.contains(range.endContainer) && !d.querySelector(style.tagName))
        return markdownHtml('<' + style.tagName + '>' + d.innerHTML + '</' + style.tagName + '>');
      return markdownHtml(d.innerHTML);
    }
    const r = this.currentSelection();
    return this.value.slice(r.from, r.to);
  }
  async copy() {
    const s = this.richCopy();
    if (!s) throw Error('Select a passage first.');
    await navigator.clipboard.writeText(s);
    report('Markdown copied');
  }
  dispose() {
    this.disposed = true;
    clearTimeout(this.timer);
    document.removeEventListener('themechange', this.onTheme);
    document.removeEventListener('selectionchange', this.onMouseSelection);
    this.cm.destroy();
    this.provider.destroy();
    this.undo.destroy();
    this.doc.destroy();
  }
}
