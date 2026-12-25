'use strict';

const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const { before, test } = require('node:test');
const { loadGrammar, tokenize } = require('./tokenize');

const repo = path.join(__dirname, '../../..');
let grammar;
before(async () => {
  grammar = await loadGrammar();
});

/** The texts in `source` that have a scope starting with `scope`. */
function texts(source, scope) {
  return tokenize(grammar, source)
    .tokens.filter((t) => t.scopes.some((s) => s.split(' ').some((p) => p.startsWith(scope))))
    .map((t) => t.text.trim())
    .filter(Boolean);
}

const keywords = (source) => texts(source, 'keyword.control');

function closed(source) {
  assert.equal(tokenize(grammar, source).open, 0, `something is left open after: ${source}`);
}

test('blocks', () => {
  assert.deepEqual(keywords('if a then b elif c then d else e end'), ['if', 'then', 'elif', 'then', 'else', 'end']);
  assert.deepEqual(keywords('for x in 1 2 do echo $x done'), ['for', 'in', 'do', 'done']);
  assert.deepEqual(keywords('while true do break end'), ['while', 'do', 'break', 'end']);
  assert.deepEqual(keywords('try\n  a\ncatch\n  b\nend'), ['try', 'catch', 'end']);
  assert.deepEqual(keywords('ls | while read f do echo $f end > out'), ['while', 'do', 'end']);
  assert.deepEqual(texts('fn add(a, b) echo $a end', 'variable.parameter'), ['a', 'b']);
  assert.deepEqual(texts('fn add(a, b) echo $a end', 'entity.name.function.ish'), ['add']);
});

test('function NAME and loops with braces', () => {
  assert.deepEqual(texts('function add { echo $1; }', 'entity.name.function.ish'), ['add']);
  assert.deepEqual(texts('function add() { echo $1; }', 'storage.type.function.ish'), ['function']);
  assert.deepEqual(keywords('for x in a b; { echo $x; }'), ['for', 'in']);
  closed('for x in a b; { echo $x; }');
  closed('for ((i = 0; i < 3; i++)) { echo $i; }');
  closed('for x in a b; do { echo $x; }; done');
  assert.deepEqual(texts('echo $((16#ff + 1))', 'constant.numeric'), ['16#ff', '1']);
});

test('groups of patterns', () => {
  assert.deepEqual(texts('ls @(a|b).txt', 'keyword.operator.glob'), ['@(', '|', ')']);
  assert.deepEqual(texts('ls !(a|b) | wc', 'keyword.operator.pipe'), ['|']);
  closed('echo !(a|b) *(c)');
});

test('reserved words are ordinary arguments outside their block', () => {
  assert.deepEqual(keywords('echo done; echo if end'), []);
  assert.deepEqual(keywords('if a then echo done do end'), ['if', 'then', 'end']);
  assert.deepEqual(keywords("for x in 1 do echo 'end' ended end"), ['for', 'in', 'do', 'end']);
  assert.deepEqual(keywords('if a then echo $(echo end) end'), ['if', 'then', 'end']);
});

test('match', () => {
  const source = 'match $f\n  *.jpg, *.png then echo a\n  "read me" then\n    if b then c end\n  else d\nend\necho end';
  assert.deepEqual(keywords(source), ['match', 'then', 'then', 'if', 'then', 'end', 'else', 'end']);
  assert.deepEqual(texts(source, 'string.unquoted.pattern'), ['*', '.jpg', ',', '*', '.png', '"', 'read me', '"']);
  assert.deepEqual(keywords('match $a y, yes then b else c end'), ['match', 'then', 'else', 'end']);
});

test('comments', () => {
  assert.deepEqual(texts('echo a#b # c', 'comment'), ['#', 'c']);
  assert.deepEqual(texts('echo "a # b" $# ${#x}', 'comment'), []);
  // The `)` after a comment still closes the substitution.
  assert.deepEqual(texts('x=$(ls # all (of) it) && echo "#"', 'comment'), ['# all (of) it']);
  closed('x=$(ls # all (of) it)');
});

test('quotes and expansions', () => {
  assert.deepEqual(texts(`echo '$a' "$b" \\$c`, 'variable.other'), ['$', 'b']);
  closed(`echo "\${x:-it's}" "\${p%'}'}"`);
  closed('echo "$(echo "a $(echo ")")")"');
  assert.deepEqual(texts('echo ${#x} ${x%%.*} ${x/a\\/b/c} ${x:-y}', 'keyword.operator.expansion'), [
    '#', '%%', '/', '/', ':-',
  ]);
  assert.deepEqual(texts('echo $((n * 0x1F)) $((a) | b)', 'keyword.operator.arithmetic'), ['*']);
  assert.deepEqual(texts('echo ${x[i + 1]}', 'variable.other'), ['x', 'i']);
});

test('lists', () => {
  assert.equal(texts('x=[a\n  "b c" # note ]\n]\nls', 'meta.list').at(-1), ']');
  assert.deepEqual(texts('x=[ab]* ls', 'meta.list'), []);
  assert.equal(texts('x=(a\n  "b c" # note )\n)\nls', 'meta.list').at(-1), ')');
  assert.deepEqual(texts('x[1]+=a y[k]=b', 'variable.other.assignment'), ['x', 'y']);
  closed('x=[[ab]*.txt $y]');
});

test('redirections, and comparisons in where', () => {
  assert.deepEqual(texts('a > b 2>> c 2>&1 &> d < e >&2', 'keyword.operator.redirect'), [
    '>', '2>>', '2>&1', '&>', '<', '>&2',
  ]);
  assert.deepEqual(texts('exec 3> a 4<> b 3>&- >| c 1>&3 <&4', 'keyword.operator.redirect'), [
    '3>', '4<>', '3>&-', '>|', '1>&3', '<&4',
  ]);
  const where = 'files | where size >= 10 and name < "b c" > out';
  assert.deepEqual(texts(where, 'keyword.operator.comparison'), ['>=', '<']);
  assert.deepEqual(texts(where, 'keyword.operator.redirect'), ['>']);
});

test('commands', () => {
  assert.deepEqual(texts('echo cd; X=1 make cd && export A=b', 'support.function.builtin'), ['echo', 'export']);
  assert.deepEqual(texts('echo a; X=1 make b\\\n  c', 'entity.name.function.call'), ['make']);
});

test('intent', () => {
  assert.deepEqual(texts('? find big files', 'string.unquoted.intent'), ['find big files']);
  assert.deepEqual(texts('ls\n? x', 'string.unquoted.intent'), []);
});

// A quote or block that the grammar misreads leaves a rule open to the end.
test('every script and documentation example in the repository ends cleanly', () => {
  const files = fs
    .readdirSync(repo, { recursive: true })
    .filter((f) => !/(^|[\\/])(node_modules|target|dist|\.git)[\\/]/.test(f));
  let checked = 0;
  for (const f of files.filter((f) => f.endsWith('.ish'))) {
    assert.equal(tokenize(grammar, fs.readFileSync(path.join(repo, f), 'utf8')).open, 0, f);
    checked++;
  }
  for (const f of files.filter((f) => f.endsWith('.md'))) {
    const text = fs.readFileSync(path.join(repo, f), 'utf8').replace(/\r\n/g, '\n');
    for (const [, code] of text.matchAll(/^```ish\n([\s\S]*?)^```/gm)) {
      assert.equal(tokenize(grammar, code).open, 0, `${f}:\n${code}`);
      checked++;
    }
  }
  assert.ok(checked > 50, `only ${checked} examples found`);
});
