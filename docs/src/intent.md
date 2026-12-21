# The intent bar

The intent bar turns a goal written in plain English into a concrete shell
command. `ish` shows the command with its risk level and an explanation, and
runs it only after you agree.

Planning works **without a network**: a deterministic offline planner covers
common tasks. An optional language-model provider handles everything else.

## Asking

| You type | Meaning |
|---|---|
| `? GOAL` | plan `GOAL`. The `?` must be followed by a space, or be the whole line. |
| `ai ask GOAL` | the same, as a builtin |
| plain English | planned automatically if the line is not a command; see [Automatic detection](#automatic-detection) |

```console
~ ↺ ❯ ? find rust files larger than 10kb

✦ Intent Plan [offline]  ● SAFE
  $ find . -type f -not -path '*/.git/*' -name '*.rs' -size +10k
  Searches recursively for files matching your criteria.
  alt: files
  [Enter] run  [d] dry-run  [e] edit  [?] explain  [q] cancel ›
```

The header names the source of the plan (`offline`, `openai`, `anthropic`,
`ollama` or `custom`) and the risk level, and notes when the command is
undoable. Reasons for a CAUTION or DANGEROUS rating appear under the
explanation.

### Your choices

| Key | Effect |
|---|---|
| `Enter` | run the command (not accepted for DANGEROUS plans) |
| `y`, `yes`, `run` | run it. DANGEROUS plans show `[y] run (dangerous!)` and need this. |
| `d` | show a [dry run](safety.md#dry-run), then ask again |
| `?` | show an [explanation](safety.md#explain), then ask again |
| `e` | type a replacement command; it is re-assessed |
| `q`, `n`, `no`, `cancel` | do nothing |

A command that you run goes through the normal evaluator, so
[automatic snapshots](snapshots.md) cover it and `undo` can roll it back.

In scripts, with `ish -c` and with piped input, the plan is printed with
`(non-interactive mode: not executing automatically)` and nothing runs.

## The offline planner

The planner matches keywords in your request. The first matching rule wins.

| Rule | Examples | Result |
|---|---|---|
| Undo | `? undo`, `? revert last change` | `undo` |
| Ports | `? what is running on port 3000`, `? kill the process on port 3000` | `lsof -i :3000` (Linux: `ss -tulpn \| grep :3000 \|\| lsof -i :3000`); with kill, stop, free or close: `lsof -ti :3000 \| xargs kill` |
| Listening ports | `? show listening ports` | `ss -tulpn` (Linux), `lsof -iTCP -sTCP:LISTEN -n -P` (macOS) |
| Largest files or folders | `? show largest folders`, `? biggest files` | `du`-based listings of the 15 or 20 largest |
| Free space | `? how much disk space is left` | `df -h` |
| Git | `? show last 5 git commits`, `? git status`, `? list branches`, `? git soft reset`, `? git diff` | `git log --oneline --decorate -n 5`, `git status -sb`, `git branch -vv`, `git reset --soft HEAD~1`, `git diff` |
| Counting | `? count lines of rust code`, `? how many files are here` | `find ... \| xargs wc -l`, `find ... \| wc -l` |
| Finding files | `? find python files modified today`, `? find log files bigger than 1mb`, `? find empty files` | `find . -type f ... -name '*.py' -mtime -1` |
| Deleting files | `? find log files and delete them` | a `-print` preview, with the `-delete` form as the alternative |
| Searching text | `? search for TODO` | `grep -rn --exclude-dir=.git ... 'TODO' .` |
| Processes | `? show processes`, `? show processes using the most memory`, `? top cpu processes` | `procs`, `ps aux --sort=-%mem \| head -n 15`, `ps aux --sort=-%cpu \| head -n 15` |
| Archives | `? extract backup.tar.gz`, `? compress build` | `tar -xzvf backup.tar.gz`, `tar -czvf build.tar.gz build` |
| System | `? what is my ip`, `? what os is this` | `curl -s https://ifconfig.me`, `uname -a` or `sw_vers` |
| This directory | `? what is here`, `? files here` | `files` |
| Snapshot | `? take a snapshot` | `snap save checkpoint` |

It understands extensions for Rust, Python, JavaScript, TypeScript, Go, JSON,
YAML, TOML, Markdown, logs, text, HTML, CSS, shell, C, C++, Swift, SQL and CSV,
and sizes with the unit attached to the number (`10kb`, `500m`, `2g`, `100b`)
after a word such as larger, bigger, over, smaller or under. The word `5 MB`
with a space is not recognized.

When nothing matches, you get:

```text
✦ Couldn't map "tell me a joke" with the offline planner. Set OPENAI_API_KEY,
ANTHROPIC_API_KEY, or OLLAMA_HOST for full AI planning (see `ai status`).
```

## Language-model providers

With a provider configured, the planner asks it first and uses its answer. If
the call fails or the reply cannot be used, the offline planner takes over.
The provider is asked for one safe command as JSON (`command`, `explanation`,
`alternatives`). Whatever it returns gets the same risk assessment as any other
command and is never run without your confirmation.

**What is sent:** the goal you typed, the operating system name (macOS or
Linux) and your current directory, with the home directory shortened to `~`.
File contents, command output and environment variables are not sent. Requests
are made with `curl`, which must be installed, with a 12-second timeout.

| Provider | Needs | Default model |
|---|---|---|
| `openai` | `OPENAI_API_KEY`, or `INTENTSHELL_LLM_URL` for an OpenAI-compatible server | `gpt-4o-mini` |
| `anthropic` | `ANTHROPIC_API_KEY` | `claude-3-5-haiku-latest` |
| `ollama` | a running Ollama server at `OLLAMA_HOST` (default `http://127.0.0.1:11434`) | `qwen2.5-coder:7b` |
| `offline` | nothing; never uses the network | n/a |
| `auto` (default) | the first of: custom URL, OpenAI key, Anthropic key, `OLLAMA_HOST`; otherwise offline | n/a |

The default model names are those compiled into this release. Providers retire
models, so set one you know works with `INTENTSHELL_LLM_MODEL` or `ai model
NAME`.

```console
$ ai status
✦ active provider: offline  —  Offline planner active (set OPENAI_API_KEY, ANTHROPIC_API_KEY, or OLLAMA_HOST for LLM)
  auto-intent: ON  (toggle with `ai auto on|off`)
$ ai provider ollama
✦ LLM provider set to 'ollama'
$ ai model llama3.1
✦ LLM model set to 'llama3.1'
```

If the chosen provider lacks its key, `ai status` says the offline planner is
being used. To make the choice permanent, put the `ai` commands in
[`config.intentshell`](configuration.md#startup-files).

## Automatic detection

A line that is not a command is planned automatically when **all** of these
hold:

- automatic intent is on (`INTENTSHELL_AUTO_INTENT`, `ai auto on|off`);
- the first word is not an alias, function, builtin or executable in `$PATH`;
- the line has no redirection and no assignment, and contains none of `|`, `>`,
  `<`, `;`, `&&` or `=`;
- it has at least two words; and
- the first word is one of: `find`, `search`, `show`, `list`, `get`, `check`,
  `count`, `how`, `what`, `where`, `which`, `who`, `kill`, `stop`, `delete`,
  `remove`, `clean`, `create`, `make`, `compress`, `archive`, `extract`,
  `unzip`, `untar`, `rename`, `move`, `copy`, `sort`, `disk`, `free`, `port`,
  `ports`, `largest`, `biggest`, `newest`, `oldest`, `recent`, `undo`,
  `revert`, `size`, `open`, `listen`, `listening`, `git`, `branch`,
  `branches`, `compare`, `diff`, `watch`, `tail`, `follow`, `download`, `fetch`,
  `tell`, `help`, `explain`, `run`, `build`, `test`, `my`, `all`.

Many of those words are real programs. `find rust files` runs `find(1)` and
fails, because `find` exists; `show largest folders` is planned, because `show`
is not a program. When in doubt, start with `?`.

A line that does not qualify gets the usual `command not found` error (status
127) with a hint to use `?`.
