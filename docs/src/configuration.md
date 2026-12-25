# Configuration

`ish` has no configuration language of its own. You configure it with:

1. **Environment variables**, read once when the shell starts.
2. **Startup files**, which are ordinary `ish` scripts.
3. **Builtins** such as `snap` and `ai`, which change a setting for the running
   shell.

To make a builtin-based setting permanent, put the command in a startup file.

## Startup files

Before the first command, `ish` runs these files in this order, if they exist:

| Order | File | Runs for |
|---|---|---|
| 0 | `/etc/ish/config.intentshell` (`%ProgramData%\\ish\\config.intentshell` on Windows), system-wide | every run |
| 1 | `~/.intentshellrc` (older name, still read) | every run |
| 2 | `$INTENTSHELL_HOME/config.intentshell` (by default `~/.intentshell/config.intentshell`) | every run |
| 3 | `/etc/profile`, then `~/.ish_profile`, or if that does not exist `~/.profile` (on Windows only `~/.ish_profile`) | interactive login shells |
| 4 | `~/.ishrc`, or if that does not exist `$XDG_CONFIG_HOME/ish/ishrc` (by default `~/.config/ish/ishrc`) | interactive shells |

Modules turned on with `module enable` load between steps 2 and 3, system-wide list (`/etc/ish/modules.enabled`) first (see [Modules](modules.md)).

A later file wins, so `~/.ishrc` can override anything set earlier. "Every run"
means the interactive shell, `ish -c`, `ish script` and piped input. A login
shell is one started with `--login` / `-l`, or by `login` or a terminal that
prefixes its name with `-`. On Windows `~` is `%USERPROFILE%`.

Put aliases, helper functions and other things you only want while
typing into `~/.ishrc`. Put settings that scripts should also see into
`config.intentshell`.

Four flags change this. They must come before `-c` or the script name:

| Flag | Effect |
|---|---|
| `--norc` | Read no startup files at all. |
| `--rcfile FILE` | Run `FILE` in place of `~/.ishrc` and the XDG file. Because you asked for it, it also runs for `-c`, scripts and piped input. |
| `--login`, `-l` | Act as a login shell (adds the files of step 3 when interactive). |
| `--sh` | Turn on [`set -o sh`](language/sh-mode.md) after the startup files. |

`/etc/profile` and `~/.profile` are written for `sh`, so they run
[with its rules](language/sh-mode.md#the-profile-files-of-the-system).

The `rc` builtin lists every file that was considered and whether it was loaded
(`rc --json` for scripts).

Startup files are not read for `--explain` and `--dry-run`, and `ish check` only
looks up the names they define. A missing file is
ignored (except one named with `--rcfile`, which is reported). An error inside
one is reported but does not stop the shell.

Because the "every run" files also run before scripts and `ish -c`, anything
they print shows up in the output of those too. Silence noisy builtins with
`> /dev/null`:

```ish
# ~/.intentshell/config.intentshell

# Use a local model for the intent bar
ai provider ollama > /dev/null
ai model qwen2.5-coder:7b > /dev/null

# Aliases
alias gs='git status -sb'
alias ..='cd ..'

# Helper functions
fn mkcd(dir)
  mkdir -p $dir && cd $dir
end

# Uncomment to start every session without automatic snapshots
# snap off > /dev/null
```

> **`INTENTSHELL_*` variables can be exported in a startup file too.** They take
> effect at that line, except `INTENTSHELL_HOME`, which the shell needs before
> it can find the file. A builtin further down wins over the variable, and an
> `export` further down wins over the builtin. Outside startup files, exporting
> one changes only the shells that are started later.

## Environment variables

| Variable | Meaning | Default |
|---|---|---|
| `INTENTSHELL_HOME` | Directory for history, snapshots and `config.intentshell`. Created if missing. | `~/.intentshell` |
| `INTENTSHELL_AUTO_SNAP` | Automatic pre-change snapshots. `0`, `false` and `off` (any case) turn them off; anything else leaves them on. | on |
| `INTENTSHELL_SNAP_MAX_MB` | Largest total size of the files saved by one transaction or snapshot, in MB. Non-numbers are ignored. | `50` |
| `INTENTSHELL_AUTO_INTENT` | Plan unknown natural-language input automatically. Only `0` and `false` (any case) turn it off. | on |
| `INTENTSHELL_LLM_PROVIDER` | `auto`, `openai`, `anthropic`, `gemini`, `kimi`, `deepseek`, `ollama` or `offline`. | `auto` |
| `INTENTSHELL_LLM_MODEL` | Model name for the active provider. Empty means the provider's default. | provider default |
| `INTENTSHELL_LLM_URL` | Full URL of an OpenAI-compatible chat completions endpoint. | unset |
| `OPENAI_API_KEY` | API key for OpenAI (also sent to `INTENTSHELL_LLM_URL`, if set). | unset |
| `ANTHROPIC_API_KEY` | API key for the Anthropic Messages API. | unset |
| `GEMINI_API_KEY`, `MOONSHOT_API_KEY`, `DEEPSEEK_API_KEY` | API keys for Gemini, Kimi and DeepSeek. | unset |
| `OLLAMA_HOST` | Base URL of an Ollama server. | `http://127.0.0.1:11434` when the `ollama` provider is chosen |
| `INTENTSHELL_THEME` | Color theme: `default`, `dracula`, `nord`, `solarized-dark`, `solarized-light`, `gruvbox`, `monokai`, `tokyo-night`, `catppuccin` or `one-dark`. Unknown names are ignored. | `default` |
| `ISH_EVENT_FILE` | Set by the shell for [native modules](modules.md#native-binary-modules): a file the module appends events and `!` script lines to. Not meant to be set by hand. | set per call |
| `INTENTSHELL_MODULE_PATH` | Extra directories to search for [modules](modules.md), after the per-user directories and before the system-wide ones. Colon-separated (semicolon on Windows). | unset |
| `INTENTSHELL_INFO_SAMPLE_MS` | Sampling interval in milliseconds (20 to 5000) of the rate-based `info` providers `cpuperf`, `diskio` and `network`. | 250 |
| `INTENTSHELL_MODULES` | Set to `0`, `false` or `off` to skip auto-loading enabled modules for this run. | on |
| `INTENTSHELL_LOG` | `off`, `0`, `false` or `no` turns off the [activity log](logging.md). | on |
| `HOMEBREW_PREFIX` | Where Homebrew is, to register the log with its `logrotate` (macOS). `/opt/homebrew` and `/usr/local` are tried too. | set by Homebrew |
| `SUDO_USER` | Read, not set: recorded in the log as `sudo_user=` when `ish` runs through `sudo`. | set by `sudo` |
| `NO_COLOR` | If set, never use colors. Colors are also off when output is not a terminal. | unset |

`HOME` (for `~`, the default state directory and the startup files; `USERPROFILE`
on Windows), `OLDPWD` (for `~-` and `cd -`), `XDG_CONFIG_HOME` (for `ish/ishrc`) and `PATH` are read as usual.

> **Keys and custom URLs.** With `INTENTSHELL_LLM_URL` set, the `auto` provider
> uses it first and sends `OPENAI_API_KEY` to it as a bearer token. Only point
> it at a server you trust with that key.

## Settings changed by builtins

| Command | Effect | Environment equivalent |
|---|---|---|
| `snap on` / `snap off` | Automatic snapshots on or off | `INTENTSHELL_AUTO_SNAP` |
| `ai provider NAME` | Intent provider (`auto`, `openai`, `anthropic`, `gemini`, `kimi`, `deepseek`, `ollama` or `offline`) | `INTENTSHELL_LLM_PROVIDER` |
| `ai model NAME` | Model name | `INTENTSHELL_LLM_MODEL` |
| `ai auto on` / `ai auto off` | Automatic detection of natural language | `INTENTSHELL_AUTO_INTENT` |
| `theme NAME` | Color theme | `INTENTSHELL_THEME` |
| `alias`, `unalias`, `export`, `set` | Aliases and variables | |

There is no builtin for the snapshot size limit or the custom endpoint URL. The
endpoint, models, timeout and API key sources can be set in
[`ai.conf`](ai.md#the-settings-file).

## Color themes

`ish` ships ten themes. `default` leaves your terminal's own ANSI colors
alone; the others replace the 14 standard foreground colors with a fixed
palette, so the prompt, syntax highlighting, risk labels, `explain` output and
tables all change together.

| Theme | Style |
|---|---|
| `default` | Your terminal's colors |
| `dracula` | Purple and pink on dark |
| `nord` | Cool arctic blues |
| `solarized-dark` | Solarized on dark |
| `solarized-light` | Solarized for light backgrounds |
| `gruvbox` | Warm retro earth tones |
| `monokai` | Vivid neon on charcoal |
| `tokyo-night` | Deep indigo city lights |
| `catppuccin` | Catppuccin Mocha pastels |
| `one-dark` | Atom One Dark |

Run `theme` to list them, `theme NAME` to switch for this session, and
`theme preview NAME` to see a sample without switching. To keep a choice, set
`INTENTSHELL_THEME=nord` in your environment or add `theme nord` to
`config.intentshell`. Themes use 24-bit color when `COLORTERM` is `truecolor`
or `24bit` and the 256-color palette otherwise. `NO_COLOR` and non-terminal
output still turn colors off entirely.

## Named connections

SSH hosts and database connections are data in `connections.conf`, not in the
startup files. See [Named connections](connections.md).

## AI providers

The provider, models and where to find API keys are data in `ai.conf`. See
[Using AI](ai.md#the-settings-file).

## The state directory

Everything `ish` keeps lives in `$INTENTSHELL_HOME`:

```text
~/.intentshell/
├── config.intentshell        startup script
├── connections.conf          named connections
├── ai.conf                   AI provider settings
├── history                   one JSON object per line
├── logs/                     activity log
└── store/
    ├── blobs/ab/abcdef…      saved file contents, named by SHA-256
    └── tx/tx-0001.json       one record per transaction or snapshot
```

A history line looks like this:

```json
{"timestamp":1797873003,"command":"ls -la","cwd":"/home/me","exit_code":0}
```

Nothing in the directory is removed automatically. See
[Snapshots and undo](snapshots.md#the-store) for how to reclaim space.

To run with a throw-away state directory, for example in tests:

```console
$ INTENTSHELL_HOME=$(mktemp -d) ish tests/features.ish
```
