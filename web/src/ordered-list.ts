import { ensureSyntaxTree } from '@codemirror/language';
import { insertNewlineContinueMarkupCommand } from '@codemirror/lang-markdown';
import type { ChangeSpec, EditorState, StateCommand } from '@codemirror/state';

function orderedItem(state: EditorState) {
  const { main, ranges } = state.selection;
  if (!main.empty || ranges.length !== 1) return;
  const line = state.doc.lineAt(main.head);
  const marker = /^ *\d{1,9}[.)](?=\s|$)/.exec(line.text);
  if (!marker) return;
  const tree = ensureSyntaxTree(state, line.to);
  const mark = tree?.resolve(line.from + marker[0].length, -1);
  const item = mark?.parent;
  if (mark?.name === 'ListMark' && item?.parent?.name === 'OrderedList') return item;
}

const continueMarkup = insertNewlineContinueMarkupCommand({ nonTightLists: false });
export const continueOrderedList: StateCommand = (target) =>
  !!orderedItem(target.state) && continueMarkup(target);

function moveOrderedItem(outdent: boolean): StateCommand {
  return ({ state, dispatch }) => {
    const item = orderedItem(state);
    if (!item) return false;
    const parent = item.parent?.parent;
    const anchor = outdent ? parent : item.prevSibling;
    if (anchor?.name !== 'ListItem' || anchor.parent?.name !== 'OrderedList') return false;

    const { doc } = state;
    type Item = NonNullable<typeof item>;
    function prefix(node: Item) {
      const line = doc.lineAt(node.from);
      const match = /^( *)(\d+)([.)]) {0,4}/.exec(line.text);
      // A marker can share a line with an outer list or blockquote.
      if (!match || line.from + match[1].length !== node.from) return;
      const [text, indent, digits, delimiter] = match;
      return { line, text, indent, number: Number(digits), delimiter };
    }
    const changes: ChangeSpec[] = [];
    let supported = true;
    // Change only prefixes, leaving text and collaborative anchors intact.
    function rewrite(node: Item, indent: string, number: number, delimiter: string) {
      const original = prefix(node);
      if (!original) {
        supported = false;
        return;
      }
      const { line, text } = original;
      const replacement = indent + number + delimiter + ' ';
      if (text === replacement) return;
      changes.push({ from: line.from, to: line.from + text.length, insert: replacement });
      const shift = replacement.length - text.length;
      if (!shift) return;
      const end = doc.lineAt(node.to).number;
      for (let n = line.number + 1; n <= end; n++) {
        const child = doc.line(n);
        if (!child.text.trim()) continue;
        const remove = Math.min(Math.max(0, -shift), /^ */.exec(child.text)![0].length);
        changes.push({ from: child.from, to: child.from + remove, insert: ' '.repeat(Math.max(0, shift)) });
      }
    }
    function renumberAfter(node: Item, start: number, indent: string, delimiter: string) {
      for (let next = node.nextSibling; next; next = next.nextSibling) {
        if (next.name === 'ListItem') rewrite(next, indent, start++, delimiter);
      }
    }

    const base = prefix(anchor);
    const current = prefix(item);
    if (!base || !current) return false;
    const lastChild = (node: Item) =>
      node.lastChild?.name === 'OrderedList' ? node.lastChild.lastChild : null;
    if (outdent) {
      const number = base.number + 1;
      rewrite(item, base.indent, number, base.delimiter);
      renumberAfter(anchor, number + 1, base.indent, base.delimiter);
      // Following children now belong to the promoted item.
      const last = lastChild(item);
      const child = last && prefix(last);
      if (last && !child) return false;
      const indent = base.indent + ' '.repeat(String(number).length + 2);
      renumberAfter(item, child ? child.number + 1 : 1, indent, child?.delimiter ?? current.delimiter);
    } else {
      const last = lastChild(anchor);
      const child = last && prefix(last);
      if (last && !child) return false;
      rewrite(item, child?.indent ?? ' '.repeat(base.text.length),
        child ? child.number + 1 : 1, child?.delimiter ?? current.delimiter);
      renumberAfter(item, base.number + 1, base.indent, base.delimiter);
    }

    if (!supported) return false;
    const offset = Math.max(0, state.selection.main.head - current.line.from - current.text.length);
    const edits = state.changes(changes);
    const caret = edits.mapPos(current.line.from + current.text.length, 1) + offset;
    dispatch(state.update({ changes: edits, selection: { anchor: caret }, scrollIntoView: true,
      userEvent: outdent ? 'dedent' : 'indent' }));
    return true;
  };
}

export const indentOrderedItem = moveOrderedItem(false);
export const outdentOrderedItem = moveOrderedItem(true);
