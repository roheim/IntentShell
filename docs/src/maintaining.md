# Maintaining this documentation

The documentation lives next to the code, in three places:

| What | Where |
|---|---|
| This book | `docs/src/*.md`, configured by `docs/book.toml` |
| Man pages | `man/*.1`, `man/*.5`, `man/*.7` |
| Quick start and command list | `README.md` |
| Module pages | `docs/src/<module>.md`, one per bundled module, plus the list in `SUMMARY.md` and `README.md` |
| Contributor and agent guidance | `AGENTS.md`, `CLAUDE.md`, `CONTRIBUTING.md`, `docs/src/development.md`, `docs/src/hooks.md` |

There is no generator: the book is hand-written Markdown, and the man pages are
hand-written roff. The two cover the same ground in different shapes.
`docs/check-docs.sh` guards against the cheapest kind of drift.

## Why mdBook

The book is built with [mdBook](https://rust-lang.github.io/mdBook/):

- It is a single static binary from the Rust ecosystem, which this project
  already uses: `cargo install mdbook`, or a release download. No Node, Ruby or
  Python is needed.
- Sources are plain Markdown that GitHub renders without any tooling, so the
  docs stay readable even where mdBook is not installed.
- It gives navigation, full-text search, themes and print output for free, and
  the result is a folder of static HTML that any web server or GitHub Pages can
  host.

Nothing in the build or the packages depends on mdBook. Only people who want
to render or publish the site need it.

## Build and preview

```console
$ cargo install mdbook --locked       # once
$ mdbook build docs                   # writes docs/book/
$ mdbook serve docs --open            # live preview at http://localhost:3000
```

`docs/book/` is a build product and is ignored by Git.

## Publish

`.github/workflows/docs.yml` (from `docs/github-workflow.yml.example`) runs
`docs/check-docs.sh` and builds the book on every pull request that touches
`docs/` or `man/`, and deploys it to GitHub Pages when `master` changes. It
needs *Settings → Pages → Source* set to *GitHub Actions* once. The resulting address is
`https://<owner>.github.io/IntentShell/`. Any static host works too: upload the
contents of `docs/book/`.

## Keeping it right

When you change behavior, update, in this order:

1. the code and its tests (`tests/features.ish` is the best place to pin down
   behavior that documentation depends on);
2. `README.md` for anything user-visible, as `CLAUDE.md` asks;
3. the relevant page of this book, and the matching man page.

Run the checker before committing:

```console
$ docs/check-docs.sh
```

It verifies that

- every builtin in `src/builtins.rs` (`BUILTINS`) is documented in the book and
  in `ish-builtins(7)`,
- every `INTENTSHELL_*` variable the code reads appears in the book and in the
  man pages,
- the version in each man page's `.TH` line matches `Cargo.toml`,
- every page listed in `SUMMARY.md` exists and every page in `src/` is listed,
- the man pages lint cleanly with `mandoc -Tlint` and `groff -ww`, when those are
  installed, and
- `mdbook build` succeeds, when it is installed.

The check does not read prose, so it cannot tell you that a sentence became
false. Whenever you edit a rule (a risk level, a planner keyword, a default),
search the book and the man pages for the old value.

## Conventions

- Examples must be real. Run them with `NO_COLOR=1` and paste the output, with
  `ish -c` for non-interactive ones. Say so when an example is abbreviated.
- Show interactive-only behavior (the `↺ saved` line, the choices at an intent
  plan) separately from script behavior, and say which is which.
- State limits and surprises plainly; [Differences from POSIX
  sh](limitations.md) is the place to collect them.
- Man pages use `man(7)` macros, ASCII where possible, and `\-` for hyphens
  and minus signs.
