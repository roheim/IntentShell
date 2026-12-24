# Security policy

## Supported versions

| Version | Supported |
| ------- | --------- |
| 0.8.x   | yes       |
| < 0.8   | no        |

## Reporting a vulnerability

Please do **not** open a public issue or pull request for an unfixed
vulnerability. Report it privately through GitHub's
["Report a vulnerability"](https://github.com/roheim/IntentShell/security/advisories/new)
button on the repository's Security tab. The template in
[`.github/VULNERABILITY_REPORT.yml`](.github/VULNERABILITY_REPORT.yml) lists the
details that help (version, platform, reproduction steps, impact).

You can expect an acknowledgement within a few days. Fixes are released as a
patch version and credited in the release notes unless you prefer otherwise.

## Scope

In scope: command execution or privilege problems in `ish`, bypasses of the
risk/confirmation layer for commands it should flag, snapshot/undo data loss or
tampering, leaking API keys used by the AI providers (`ai chat` and `?`
planning), and `ai chat` sending logs, services or connections without the
user's yes or differently from what it showed.

Out of scope: the shell running commands you typed (that is its job), and
output of a live LLM provider that you chose to trust.
