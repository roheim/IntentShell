use std::env;
use std::io::{self, BufRead};

use serde::Deserialize;

use crate::ansi::{paint, BOLD, BRIGHT_CYAN, BRIGHT_MAGENTA, CYAN, DIM, GRAY, GREEN, RED, YELLOW};
use crate::dryrun::dryrun_command;
use crate::explain::explain_command;
use crate::risk::{assess_command, RiskLevel};
use crate::shell::Shell;

#[derive(Debug, Clone)]
pub struct IntentPlan {
    pub command: String,
    pub explanation: String,
    pub source: String, // "offline", "openai", "anthropic", "ollama", etc.
    pub alternatives: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ProviderStatus {
    pub active: String,
    pub details: String,
}

pub fn provider_status(shell: &Shell) -> ProviderStatus {
    let pref = shell.config.llm_provider.to_lowercase();
    let has_openai = env::var_os("OPENAI_API_KEY").is_some();
    let has_anthropic = env::var_os("ANTHROPIC_API_KEY").is_some();
    let has_custom = shell.config.llm_url.is_some();
    let has_ollama = env::var_os("OLLAMA_HOST").is_some();

    match pref.as_str() {
        "offline" => ProviderStatus {
            active: "offline".to_string(),
            details: "Deterministic local intent planner (no network calls)".to_string(),
        },
        "openai" => ProviderStatus {
            active: if has_openai || has_custom {
                "openai"
            } else {
                "offline"
            }
            .to_string(),
            details: if has_openai {
                format!(
                    "OpenAI API (model: {})",
                    shell.config.llm_model.as_deref().unwrap_or("gpt-4o-mini")
                )
            } else {
                "OPENAI_API_KEY not set — falling back to offline planner".to_string()
            },
        },
        "anthropic" => ProviderStatus {
            active: if has_anthropic {
                "anthropic"
            } else {
                "offline"
            }
            .to_string(),
            details: if has_anthropic {
                format!(
                    "Anthropic API (model: {})",
                    shell
                        .config
                        .llm_model
                        .as_deref()
                        .unwrap_or("claude-3-5-haiku-latest")
                )
            } else {
                "ANTHROPIC_API_KEY not set — falling back to offline planner".to_string()
            },
        },
        "ollama" => ProviderStatus {
            active: "ollama".to_string(),
            details: format!(
                "Ollama local ({}, model: {})",
                env::var("OLLAMA_HOST").unwrap_or_else(|_| "http://127.0.0.1:11434".to_string()),
                shell
                    .config
                    .llm_model
                    .as_deref()
                    .unwrap_or("qwen2.5-coder:7b")
            ),
        },
        _ => {
            if has_custom {
                ProviderStatus {
                    active: "custom".to_string(),
                    details: format!(
                        "Custom LLM URL: {}",
                        shell.config.llm_url.as_deref().unwrap_or("")
                    ),
                }
            } else if has_openai {
                ProviderStatus {
                    active: "openai".to_string(),
                    details: format!(
                        "OpenAI API (model: {})",
                        shell.config.llm_model.as_deref().unwrap_or("gpt-4o-mini")
                    ),
                }
            } else if has_anthropic {
                ProviderStatus {
                    active: "anthropic".to_string(),
                    details: format!(
                        "Anthropic API (model: {})",
                        shell
                            .config
                            .llm_model
                            .as_deref()
                            .unwrap_or("claude-3-5-haiku-latest")
                    ),
                }
            } else if has_ollama {
                ProviderStatus {
                    active: "ollama".to_string(),
                    details: format!(
                        "Ollama ({}, model: {})",
                        env::var("OLLAMA_HOST")
                            .unwrap_or_else(|_| "http://127.0.0.1:11434".to_string()),
                        shell
                            .config
                            .llm_model
                            .as_deref()
                            .unwrap_or("qwen2.5-coder:7b")
                    ),
                }
            } else {
                ProviderStatus {
                    active: "offline".to_string(),
                    details: "Offline planner active (set OPENAI_API_KEY, ANTHROPIC_API_KEY, or OLLAMA_HOST for LLM)".to_string(),
                }
            }
        }
    }
}

/// Heuristic: returns true when input looks like a natural-language request rather than a command.
pub fn looks_like_natural_language(input: &str) -> bool {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with("? ") || trimmed == "?" {
        return true;
    }
    // Contains typical shell operators -> treat as shell
    if trimmed.contains('|')
        || trimmed.contains('>')
        || trimmed.contains('<')
        || trimmed.contains(';')
        || trimmed.contains("&&")
        || trimmed.contains('=')
    {
        return false;
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.len() < 2 {
        return false;
    }
    let first = words[0].to_lowercase();
    let intent_starters = [
        "find",
        "search",
        "show",
        "list",
        "get",
        "check",
        "count",
        "how",
        "what",
        "where",
        "which",
        "who",
        "kill",
        "stop",
        "delete",
        "remove",
        "clean",
        "create",
        "make",
        "compress",
        "archive",
        "extract",
        "unzip",
        "untar",
        "rename",
        "move",
        "copy",
        "sort",
        "disk",
        "free",
        "port",
        "ports",
        "largest",
        "biggest",
        "newest",
        "oldest",
        "recent",
        "undo",
        "revert",
        "size",
        "open",
        "listen",
        "listening",
        "git",
        "branch",
        "branches",
        "compare",
        "diff",
        "watch",
        "tail",
        "follow",
        "download",
        "fetch",
        "tell",
        "help",
        "explain",
        "run",
        "build",
        "test",
        "my",
        "all",
    ];
    intent_starters.contains(&first.as_str())
}

pub fn plan_intent(shell: &Shell, query: &str) -> Result<IntentPlan, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("Empty intent query. Try: ? find rust files larger than 10kb".to_string());
    }

    let status = provider_status(shell);
    if status.active != "offline" {
        if let Ok(plan) = plan_via_llm(shell, &status.active, q) {
            return Ok(plan);
        }
    }

    plan_offline(q)
}

pub fn handle_intent_interactive(shell: &mut Shell, query: &str) -> i32 {
    let plan = match plan_intent(shell, query) {
        Ok(p) => p,
        Err(e) => {
            errln!("{} {e}", paint("✦", BRIGHT_MAGENTA));
            return 1;
        }
    };

    let mut current_cmd = plan.command.clone();
    loop {
        let risk = assess_command(&current_cmd);
        outln!();
        outln!(
            "{} {}  {}  {}",
            paint("✦ Intent Plan", &format!("{BOLD}{BRIGHT_MAGENTA}")),
            paint(&format!("[{}]", plan.source), DIM),
            risk.level.badge(),
            if risk.undoable {
                paint("↺ undoable", GREEN)
            } else {
                String::new()
            }
        );
        outln!(
            "  {} {}",
            paint("$", &format!("{BOLD}{BRIGHT_CYAN}")),
            paint(&current_cmd, BOLD)
        );
        outln!("  {}", paint(&plan.explanation, DIM));
        if !risk.reasons.is_empty() {
            for r in &risk.reasons {
                outln!("  {} {}", paint("!", YELLOW), paint(r, YELLOW));
            }
        }
        if !plan.alternatives.is_empty() {
            outln!(
                "  {} {}",
                paint("alt:", GRAY),
                paint(&plan.alternatives.join("  |  "), GRAY)
            );
        }

        if !shell.config.interactive {
            outln!(
                "{}",
                paint("  (non-interactive mode: not executing automatically)", DIM)
            );
            return 0;
        }

        let prompt = if risk.level == RiskLevel::Dangerous {
            format!(
                "  {} ",
                paint(
                    "[y] run (dangerous!)  [d] dry-run  [e] edit  [?] explain  [q] cancel ›",
                    &format!("{BOLD}{RED}")
                )
            )
        } else {
            format!(
                "  {} ",
                paint(
                    "[Enter] run  [d] dry-run  [e] edit  [?] explain  [q] cancel ›",
                    CYAN
                )
            )
        };
        out!("{prompt}");
        crate::ioctx::flush();

        let mut choice = String::new();
        if io::stdin().lock().read_line(&mut choice).is_err() {
            return 1;
        }
        let c = choice.trim().to_lowercase();
        match c.as_str() {
            "" => {
                if risk.level == RiskLevel::Dangerous {
                    outln!(
                        "{}",
                        paint("  Dangerous command requires explicit 'y' to run.", YELLOW)
                    );
                    continue;
                }
                return crate::exec::eval_script(shell, &current_cmd);
            }
            "y" | "yes" | "run" => {
                return crate::exec::eval_script(shell, &current_cmd);
            }
            "d" | "dry" | "dryrun" => {
                out!("{}", dryrun_command(shell, &current_cmd));
            }
            "?" | "explain" => {
                out!("{}", explain_command(&current_cmd));
            }
            "e" | "edit" => {
                out!("  {} ", paint("edit ›", &format!("{BOLD}{BRIGHT_CYAN}")));
                crate::ioctx::flush();
                let mut edited = String::new();
                if io::stdin().lock().read_line(&mut edited).is_ok() {
                    let e = edited.trim();
                    if !e.is_empty() {
                        current_cmd = e.to_string();
                    }
                }
            }
            "q" | "n" | "no" | "cancel" => {
                outln!("{}", paint("  Cancelled.", DIM));
                return 0;
            }
            _ => {
                outln!(
                    "{}",
                    paint("  Unknown choice. Use Enter/y, d, e, ?, or q.", DIM)
                );
            }
        }
    }
}

pub fn plan_offline(query: &str) -> Result<IntentPlan, String> {
    let lower = query.to_lowercase();
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    let is_macos = cfg!(target_os = "macos");

    // 1. Undo / revert
    if contains_any(&lower, &["undo", "revert last", "rollback"]) {
        return Ok(IntentPlan {
            command: "undo".to_string(),
            explanation: "Rolls back the most recent auto-snapshotted filesystem transaction."
                .to_string(),
            source: "offline".to_string(),
            alternatives: vec!["tx".to_string(), "snap list".to_string()],
        });
    }

    // 2. Port inspection / kill process on port
    if let Some(port) = extract_port(&tokens) {
        if contains_any(&lower, &["kill", "stop", "free", "close"]) {
            let cmd = format!("lsof -ti :{port} | xargs kill");
            return Ok(IntentPlan {
                command: cmd,
                explanation: format!(
                    "Finds PIDs listening on TCP/UDP port {port} and sends SIGTERM."
                ),
                source: "offline".to_string(),
                alternatives: vec![format!("lsof -i :{port}")],
            });
        }
        let cmd = if is_macos {
            format!("lsof -i :{port}")
        } else {
            format!("ss -tulpn | grep :{port} || lsof -i :{port}")
        };
        return Ok(IntentPlan {
            command: cmd,
            explanation: format!("Shows processes listening on or connected to port {port}."),
            source: "offline".to_string(),
            alternatives: vec![format!("lsof -i :{port} -P -n")],
        });
    }

    // 3. Open / listening ports
    if contains_any(
        &lower,
        &[
            "listening port",
            "open port",
            "all port",
            "what ports",
            "list ports",
            "show ports",
        ],
    ) {
        let cmd = if is_macos {
            "lsof -iTCP -sTCP:LISTEN -n -P".to_string()
        } else {
            "ss -tulpn".to_string()
        };
        return Ok(IntentPlan {
            command: cmd,
            explanation: "Lists all currently listening network ports and owning processes."
                .to_string(),
            source: "offline".to_string(),
            alternatives: vec!["lsof -i -P -n".to_string()],
        });
    }

    // 4. Disk usage / largest files or folders
    if contains_any(
        &lower,
        &[
            "largest",
            "biggest",
            "disk usage",
            "heavy folder",
            "space usage",
            "taking up space",
        ],
    ) {
        if contains_any(&lower, &["dir", "folder", "director"]) {
            let cmd = "du -sh */ 2>/dev/null | sort -hr | head -n 15".to_string();
            return Ok(IntentPlan {
                command: cmd,
                explanation: "Measures each top-level folder and lists the 15 largest.".to_string(),
                source: "offline".to_string(),
                alternatives: vec!["disk".to_string()],
            });
        }
        if contains_any(&lower, &["file"]) {
            let cmd = "find . -type f -not -path '*/.git/*' -exec du -h {} + 2>/dev/null | sort -hr | head -n 20".to_string();
            return Ok(IntentPlan {
                command: cmd,
                explanation: "Finds the 20 largest files under the current directory.".to_string(),
                source: "offline".to_string(),
                alternatives: vec!["du -sh * | sort -hr | head -n 20".to_string()],
            });
        }
        return Ok(IntentPlan {
            command: "du -sh ./* 2>/dev/null | sort -hr | head -n 20".to_string(),
            explanation:
                "Shows disk usage of items in the current directory, sorted largest first."
                    .to_string(),
            source: "offline".to_string(),
            alternatives: vec!["df -h".to_string(), "disk".to_string()],
        });
    }

    // 5. Free disk space
    if contains_any(
        &lower,
        &[
            "free space",
            "disk space",
            "how much space",
            "filesystem space",
        ],
    ) {
        return Ok(IntentPlan {
            command: "df -h".to_string(),
            explanation:
                "Displays mounted filesystem capacity and available space in human-readable units."
                    .to_string(),
            source: "offline".to_string(),
            alternatives: vec!["disk".to_string()],
        });
    }

    // 6. Git intents
    if lower.contains("git")
        || contains_any(
            &lower,
            &["commit", "branch", "uncommitted", "staged", "stash"],
        )
    {
        if contains_any(&lower, &["recent commit", "last commit", "log", "history"])
            || (lower.contains("commit")
                && contains_any(&lower, &["last", "recent", "show", "list"]))
        {
            let n = extract_number(&tokens).unwrap_or(10);
            return Ok(IntentPlan {
                command: format!("git log --oneline --decorate -n {n}"),
                explanation: format!("Shows the last {n} git commits in compact form."),
                source: "offline".to_string(),
                alternatives: vec![format!("git log -n {n} --stat")],
            });
        }
        if contains_any(&lower, &["status", "uncommitted", "changed", "modified"]) {
            return Ok(IntentPlan {
                command: "git status -sb".to_string(),
                explanation: "Shows concise branch and working-tree status.".to_string(),
                source: "offline".to_string(),
                alternatives: vec!["git diff --stat".to_string()],
            });
        }
        if contains_any(&lower, &["branch"]) {
            return Ok(IntentPlan {
                command: "git branch -vv".to_string(),
                explanation: "Lists local branches with tracking info and latest commit subjects."
                    .to_string(),
                source: "offline".to_string(),
                alternatives: vec!["git branch -a".to_string()],
            });
        }
        if contains_any(&lower, &["undo commit", "soft reset"]) {
            return Ok(IntentPlan {
                command: "git reset --soft HEAD~1".to_string(),
                explanation: "Undoes the last commit while keeping all changes staged.".to_string(),
                source: "offline".to_string(),
                alternatives: vec!["git revert HEAD".to_string()],
            });
        }
        if contains_any(&lower, &["diff", "changes"]) {
            return Ok(IntentPlan {
                command: "git diff".to_string(),
                explanation: "Shows unstaged changes in the working tree.".to_string(),
                source: "offline".to_string(),
                alternatives: vec!["git diff --staged".to_string()],
            });
        }
    }

    // 7. Count lines of code / files
    if contains_any(&lower, &["count lines", "lines of code", "loc"]) {
        let ext = extract_extension(&tokens);
        let cmd = match ext {
            Some(e) => format!("find . -name '*.{e}' -not -path '*/.git/*' -not -path '*/target/*' -not -path '*/node_modules/*' | xargs wc -l"),
            None => "find . -type f -not -path '*/.git/*' -not -path '*/target/*' -not -path '*/node_modules/*' | xargs wc -l | tail -n 1".to_string(),
        };
        return Ok(IntentPlan {
            command: cmd,
            explanation:
                "Counts lines across matching source files (skipping .git, target, node_modules)."
                    .to_string(),
            source: "offline".to_string(),
            alternatives: vec![],
        });
    }

    if contains_any(
        &lower,
        &["count files", "how many files", "number of files"],
    ) {
        let ext = extract_extension(&tokens);
        let cmd = match ext {
            Some(e) => format!("find . -type f -name '*.{e}' -not -path '*/.git/*' | wc -l"),
            None => "find . -type f -not -path '*/.git/*' | wc -l".to_string(),
        };
        return Ok(IntentPlan {
            command: cmd,
            explanation: "Counts matching regular files under the current directory.".to_string(),
            source: "offline".to_string(),
            alternatives: vec![],
        });
    }

    // 8. Find files (by extension, size, modified time, or name)
    if contains_any(&lower, &["find", "search", "list", "show"])
        && contains_any(
            &lower,
            &[
                "file",
                "files",
                ".rs",
                ".py",
                ".js",
                ".ts",
                ".go",
                ".json",
                ".md",
                ".log",
                ".txt",
                "rust",
                "python",
                "javascript",
                "typescript",
                "markdown",
                "json",
                "log",
                "modified",
                "larger",
                "bigger",
                "smaller",
                "empty",
            ],
        )
    {
        let mut find_args = vec![
            "find".to_string(),
            ".".to_string(),
            "-type".to_string(),
            "f".to_string(),
        ];
        find_args.push("-not".to_string());
        find_args.push("-path".to_string());
        find_args.push("'*/.git/*'".to_string());

        if let Some(ext) = extract_extension(&tokens) {
            find_args.push("-name".to_string());
            find_args.push(format!("'*.{ext}'"));
        }
        if let Some(size_expr) = extract_size_filter(&lower) {
            find_args.push("-size".to_string());
            find_args.push(size_expr);
        }
        if contains_any(&lower, &["today", "last 24", "past day", "last day"]) {
            find_args.push("-mtime".to_string());
            find_args.push("-1".to_string());
        } else if contains_any(&lower, &["this week", "last 7 days", "past week"]) {
            find_args.push("-mtime".to_string());
            find_args.push("-7".to_string());
        } else if contains_any(&lower, &["empty"]) {
            find_args.push("-empty".to_string());
        }

        if contains_any(&lower, &["delete", "remove"]) {
            let preview = find_args.join(" ");
            return Ok(IntentPlan {
                command: format!("{preview} -print"),
                explanation: "Previews matching files first for safety before deleting. Replace -print with -delete after reviewing.".to_string(),
                source: "offline".to_string(),
                alternatives: vec![format!("{preview} -delete")],
            });
        }

        let cmd = find_args.join(" ");
        return Ok(IntentPlan {
            command: cmd,
            explanation: "Searches recursively for files matching your criteria.".to_string(),
            source: "offline".to_string(),
            alternatives: vec!["files".to_string()],
        });
    }

    // 9. Search text inside files (grep)
    if contains_any(
        &lower,
        &[
            "search for",
            "grep",
            "containing",
            "occurrences of",
            "find text",
        ],
    ) {
        let pattern = extract_quoted(query)
            .or_else(|| {
                for kw in [
                    "search for ",
                    "grep ",
                    "containing ",
                    "occurrences of ",
                    "find text ",
                ] {
                    if let Some(pos) = lower.find(kw) {
                        let rest = query[pos + kw.len()..].trim();
                        let word = rest.split_whitespace().next().unwrap_or("");
                        if !word.is_empty() {
                            return Some(word.to_string());
                        }
                    }
                }
                None
            })
            .unwrap_or_else(|| "TODO".to_string());
        let escaped = pattern.replace('\'', "'\\''");
        let cmd = format!("grep -rn --exclude-dir=.git --exclude-dir=target --exclude-dir=node_modules '{escaped}' .");
        return Ok(IntentPlan {
            command: cmd,
            explanation: format!(
                "Recursively searches file contents for '{pattern}' with line numbers."
            ),
            source: "offline".to_string(),
            alternatives: vec![format!("rg '{escaped}'")],
        });
    }

    // 10. Processes
    if contains_any(
        &lower,
        &[
            "process",
            "processes",
            "running",
            "cpu",
            "memory usage",
            "ram",
        ],
    ) {
        if contains_any(&lower, &["memory", "ram"]) {
            let cmd = if is_macos {
                "ps aux -m | head -n 15".to_string()
            } else {
                "ps aux --sort=-%mem | head -n 15".to_string()
            };
            return Ok(IntentPlan {
                command: cmd,
                explanation: "Lists the top 15 processes sorted by memory usage.".to_string(),
                source: "offline".to_string(),
                alternatives: vec!["procs".to_string()],
            });
        }
        if contains_any(&lower, &["cpu"]) {
            let cmd = if is_macos {
                "ps aux -r | head -n 15".to_string()
            } else {
                "ps aux --sort=-%cpu | head -n 15".to_string()
            };
            return Ok(IntentPlan {
                command: cmd,
                explanation: "Lists the top 15 processes sorted by CPU usage.".to_string(),
                source: "offline".to_string(),
                alternatives: vec!["procs".to_string()],
            });
        }
        return Ok(IntentPlan {
            command: "procs".to_string(),
            explanation: "Shows IntentShell's structured table of active processes.".to_string(),
            source: "offline".to_string(),
            alternatives: vec!["ps aux".to_string()],
        });
    }

    // 11. Archives (compress / extract)
    if contains_any(&lower, &["extract", "untar", "unzip", "decompress"]) {
        if let Some(archive) = tokens.iter().find(|t| {
            t.ends_with(".tar.gz")
                || t.ends_with(".tgz")
                || t.ends_with(".zip")
                || t.ends_with(".tar.bz2")
                || t.ends_with(".tar.xz")
                || t.ends_with(".tar")
        }) {
            let cmd = if archive.ends_with(".zip") {
                format!("unzip {archive}")
            } else if archive.ends_with(".tar.bz2") {
                format!("tar -xjvf {archive}")
            } else if archive.ends_with(".tar.xz") {
                format!("tar -xJvf {archive}")
            } else if archive.ends_with(".tar") {
                format!("tar -xvf {archive}")
            } else {
                format!("tar -xzvf {archive}")
            };
            return Ok(IntentPlan {
                command: cmd,
                explanation: format!("Extracts archive '{archive}' into the current directory."),
                source: "offline".to_string(),
                alternatives: vec![],
            });
        }
    }
    if contains_any(&lower, &["compress", "archive", "tar up", "zip up"]) {
        let target = tokens
            .last()
            .copied()
            .filter(|t| {
                !matches!(
                    *t,
                    "compress" | "archive" | "folder" | "dir" | "directory" | "this"
                )
            })
            .unwrap_or(".");
        let name = target
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("archive");
        let name = if name == "." || name.is_empty() {
            "archive"
        } else {
            name
        };
        return Ok(IntentPlan {
            command: format!("tar -czvf {name}.tar.gz {target}"),
            explanation: format!("Compresses '{target}' into '{name}.tar.gz'."),
            source: "offline".to_string(),
            alternatives: vec![format!("zip -r {name}.zip {target}")],
        });
    }

    // 12. System info / IP / date / uptime
    if contains_any(&lower, &["my ip", "public ip", "external ip"]) {
        return Ok(IntentPlan {
            command: "curl -s https://ifconfig.me && echo".to_string(),
            explanation: "Queries your public IP address.".to_string(),
            source: "offline".to_string(),
            alternatives: vec!["ifconfig".to_string()],
        });
    }
    if contains_any(
        &lower,
        &["system info", "os version", "kernel version", "what os"],
    ) {
        return Ok(IntentPlan {
            command: if is_macos {
                "sw_vers && uname -m".to_string()
            } else {
                "uname -a".to_string()
            },
            explanation: "Prints operating system version and CPU architecture.".to_string(),
            source: "offline".to_string(),
            alternatives: vec!["uname -a".to_string()],
        });
    }

    // 13. Directory / files listing
    if contains_any(
        &lower,
        &[
            "list files",
            "show files",
            "what is here",
            "what's here",
            "files here",
        ],
    ) {
        return Ok(IntentPlan {
            command: "files".to_string(),
            explanation: "Shows IntentShell's structured table of files in the current directory."
                .to_string(),
            source: "offline".to_string(),
            alternatives: vec!["ls -la".to_string()],
        });
    }

    // 14. Create snapshot
    if contains_any(&lower, &["snapshot", "backup dir", "save checkpoint"]) {
        return Ok(IntentPlan {
            command: "snap save checkpoint".to_string(),
            explanation: "Creates a content-addressed snapshot of the current directory."
                .to_string(),
            source: "offline".to_string(),
            alternatives: vec!["snap list".to_string()],
        });
    }

    Err(format!(
        "Couldn't map \"{query}\" with the offline planner. Set OPENAI_API_KEY, ANTHROPIC_API_KEY, or OLLAMA_HOST for full AI planning (see `ai status`)."
    ))
}

fn contains_any(text: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|p| text.contains(p))
}

fn extract_quoted(s: &str) -> Option<String> {
    for q in ['"', '\''] {
        if let Some(start) = s.find(q) {
            if let Some(end) = s[start + 1..].find(q) {
                return Some(s[start + 1..start + 1 + end].to_string());
            }
        }
    }
    None
}

fn extract_port(tokens: &[&str]) -> Option<u16> {
    for (i, t) in tokens.iter().enumerate() {
        if *t == "port" || *t == ":" {
            if let Some(next) = tokens.get(i + 1) {
                if let Ok(p) = next
                    .trim_matches(|c: char| !c.is_ascii_digit())
                    .parse::<u16>()
                {
                    return Some(p);
                }
            }
        }
        if let Some(rest) = t.strip_prefix(':') {
            if let Ok(p) = rest.parse::<u16>() {
                return Some(p);
            }
        }
    }
    None
}

fn extract_number(tokens: &[&str]) -> Option<usize> {
    for t in tokens {
        if let Ok(n) = t.parse::<usize>() {
            return Some(n);
        }
    }
    None
}

fn extract_extension(tokens: &[&str]) -> Option<&'static str> {
    for t in tokens {
        let w = t.trim_matches(|c: char| c == ',' || c == '.');
        match w {
            "rust" | "rs" => return Some("rs"),
            "python" | "py" => return Some("py"),
            "javascript" | "js" => return Some("js"),
            "typescript" | "ts" => return Some("ts"),
            "tsx" => return Some("tsx"),
            "jsx" => return Some("jsx"),
            "go" | "golang" => return Some("go"),
            "json" => return Some("json"),
            "yaml" | "yml" => return Some("yaml"),
            "toml" => return Some("toml"),
            "markdown" | "md" => return Some("md"),
            "log" | "logs" => return Some("log"),
            "txt" | "text" => return Some("txt"),
            "html" => return Some("html"),
            "css" => return Some("css"),
            "sh" | "shell" => return Some("sh"),
            "c" => return Some("c"),
            "cpp" => return Some("cpp"),
            "swift" => return Some("swift"),
            "sql" => return Some("sql"),
            "csv" => return Some("csv"),
            _ => {}
        }
    }
    None
}

fn extract_size_filter(lower: &str) -> Option<String> {
    let op = if contains_any(lower, &["smaller", "less than", "under", "below"]) {
        '-'
    } else if contains_any(
        lower,
        &["larger", "bigger", "more than", "over", "greater", "above"],
    ) {
        '+'
    } else {
        return None;
    };

    for token in lower.split_whitespace() {
        let clean = token.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let split_at = clean
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(clean.len());
        if split_at == 0 {
            continue;
        }
        let num = &clean[..split_at];
        let unit = &clean[split_at..];
        let find_unit = match unit {
            "b" | "bytes" => "c",
            "k" | "kb" => "k",
            "m" | "mb" => "M",
            "g" | "gb" => "G",
            _ => continue,
        };
        return Some(format!("{op}{num}{find_unit}"));
    }
    None
}

#[derive(Deserialize)]
struct LlmCommandJson {
    command: String,
    #[serde(default)]
    explanation: String,
    #[serde(default)]
    alternatives: Vec<String>,
}

fn plan_via_llm(shell: &Shell, provider: &str, query: &str) -> Result<IntentPlan, String> {
    let os = if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    };
    let cwd = shell.cwd_display();
    let system_prompt = format!(
        "You are IntentShell, an AI shell assistant on {os}. Current directory: {cwd}. \
         Translate the user's request into a single safe, idiomatic shell command. \
         Respond ONLY with compact JSON: {{\"command\":\"...\",\"explanation\":\"...\",\"alternatives\":[]}}"
    );

    let (url, auth_header, body) = match provider {
        "anthropic" => {
            let key = env::var("ANTHROPIC_API_KEY").map_err(|_| "ANTHROPIC_API_KEY not set")?;
            let model = shell
                .config
                .llm_model
                .clone()
                .unwrap_or_else(|| "claude-3-5-haiku-latest".to_string());
            let body = serde_json::json!({
                "model": model,
                "max_tokens": 300,
                "system": system_prompt,
                "messages": [{"role": "user", "content": query}]
            });
            (
                "https://api.anthropic.com/v1/messages".to_string(),
                vec![
                    format!("x-api-key: {key}"),
                    "anthropic-version: 2023-06-01".to_string(),
                ],
                body,
            )
        }
        "ollama" => {
            let host =
                env::var("OLLAMA_HOST").unwrap_or_else(|_| "http://127.0.0.1:11434".to_string());
            let model = shell
                .config
                .llm_model
                .clone()
                .unwrap_or_else(|| "qwen2.5-coder:7b".to_string());
            let body = serde_json::json!({
                "model": model,
                "stream": false,
                "messages": [
                    {"role": "system", "content": system_prompt},
                    {"role": "user", "content": query}
                ]
            });
            (
                format!("{}/api/chat", host.trim_end_matches('/')),
                vec![],
                body,
            )
        }
        _ => {
            let url = shell
                .config
                .llm_url
                .clone()
                .unwrap_or_else(|| "https://api.openai.com/v1/chat/completions".to_string());
            let key = env::var("OPENAI_API_KEY").unwrap_or_default();
            let model = shell
                .config
                .llm_model
                .clone()
                .unwrap_or_else(|| "gpt-4o-mini".to_string());
            let body = serde_json::json!({
                "model": model,
                "temperature": 0.1,
                "messages": [
                    {"role": "system", "content": system_prompt},
                    {"role": "user", "content": query}
                ]
            });
            let headers = if key.is_empty() {
                vec![]
            } else {
                vec![format!("Authorization: Bearer {key}")]
            };
            (url, headers, body)
        }
    };

    let payload = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
    let stdout = crate::http::post_json(&url, &auth_header, &payload, 12)?;

    let resp: serde_json::Value = serde_json::from_slice(&stdout).map_err(|e| e.to_string())?;
    let text = resp
        .pointer("/choices/0/message/content")
        .or_else(|| resp.pointer("/content/0/text"))
        .or_else(|| resp.pointer("/message/content"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| "unexpected LLM response format".to_string())?;

    let json_slice = extract_json_object(text).unwrap_or(text);
    let parsed: LlmCommandJson =
        serde_json::from_str(json_slice).map_err(|e| format!("LLM JSON parse error: {e}"))?;

    Ok(IntentPlan {
        command: parsed.command.trim().to_string(),
        explanation: if parsed.explanation.is_empty() {
            "Planned by configured LLM provider.".to_string()
        } else {
            parsed.explanation
        },
        source: provider.to_string(),
        alternatives: parsed.alternatives,
    })
}

fn extract_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end >= start {
        Some(&text[start..=end])
    } else {
        None
    }
}
