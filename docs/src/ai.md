# Using AI

`ish` can use a language model in two ways:

- **`ai chat`** answers a question, about anything or about text you pipe in.
- **`? GOAL`** (or `ai ask GOAL`) turns a goal into a command, which you then
  confirm. This is [the intent bar](intent.md), and it also works without AI.

AI is optional and off until you set up a provider. Requests are made with
`curl`, which must be installed.

| Provider | Name in `ish` | Key variable | Get a key | Default model |
|---|---|---|---|---|
| ChatGPT's models (OpenAI) | `openai` or `chatgpt` | `OPENAI_API_KEY` | [OpenAI dashboard](https://platform.openai.com/api-keys) | `gpt-6-luna` |
| Claude (Anthropic) | `anthropic` or `claude` | `ANTHROPIC_API_KEY` | [Claude Console](https://platform.claude.com/) | `claude-haiku-5-5` |
| Gemini (Google) | `gemini` or `google` | `GEMINI_API_KEY` | [Google AI Studio](https://aistudio.google.com/apikey) | `gemini-3.8-flash` |
| Kimi (Moonshot AI) | `kimi` or `moonshot` | `MOONSHOT_API_KEY` | [Kimi platform](https://platform.kimi.ai/) | `kimi-k3.1-pro` |
| DeepSeek | `deepseek` | `DEEPSEEK_API_KEY` | [DeepSeek platform](https://platform.deepseek.com/) | `deepseek-flash` |
| Ollama, on your own machine | `ollama` | none | not needed | `qwen2.5-coder:7b` |

[Any other server](#another-openai-compatible-server) that speaks the OpenAI
chat completions protocol works too.

## Setting up

### The short way

If you already have a key in your environment, you are done:

```console
$ export ANTHROPIC_API_KEY=...      # or another variable from the table
$ ish
~ ↺ ❯ ai test
asking claude-haiku-5-5 (anthropic) ...
✓ anthropic answered in 0.9s: OK
```

`ai test` sends one tiny request and shows the error if it fails. Put the
`export` in your login shell's profile, not in an `ish` file you share.

### With a settings file

`ai setup PROVIDER` writes a commented `~/.intentshell/ai.conf`, which only you
can read. It never overwrites an existing file.

```console
$ ai setup anthropic
$ ai status
$ ai test
```

**The key itself never goes in `ai.conf`.** Point to it with one of these:

| Setting | The key is |
|---|---|
| `key_file = PATH` | the contents of a file that only you can read (`chmod 600`) |
| `key_command = COMMAND` | what the command prints, for a keychain or password manager |
| `key_env = NAME` | in the environment variable `NAME` |

Without any of them, the provider's variable from the table is used.

### Example: a key in the macOS keychain

This works the same for every provider; put its name in place of `anthropic`.

```console
$ security add-generic-password -a "$USER" -s ish-anthropic -w
```

macOS asks for the key, so it does not end up in your history. Then in
`ai.conf`:

```ini
provider = anthropic

[anthropic]
key_command = security find-generic-password -s ish-anthropic -w
```

### Example: a key in a private file

Save the key with an editor in `~/.intentshell/openai.key` and run
`chmod 600 ~/.intentshell/openai.key`. Then:

```ini
provider = openai

[openai]
key_file = ~/.intentshell/openai.key
```

### ChatGPT

`ish` uses the models behind ChatGPT through the OpenAI API, so it needs an
OpenAI API key. Signing in with a ChatGPT account is not supported, and `ish`
does not see your ChatGPT conversations. API use is paid for separately from a
ChatGPT subscription, although [some subscriptions include API
credits](https://help.openai.com/en/articles/20001626-api-credits-benefit-for-eligible-chatgpt-subscriptions).

```console
$ ai setup chatgpt      # the same as: ai setup openai
$ export OPENAI_API_KEY=...
$ ai test
```

### Several providers

Set up as many as you like, choose the usual one with `provider`, and switch
for a session with `ai provider`:

```ini
provider = gemini

[gemini]
key_file = ~/.intentshell/gemini.key

[deepseek]
key_file = ~/.intentshell/deepseek.key
model = deepseek-v4-pro
```

```console
$ git diff | ai chat "review this"
$ ai provider deepseek
$ git diff | ai chat "review this"
```

Each key is only sent to its own provider.

### Ollama: local, no key

Nothing leaves your machine. Install [Ollama](https://ollama.com/), then:

```console
$ ollama pull qwen2.5-coder:7b
$ ai setup ollama
$ ai test
```

To use another model or machine:

```ini
provider = ollama

[ollama]
model = llama3.1
url = http://192.168.1.20:11434
```

### Another OpenAI-compatible server

Give the full URL of its chat completions endpoint (LM Studio, vLLM, a company
gateway and so on). `ai status` calls this provider `custom`.

```ini
provider = openai

[openai]
url = http://localhost:1234/v1/chat/completions
model = my-model
key_env = MY_SERVER_KEY
```

> If `url` is set and no key setting is, `OPENAI_API_KEY` is sent to that
> server when the variable is set. Set `key_env`, `key_file` or `key_command`
> to send a different key.

## Asking questions

```console
~ ↺ ❯ ai chat how do I list the files inside a tar archive
```

Quote the prompt if it contains characters the shell would interpret, such as
`?`, `*`, `'` or `|`.

Pipe or redirect text in to ask about it:

```ish
cargo build 2>&1 | ai chat "why does this fail?"
git diff | ai chat "write a commit message for this change"
ai chat "summarize this" < notes.txt
```

Up to 100 KB of input is sent; anything after that is cut, with a message.

In a script, the reply goes to standard output and the exit status is 1 if
there was none:

```ish
summary=$(git log --oneline -n 20 | ai chat "summarize in one line")
echo "$summary"
```

When `ish` itself is at the receiving end of a pipe, add `-` to read its
standard input: `cat log | ish -c 'ai chat - "what went wrong?"'`.

### A conversation

`ai chat` with nothing else starts a conversation in the interactive shell. The
model remembers the last few exchanges until you leave with `exit` or `Ctrl+D`.

### Questions about your own setup

In the interactive shell, `ai chat` can look at your logs, services and
connections, but only when you say yes. Ask a question that depends on them,
and the model can ask to see what it needs:

```console
~ ↺ ❯ ai chat "why did my last command fail?"
✦ This would be sent to anthropic at https://api.anthropic.com:
  │ <setup topic="logs">
  │ 2026-12-24T08:39:12Z info ish[30842] user=alice: command status=1 cwd="/w" cmd="mysql -p*** app"
  │ </setup>
  Recognized passwords and keys are replaced by ***. Check for others.
  Send it? [y/N] ›
```

You see the exact text and where it would go. Only `y` or `yes` sends it.
After any other answer the model is told that you declined, and it answers
without the data. It may come back with a request for other data, which you are
asked about again, at most three times per question.

To offer something yourself, name it with `--with`; you are still shown it and
asked:

```console
$ ai chat --with services "is anything broken?"
$ ai chat --with logs,connections "which database did I use last?"
$ ai chat --with log:nginx "why does it not start?"
```

| Topic | What it holds |
|---|---|
| `logs` | the last 60 lines of your [activity log](logging.md): commands, directories, exit statuses |
| `services` | failed and running services from the [services module](services.md) if it is loaded, else the failed services that `info services` lists |
| `connections` | type, name, host, port, user, database, jump host and TLS mode of your [connections](connections.md) |
| `log:NAME` | the last 50 log lines of service `NAME`; needs the services module |

Each topic is cut to 12 KB and long lines are shortened.

**Passwords and keys** are taken out before you are shown the text:

- where a connection's password or key file is stored is never included;
- the values of variables with names like `PASSWORD`, `TOKEN` or `..._KEY`, of
  `password_env` and `password_file`, and of the AI key are removed wherever
  they appear. A `password_command` or `key_command` is not run for this, so
  those values are not known;
- so is anything that looks like a secret: `password=...`, `mysql -p...`,
  passwords in URLs, `Authorization` headers, private keys, the usual API key
  formats and long random strings.

This hides too much rather than too little, but no filter recognizes every
secret. Read the text before you say yes.

**In a script nothing extra is sent**, because nobody can agree to it. The same
goes for `ish -c`, `$(...)`, background jobs and when error output is
redirected. The model is not offered anything there, and `--with` prints a
message and sends only your question.

In a conversation, data you agreed to stays part of it and is sent again with
each of the next few questions, like everything else in the conversation.

### Replies are only text

`ai chat` never runs anything. To get a command you can run, use
[`? GOAL`](intent.md): it shows the command with its risk level and waits for
your answer. Models make mistakes, so read a command before you accept it.

## All `ai` commands

| Command | Effect |
|---|---|
| `ai`, `ai status` | the provider, model, endpoint and where the key comes from (never the key), and which settings files were read |
| `ai setup [PROVIDER]` | write a starter `ai.conf` |
| `ai test` | send a tiny request and report the result |
| `ai chat [-] [--with TOPICS] [PROMPT...]` | ask a question, with any piped input; with neither, start a conversation. `--with` offers [data about your setup](#questions-about-your-own-setup) |
| `ai ask GOAL...` | plan a command, same as `? GOAL` |
| `ai provider [NAME]` | show or set the provider for this session |
| `ai model [NAME]` | show or set the model for this session |
| `ai auto [on\|off]` | [automatic detection](intent.md#automatic-detection) of plain English |

## The settings file

`ish` reads `/etc/ish/ai.conf` (`%ProgramData%\ish\ai.conf` on Windows), for
everyone on the machine, and then `$INTENTSHELL_HOME/ai.conf`, whose settings
win. A file that anyone can write to is refused.

| Where | Setting | Meaning | Default |
|---|---|---|---|
| top | `provider` | `auto`, `offline` or a provider name | `auto` |
| top | `timeout` | seconds to wait for a reply, 1 to 600 | `60` |
| `[PROVIDER]`, such as `[gemini]` | `model` | model name | see [the table](#using-ai) |
| same | `url` | endpoint; for Ollama the server's base URL | the provider's own |
| same | `key_file`, `key_command`, `key_env` | where the key is; at most one | the usual variable |

Settings are looked up in this order, first match first:

1. `ai provider` and `ai model` in the session or a startup file;
2. the variables `INTENTSHELL_LLM_PROVIDER`, `INTENTSHELL_LLM_MODEL`,
   `INTENTSHELL_LLM_URL` (OpenAI only) and `OLLAMA_HOST`;
3. your `ai.conf`, then the system one;
4. the defaults.

Keys are the exception: a key setting in `ai.conf` wins over the provider's
variable, such as `OPENAI_API_KEY`.

With `auto`, the first provider that is configured is used, in the order of the
table at the top: a custom OpenAI URL or an OpenAI key, then a key for
Anthropic, Gemini, Kimi or DeepSeek, then Ollama (`OLLAMA_HOST`, or a `url` or
`model` under `[ollama]`).

Providers retire models. If `ai test` reports an unknown model, set `model` to
a current one.

## Privacy and cost

- **`ai chat` sends** your prompt, any text you pipe in, the operating system
  name and the current directory (home shortened to `~`). Check what you pipe:
  logs and configuration files often contain secrets, and piped text is sent
  as it is.
- **`? GOAL` sends** the goal, the operating system name and the current
  directory.
- **After you say yes**, `ai chat` also sends the [logs, services or
  connections](#questions-about-your-own-setup) it has just shown you.
- Nothing else is sent: no history, environment variables or files you did not
  pipe in.
- With a provider set, lines that are [detected as plain
  English](intent.md#automatic-detection) are sent too. `ai auto off` stops
  that.
- `ai provider offline`, or `provider = offline` in `ai.conf`, turns all
  requests off.
- API keys are not shown, logged or passed on a command line. The prompt is part
  of your command, so it is in the shell history and the
  [activity log](logging.md).
- Hosted providers charge for each request. Ollama is free to run.

## When it does not work

| Message | What to do |
|---|---|
| `no AI provider: no provider is configured` | set a key or run `ai setup` |
| `no AI provider: OPENAI_API_KEY is not set` | export the variable, or set `key_file` or `key_command` |
| `key_file ... can be read by others` | `chmod 600` the file |
| `... is world-writable; refusing to read it` | `chmod 600` the settings file |
| `AI request failed (...); using the offline planner` | `? GOAL` fell back; the reason is in the parentheses, and `ai test` repeats it |
| `curl: (7) Failed to connect` | start Ollama, or check `url` |
| `curl: (28) ... timed out` | raise `timeout`; a local model can be slow on its first request |
