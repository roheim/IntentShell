// Writes syntaxes/ish.tmLanguage.json, the TextMate grammar for .ish files.
//
// The grammar follows src/lexer.rs and src/parser.rs. It is generated because
// the words that end a command depend on the block around it (`echo done` prints
// "done", but closes a `for` loop), so the statement rules exist once per kind
// of block. The builtins are read from src/builtins.rs.
'use strict';

const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');

function builtins() {
  const source = fs.readFileSync(path.join(root, '../../src/builtins.rs'), 'utf8');
  const list = /^const BUILTINS[^=]*= &\[\n([\s\S]*?)^\];/m.exec(source);
  if (!list) throw new Error('cannot find the BUILTINS list in src/builtins.rs');
  return [...list[1].replace(/\/\/.*/g, '').matchAll(/"([^"]+)"/g)].map((m) => m[1]);
}

const escapeRe = (s) => s.replace(/[\\^$.*+?()[\]{}|]/g, '\\$&');

// ---- pieces of regular expressions ----------------------------------------

// The characters that end a word (`is_delimiter` in the lexer).
const DELIM = '\\s;|&()<>';
const WORD_START = `(?<![^${DELIM}])`;
const WORD_END = `(?![^${DELIM}])`;
const NAME = '[A-Za-z_][A-Za-z0-9_]*';
const PARAM = `(?:${NAME}|[0-9]+|[?$#@*])`;
// One word without expansions that contain spaces, on one line.
const SIMPLE_WORD = `(?:"(?:[^"\\\\]|\\\\.)*"|'[^']*'|\\\\.|[^${DELIM}"'\\\\])+`;
const PATTERN_WORD = `(?:"(?:[^"\\\\]|\\\\.)*"|'[^']*'|\\\\.|[^${DELIM}"'\\\\,])+`;
// `PATTERN, PATTERN then`: words before `then` belong together only if there is
// a comma between them (`at_match_arm` in the parser).
const MATCH_ARM = `${PATTERN_WORD}(?:[ \\t]*,+[ \\t]*${PATTERN_WORD})*,?[ \\t]+then${WORD_END}`;

const word = (...words) => `${WORD_START}(?:${words.map(escapeRe).join('|')})${WORD_END}`;
const include = (...names) => names.map((n) => ({ include: `#${n}` }));
const caps = (o) => Object.fromEntries(Object.entries(o).map(([k, name]) => [k, { name }]));

// ---- statements, once per kind of block ------------------------------------

const BLOCK = 'keyword.control.ish';

// context: [words that end a command there, words that go on with the block]
const CONTEXTS = {
  top: [[], []],
  if: [['then', 'elif', 'else', 'end', 'fi'], ['then', 'elif', 'else']],
  loop: [['do', 'end', 'done'], ['do']],
  match: [['else', 'end'], ['else']],
  try: [['catch', 'end'], ['catch']],
  fn: [['end'], []],
};

const repository = {};

for (const [context, [stops, inner]] of Object.entries(CONTEXTS)) {
  repository[`statements-${context}`] = {
    patterns: [
      ...include('comment', 'line-continuation'),
      ...(inner.length ? [{ name: BLOCK, match: word(...inner) }] : []),
      ...(context === 'match' ? include('match-arm') : []),
      ...include('blocks', 'flow', 'operators', 'redirect', 'assignment'),
      ...include(`command-${context}`),
    ],
  };
  const stop = stops.length ? `|(?=${word(...stops)})` : '';
  repository[`command-${context}`] = {
    name: 'meta.command.ish',
    begin: `(?=[^${DELIM}#])`,
    end: `(?=[;|)\\n]|&(?!>))${stop}`,
    patterns: include('command-name', 'arguments'),
  };
}

const block = (keyword, context, closers, first = []) => ({
  name: `meta.block.${keyword}.ish`,
  begin: word(keyword),
  beginCaptures: caps({ 0: BLOCK }),
  // `)` closes the `$(` around an unfinished block.
  end: `${word(...closers)}|(?=\\))`,
  endCaptures: caps({ 0: BLOCK }),
  patterns: [...first, ...include(`statements-${context}`)],
});

Object.assign(repository, {
  comment: {
    patterns: [
      { name: 'comment.line.shebang.ish', match: '\\A#!.*' },
      {
        name: 'comment.line.number-sign.ish',
        match: `${WORD_START}(#)[^\\n]*`,
        captures: caps({ 1: 'punctuation.definition.comment.ish' }),
      },
    ],
  },
  // `$(` finds its `)` without looking for comments, so a comment in it ends there.
  'comment-in-substitution': {
    name: 'comment.line.number-sign.ish',
    match: `${WORD_START}#(?:[^()\\n]|(\\((?:[^()\\n]|\\g<1>)*\\)))*`,
  },
  'line-continuation': { name: 'constant.character.escape.line-continuation.ish', match: '\\\\\\n' },

  // Only a file that starts with `?` is a goal; elsewhere `?` is a file pattern.
  intent: {
    match: '\\A\\s*(\\?)(?:\\s+(.*))?$',
    captures: caps({ 1: 'keyword.control.intent.ish', 2: 'string.unquoted.intent.ish' }),
  },

  // -- blocks --
  blocks: { patterns: include('if', 'for-braces', 'for', 'select', 'while', 'match', 'try', 'fn', 'function') },
  if: block('if', 'if', ['end', 'fi']),
  while: block('while', 'loop', ['end', 'done']),
  try: block('try', 'try', ['end']),
  // `for x in a b; { ... }` has no `end`, so nothing may stay open.
  'for-braces': {
    match:
      `(${word('for', 'select')})(?:[ \\t]+(${NAME})(?:[ \\t]+(${word('in')}))?)?` +
      `(?=(?:[^;\\n]*;|[ \\t]*\\(\\([^\\n]*\\)\\)[ \\t]*;?)[ \\t]*\\{(?:[ \\t]|$))`,
    captures: caps({ 1: BLOCK, 2: 'variable.other.assignment.ish', 3: BLOCK }),
  },
  for: {
    ...block('for', 'loop', ['end', 'done'], [
      {
        // The items: up to `do` or the end of the line.
        begin: `\\G[ \\t]+(?=[^${DELIM}])(?!${word('do')})`,
        end: `(?=[;|&<>()\\n])|(?=${word('do')})`,
        patterns: include('line-continuation', 'word'),
      },
    ]),
    begin: `(${word('for')})(?:[ \\t]+(${NAME})(?:[ \\t]+(${word('in')}))?)?`,
    beginCaptures: caps({ 1: BLOCK, 2: 'variable.other.assignment.ish', 3: BLOCK }),
  },
  // `select` alone may be a program, so this one wants its `in`.
  select: {
    ...block('select', 'loop', ['end', 'done'], [
      {
        begin: `\\G[ \\t]+(?=[^${DELIM}])(?!${word('do')})`,
        end: `(?=[;|&<>()\\n])|(?=${word('do')})`,
        patterns: include('line-continuation', 'word'),
      },
    ]),
    begin: `(${word('select')})[ \\t]+(${NAME})[ \\t]+(${word('in')})`,
    beginCaptures: caps({ 1: BLOCK, 2: 'variable.other.assignment.ish', 3: BLOCK }),
  },
  match: block('match', 'match', ['end'], [
    {
      begin: `\\G[ \\t]+(?=[^${DELIM}])`,
      end: `(?=[${DELIM}])`,
      patterns: include('word'),
    },
  ]),
  'match-arm': {
    begin: `${WORD_START}(?=${MATCH_ARM})`,
    end: word('then'),
    endCaptures: caps({ 0: BLOCK }),
    contentName: 'string.unquoted.pattern.ish',
    patterns: [
      { name: 'punctuation.separator.comma.ish', match: ',' },
      ...include('word'),
    ],
  },
  fn: {
    ...block('fn', 'fn', ['end'], [
      {
        begin: '\\G[ \\t]*(\\()',
        beginCaptures: caps({ 1: 'punctuation.definition.parameters.begin.ish' }),
        end: '\\)',
        endCaptures: caps({ 0: 'punctuation.definition.parameters.end.ish' }),
        patterns: [
          { name: 'variable.parameter.ish', match: NAME },
          { name: 'punctuation.separator.comma.ish', match: ',' },
        ],
      },
    ]),
    begin: `(${word('fn')})(?:[ \\t]+([^${DELIM}#]+))?`,
    beginCaptures: caps({ 1: 'storage.type.function.ish', 2: 'entity.name.function.ish' }),
  },

  // `function name { ... }`, as in bash.
  function: {
    match: `(${word('function')})[ \\t]+([^${DELIM}#]+)`,
    captures: caps({ 1: 'storage.type.function.ish', 2: 'entity.name.function.ish' }),
  },

  flow: {
    patterns: [
      { name: 'keyword.operator.logical.ish', match: word('!') },
      {
        match: `(${word('return')})(?:[ \\t]+([0-9]+)${WORD_END})?`,
        captures: caps({ 1: 'keyword.control.flow.ish', 2: 'constant.numeric.ish' }),
      },
      { name: 'keyword.control.flow.ish', match: word('break', 'continue') },
    ],
  },

  // -- operators and redirections --
  operators: {
    patterns: [
      { name: 'keyword.operator.logical.ish', match: '&&|\\|\\|' },
      { name: 'keyword.operator.pipe.ish', match: '\\|' },
      { name: 'keyword.operator.background.ish', match: '&(?!>)' },
      { name: 'punctuation.terminator.statement.ish', match: ';' },
    ],
  },
  redirect: {
    patterns: [
      {
        name: 'keyword.operator.redirect.ish',
        match: `(?:${WORD_START}[0-9]{1,2})?[<>]&(?:[0-9]{1,2}|-)${WORD_END}`,
      },
      {
        begin: `((?:${WORD_START}[0-9]{1,2})?(?:>>|>\\||<>|>|<)|&>>?)[ \\t]*`,
        beginCaptures: caps({ 1: 'keyword.operator.redirect.ish' }),
        end: `(?=[${DELIM}])`,
        patterns: include('word'),
      },
    ],
  },

  // -- assignments --
  assignment: {
    patterns: [
      {
        // A list. `x=[ab]*` is text: the value goes on after the bracket.
        name: 'meta.list.ish',
        begin: `${WORD_START}(${NAME})(=)(\\[)(?![^\\s\\]]*\\][^${DELIM}])`,
        beginCaptures: caps({
          1: 'variable.other.assignment.ish',
          2: 'keyword.operator.assignment.ish',
          3: 'punctuation.definition.list.begin.ish',
        }),
        end: '\\]',
        endCaptures: caps({ 0: 'punctuation.definition.list.end.ish' }),
        patterns: include('comment', 'line-continuation', 'word'),
      },
      {
        // `a=(x y)` and `m=([key]=value)`.
        name: 'meta.list.ish',
        begin: `${WORD_START}(${NAME})(\\+?=)(\\()`,
        beginCaptures: caps({
          1: 'variable.other.assignment.ish',
          2: 'keyword.operator.assignment.ish',
          3: 'punctuation.definition.list.begin.ish',
        }),
        end: '\\)',
        endCaptures: caps({ 0: 'punctuation.definition.list.end.ish' }),
        patterns: include('comment', 'line-continuation', 'word'),
      },
      {
        // One item: `a[1]=x`.
        begin: `${WORD_START}(${NAME})(?=\\[[^\\]\\n]*\\]\\+?=)`,
        beginCaptures: caps({ 1: 'variable.other.assignment.ish' }),
        end: `(?=[${DELIM}])`,
        patterns: [
          { name: 'keyword.operator.assignment.ish', match: '(?<=\\])\\+?=' },
          ...include('word'),
        ],
      },
      {
        begin: `${WORD_START}(${NAME})(=)`,
        beginCaptures: caps({
          1: 'variable.other.assignment.ish',
          2: 'keyword.operator.assignment.ish',
        }),
        end: `(?=[${DELIM}])`,
        patterns: [
          { name: 'constant.numeric.ish', match: `\\G-?[0-9]+${WORD_END}` },
          { name: 'keyword.operator.tilde.ish', match: `\\G~(?=/|[${DELIM}])` },
          ...include('word'),
        ],
      },
    ],
  },

  // -- simple commands --
  'command-name': {
    patterns: [
      {
        // Here `<` and `>` compare instead of redirecting.
        match:
          `\\G(where)((?:[ \\t]+${SIMPLE_WORD}[ \\t]*(?:[<>]=?|(?<=[ \\t])(?:[!=]?=|contains)(?=[ \\t]))[ \\t]*` +
          `${SIMPLE_WORD}(?:[ \\t]+(?:and|or)(?=[ \\t]))?)+)`,
        captures: {
          1: { name: 'support.function.builtin.ish' },
          2: {
            patterns: [
              { name: 'keyword.operator.word.ish', match: word('and', 'or', 'contains') },
              { name: 'keyword.operator.comparison.ish', match: '[<>]=?|[!=]?=' },
              ...include('number', 'word'),
            ],
          },
        },
      },
      {
        match: `\\G(export|alias)[ \\t]+(${NAME})(=)?(?=[^${DELIM}]|${WORD_END})`,
        captures: caps({
          1: 'support.function.builtin.ish',
          2: 'variable.other.assignment.ish',
          3: 'keyword.operator.assignment.ish',
        }),
      },
      {
        name: 'support.function.builtin.ish',
        match: `\\G(?:${builtins().map(escapeRe).join('|')})${WORD_END}`,
      },
      { name: 'entity.name.function.call.ish', match: `\\G[^${DELIM}"'$\\\\*?\\[\\]~]+` },
    ],
  },
  arguments: {
    patterns: [
      ...include('comment', 'line-continuation', 'redirect'),
      { name: 'support.function.builtin.ish', match: `(?<=\\s)\\]${WORD_END}` },
      { name: 'keyword.operator.comparison.ish', match: word('=', '==', '!=') },
      {
        name: 'constant.other.option.ish',
        match: `${WORD_START}(?:--?[A-Za-z?][A-Za-z0-9_-]*|--${WORD_END})`,
      },
      ...include('number', 'word'),
    ],
  },
  number: { name: 'constant.numeric.ish', match: `${WORD_START}-?[0-9]+(?:\\.[0-9]+)?${WORD_END}` },

  // -- words --
  word: {
    patterns: [
      ...include('single-quoted', 'double-quoted', 'expansion'),
      { name: 'constant.character.escape.ish', match: '\\\\.' },
      { name: 'keyword.operator.tilde.ish', match: `${WORD_START}~(?=/|[${DELIM}])` },
      ...include('glob'),
    ],
  },
  glob: {
    patterns: [
      {
        // `@(a|b)`; blanks and `|` belong to it.
        begin: '[@?*+!]\\((?=[^)\\n]*\\))',
        beginCaptures: caps({ 0: 'keyword.operator.glob.ish' }),
        end: '\\)|$',
        endCaptures: caps({ 0: 'keyword.operator.glob.ish' }),
        patterns: [{ name: 'keyword.operator.glob.ish', match: '\\|' }, ...include('word')],
      },
      { name: 'keyword.operator.glob.ish', match: '\\*+|\\?' },
      { name: 'constant.other.character-class.ish', match: `\\[[!^]?[^${DELIM}\\]"'$]+\\]` },
    ],
  },
  'single-quoted': {
    name: 'string.quoted.single.ish',
    begin: "'",
    end: "'",
    beginCaptures: caps({ 0: 'punctuation.definition.string.begin.ish' }),
    endCaptures: caps({ 0: 'punctuation.definition.string.end.ish' }),
  },
  'double-quoted': {
    name: 'string.quoted.double.ish',
    begin: '"',
    end: '"',
    beginCaptures: caps({ 0: 'punctuation.definition.string.begin.ish' }),
    endCaptures: caps({ 0: 'punctuation.definition.string.end.ish' }),
    patterns: include('quoted-text'),
  },
  'quoted-text': {
    patterns: [
      { name: 'constant.character.escape.ish', match: '\\\\["\\\\$`\\n]' },
      ...include('expansion-in-quotes'),
    ],
  },

  // -- expansions --
  expansion: {
    patterns: include('arithmetic', 'substitution', 'braced', 'braced-text', 'braced-replace', 'variable'),
  },
  'expansion-in-quotes': {
    patterns: include(
      'arithmetic', 'substitution', 'braced', 'braced-text-in-quotes', 'braced-replace-in-quotes', 'variable',
    ),
  },
  variable: {
    name: 'variable.other.ish',
    match: `(\\$)(?:${NAME}|[0-9?$#@*])`,
    captures: caps({ 1: 'punctuation.definition.variable.ish' }),
  },
  substitution: {
    name: 'meta.substitution.ish',
    begin: '\\$\\(',
    end: '\\)',
    beginCaptures: caps({ 0: 'punctuation.section.substitution.begin.ish' }),
    endCaptures: caps({ 0: 'punctuation.section.substitution.end.ish' }),
    patterns: include('statements-top'),
  },
  arithmetic: {
    name: 'meta.arithmetic.ish',
    // Not `$((cmd) | cmd)`, a substitution whose command starts with `(`.
    begin: '\\$\\(\\((?!((?:[^()\\n]|\\(\\g<1>\\))*)\\)(?!\\)))',
    end: '\\)\\)',
    beginCaptures: caps({ 0: 'punctuation.section.arithmetic.begin.ish' }),
    endCaptures: caps({ 0: 'punctuation.section.arithmetic.end.ish' }),
    patterns: include('arithmetic-expression'),
  },
  'arithmetic-expression': {
    patterns: [
      { begin: '\\(', end: '\\)', patterns: include('arithmetic-expression') },
      ...include('expansion'),
      { name: 'constant.numeric.ish', match: '\\b(?:[0-9]+#[0-9A-Za-z@_]+|0[xX][0-9A-Fa-f]+|[0-9]+)\\b' },
      { name: 'variable.other.ish', match: NAME },
      { name: 'keyword.operator.arithmetic.ish', match: '<<|>>|[<>=!]=|&&|\\|\\||[-+*/%<>!~&|^?:]' },
    ],
  },

  // `${...}`; `parse_braced` in the lexer lists the forms.
  braced: {
    patterns: [
      {
        name: 'meta.expansion.ish variable.other.ish',
        match: `(\\$\\{)(?:(#)(?=${PARAM}\\}))?${PARAM}(\\})`,
        captures: caps({
          1: 'punctuation.definition.variable.ish',
          2: 'keyword.operator.expansion.ish',
          3: 'punctuation.definition.variable.ish',
        }),
      },
      bracedRule(`(\\[)(?![@*]\\])`, include('index-end', 'arithmetic-expression')),
      bracedRule('(##?|%%?)', include('word')),
    ],
  },
  'index-end': { name: 'keyword.operator.expansion.ish', match: '\\](?=\\})' },
  'braced-text': bracedRule('(:[-=+])', include('word')),
  // Between double quotes a `'` is an ordinary character, but patterns keep
  // their own quoting.
  'braced-text-in-quotes': bracedRule('(:[-=+])', include('double-quoted', 'quoted-text')),
  'braced-replace': bracedRule('(//?)', [replacement(include('word')), ...include('word')]),
  'braced-replace-in-quotes': bracedRule('(//?)', [
    replacement(include('double-quoted', 'quoted-text')),
    ...include('word'),
  ]),
});

function bracedRule(operator, patterns) {
  return {
    name: 'meta.expansion.ish',
    begin: `(\\$\\{)(${PARAM})${operator}`,
    end: '\\}',
    beginCaptures: caps({
      1: 'punctuation.definition.variable.ish',
      2: 'variable.other.ish',
      3: 'keyword.operator.expansion.ish',
    }),
    endCaptures: caps({ 0: 'punctuation.definition.variable.ish' }),
    patterns,
  };
}

/** The part of `${name/pattern/text}` from the second slash on. */
function replacement(patterns) {
  return {
    begin: '/',
    beginCaptures: caps({ 0: 'keyword.operator.expansion.ish' }),
    end: '(?=\\})',
    patterns,
  };
}

const grammar = {
  $schema: 'https://raw.githubusercontent.com/martinring/tmlanguage/master/tmlanguage.json',
  name: 'IntentShell',
  scopeName: 'source.ish',
  fileTypes: ['ish'],
  patterns: include('intent', 'statements-top'),
  injections: {
    'L:meta.substitution.ish - (meta.substitution.ish string) - (meta.substitution.ish comment)': {
      patterns: include('comment-in-substitution'),
    },
  },
  repository,
};

const out = path.join(root, 'syntaxes');
fs.mkdirSync(out, { recursive: true });
fs.writeFileSync(path.join(out, 'ish.tmLanguage.json'), `${JSON.stringify(grammar, null, 2)}\n`);
