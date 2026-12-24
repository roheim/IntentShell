// Runs the grammar with the same engine as VS Code.
'use strict';

const fs = require('fs');
const path = require('path');
const oniguruma = require('vscode-oniguruma');
const { INITIAL, Registry, parseRawGrammar } = require('vscode-textmate');

const file = path.join(__dirname, '../syntaxes/ish.tmLanguage.json');

async function loadGrammar() {
  const wasm = fs.readFileSync(require.resolve('vscode-oniguruma/release/onig.wasm'));
  await oniguruma.loadWASM(wasm);
  const registry = new Registry({
    onigLib: Promise.resolve({
      createOnigScanner: (patterns) => new oniguruma.OnigScanner(patterns),
      createOnigString: (s) => new oniguruma.OnigString(s),
    }),
    loadGrammar: async () => parseRawGrammar(fs.readFileSync(file, 'utf8'), file),
  });
  return registry.loadGrammar('source.ish');
}

/** The tokens of `source`, and how many rules are still open at its end. */
function tokenize(grammar, source) {
  let state = INITIAL;
  const tokens = [];
  source.split('\n').forEach((line, i) => {
    const result = grammar.tokenizeLine(line, state);
    for (const t of result.tokens) {
      const text = line.slice(t.startIndex, t.endIndex);
      if (text) tokens.push({ line: i + 1, text, scopes: t.scopes.slice(1) });
    }
    state = result.ruleStack;
  });
  return { tokens, open: state.depth - 1 };
}

module.exports = { loadGrammar, tokenize };
