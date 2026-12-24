# IntentShell for VS Code

Syntax colors for [IntentShell](https://github.com/roheim/IntentShell) scripts (`.ish`), plus
comment toggling, bracket matching, auto-closing quotes and indentation.

It colors blocks (`if`, `match`, `for`, `while`, `try`, `fn`), builtins, lists, `${...}` operators,
`$(...)` and `$((...))`, file patterns, redirections, and the comparisons in `where`. Reserved words
are colored only where they are reserved, so `echo done` is plain text.

Files it recognizes: `*.ish`, `.ishrc`, `.ish_profile`, `.intentshellrc`, `config.intentshell`, and
files that start with `#!/usr/bin/env ish`.

How to install it: [Editor support](https://github.com/roheim/IntentShell/blob/master/docs/src/editors.md).
