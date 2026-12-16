import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import ts from 'typescript';
const source = await readFile(new URL('../src/delivery.ts', import.meta.url), 'utf8');
const output = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.ES2020 } }).outputText;
const { deliveryNotice } = await import(`data:text/javascript;base64,${Buffer.from(output).toString('base64')}`);

assert.equal(deliveryNotice('inserted', '⌘V'), null);
assert.equal(deliveryNotice('copied', '⌘V'), null);
assert.equal(deliveryNotice(null, '⌘V'), null);
assert.equal(deliveryNotice(undefined, 'Ctrl+V'), null);
assert.equal(deliveryNotice('insertFailed', '⌘V'), 'Copied — press ⌘V to paste');
assert.equal(deliveryNotice('insertFailed', 'Ctrl+V'), 'Copied — press Ctrl+V to paste');
assert.equal(deliveryNotice('notCopied', '⌘V'), 'Not copied — saved in History');

// A dictation that the chosen tailnet host could not take, and that this
// computer's server transcribed instead, says so, unless where the text went
// matters more.
assert.equal(deliveryNotice('inserted', '⌘V', false), null);
assert.equal(deliveryNotice('inserted', '⌘V', true), 'Transcribed on this computer');
assert.equal(deliveryNotice('copied', '⌘V', true), 'Transcribed on this computer');
assert.equal(deliveryNotice('insertFailed', '⌘V', true), 'Copied — press ⌘V to paste');
assert.equal(deliveryNotice('notCopied', '⌘V', true), 'Not copied — saved in History');
assert.equal(deliveryNotice(null, '⌘V', true), null);

// A failed polish is mentioned, unless where the text went matters more.
assert.equal(deliveryNotice('inserted', '⌘V', false, false), null);
assert.equal(deliveryNotice('inserted', '⌘V', false, true), 'Pasted — polish failed');
assert.equal(deliveryNotice('copied', '⌘V', false, true), 'Copied — polish failed');
assert.equal(deliveryNotice('insertFailed', '⌘V', false, true), 'Copied — press ⌘V to paste');
assert.equal(deliveryNotice('notCopied', '⌘V', false, true), 'Not copied — saved in History');
assert.equal(deliveryNotice(null, '⌘V', false, true), null);

// When this computer transcribed the dictation and its polish failed too,
// the failed polish is the notice, because it explains the text.
assert.equal(deliveryNotice('inserted', '⌘V', true, true), 'Pasted — polish failed');
assert.equal(deliveryNotice('copied', '⌘V', true, true), 'Copied — polish failed');
assert.equal(deliveryNotice('insertFailed', '⌘V', true, true), 'Copied — press ⌘V to paste');
