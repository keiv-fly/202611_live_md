// Run with node --test web/tests/ordered-list.mjs (Node 24+).
import test from 'node:test';
import assert from 'node:assert/strict';
import { EditorState } from '@codemirror/state';
import { markdown } from '@codemirror/lang-markdown';
import {
  continueOrderedList as enter,
  indentOrderedItem as tab,
  outdentOrderedItem as back,
} from '../src/ordered-list.ts';

function edit(input, ...commands) {
  let state = EditorState.create({
    doc: input.replace('|', ''),
    selection: { anchor: input.indexOf('|') },
    extensions: [EditorState.lineSeparator.of('\n'), markdown()],
  });
  for (const command of commands) {
    if (typeof command === 'string') {
      state = state.update(state.replaceSelection(command)).state;
    } else if (!command({ state, dispatch: tr => { state = tr.state; } })) {
      return false;
    }
  }
  const pos = state.selection.main.head;
  return state.sliceDoc(0, pos) + '|' + state.sliceDoc(pos);
}

test('start a sublist, continue it, then resume parent numbering', () => {
  assert.equal(edit('1. First|\n2. Last', enter, tab, 'A', enter, 'B', enter, back, 'C'),
    '1. First\n   1. A\n   2. B\n2. C|\n3. Last');
});

test('append to an existing sublist and move a subtree with its parent', () => {
  const input = '1. A\n   1. B\n2. C|at\n   1. Child\n3. End';
  assert.equal(edit(input, tab), '1. A\n   1. B\n   2. C|at\n      1. Child\n2. End');
  assert.equal(edit(input, tab, back), input);
});

test('preserve CRLF, non-default start, marker style and multi-digit alignment', () => {
  assert.equal(edit('9) A\r\n10) B|\r\n11) C', tab), '9) A\r\n   1) B|\r\n10) C');
  assert.equal(edit('10. A\n11. B|', tab), '10. A\n    1. B|');
});

test('renumber remaining children when promoting a middle item', () => {
  assert.equal(edit('1. A\n   1. B\n   2. C|\n   3. D\n2. E', back),
    '1. A\n   1. B\n2. C|\n   1. D\n3. E');
});

test('leave unrelated keyboard handling alone', () => {
  for (const input of ['plain|', '- 1. item\n  2. next|', '- one\n- two|', '```\n1. A\n2. B|\n```', '1. A|']) {
    assert.equal(edit(input, tab), false);
  }
  assert.equal(edit('1. A\n2. B|', back), false);
});
