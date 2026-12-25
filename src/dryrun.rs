use std::fs;
use std::path::Path;

use crate::ansi::{paint, BOLD, BRIGHT_CYAN, CYAN, DIM, GRAY, GREEN, RED, YELLOW};
use crate::ast::{Command, FdOp, RedirectKind, StmtKind};
use crate::expand::{expand_word_single, expand_words};
use crate::parser::parse_script;
use crate::risk::assess_command;
use crate::shell::Shell;
use crate::sys;
use crate::table::format_bytes;

pub fn dryrun_command(shell: &mut Shell, input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return paint("Nothing to preview.\n", DIM);
    }

    let risk = assess_command(trimmed);
    let mut out = String::new();
    out.push_str(&format!(
        "{}  {}  {}\n",
        paint("Dry Run", &format!("{BOLD}{BRIGHT_CYAN}")),
        risk.level.badge(),
        paint("(no changes made)", DIM)
    ));
    out.push_str(&format!("  {}\n", paint(trimmed, BOLD)));
    out.push_str(&paint(&format!("  {}\n", "─".repeat(56)), GRAY));

    let script = match parse_script(trimmed) {
        Ok(s) => s,
        Err(e) => {
            out.push_str(&format!("  {} {e}\n", paint("error:", RED)));
            return out;
        }
    };

    for stmt in &script.statements {
        match &stmt.kind {
            StmtKind::Intent(q) => {
                out.push_str(&format!("  Would plan intent: \"{}\"\n", paint(q, CYAN)));
            }
            StmtKind::List(list) => {
                preview_pipeline(shell, &list.first, &mut out);
                for (op, pipe) in &list.rest {
                    let sym = match op {
                        crate::ast::ListOp::And => "&&",
                        crate::ast::ListOp::Or => "||",
                    };
                    out.push_str(&format!("  {}\n", paint(&format!("(then {sym})"), DIM)));
                    preview_pipeline(shell, pipe, &mut out);
                }
            }
            _ => {
                out.push_str(&paint(
                    "  Compound statement would execute its body.\n",
                    DIM,
                ));
            }
        }
    }

    if !risk.reasons.is_empty() {
        out.push_str(&format!(
            "\n  {}\n",
            paint("Risk Notes:", &format!("{BOLD}{YELLOW}"))
        ));
        for r in &risk.reasons {
            out.push_str(&format!("    • {r}\n"));
        }
    }

    out
}

fn preview_pipeline(shell: &mut Shell, pipe: &crate::ast::Pipeline, out: &mut String) {
    for (idx, cmd) in pipe.commands.iter().enumerate() {
        if idx > 0 {
            out.push_str(&format!("  {}\n", paint("↓ piped into", YELLOW)));
        }
        let (args, redirects) = match cmd {
            Command::Simple(c) => (expand_words(shell, &c.words), &c.redirects),
            Command::Block { redirects, .. } => {
                out.push_str(&paint(
                    "  Compound statement would execute its body.\n",
                    DIM,
                ));
                (Vec::new(), redirects)
            }
        };
        let redirs: Vec<(RedirectKind, String)> = redirects
            .iter()
            .map(|r| (r.kind, expand_word_single(shell, &r.target)))
            .collect();

        if !args.is_empty() {
            let canon = crate::winvocab::canonicalize(&args[0], &args[1..]);
            let (bin, rest): (&str, &[String]) = match &canon {
                Some(c) => (c.bin, &c.args[..]),
                None => (crate::winvocab::base_name(&args[0]), &args[1..]),
            };
            match bin {
                "rm" => preview_rm(rest, out),
                "mv" => preview_mv(rest, out),
                "cp" => preview_cp(rest, out),
                "chmod" => preview_chmod(rest, out),
                "touch" => preview_touch(rest, out),
                "mkdir" => preview_mkdir(rest, out),
                "truncate" => preview_truncate(rest, out),
                "conn" if rest.first().is_some_and(|a| a == "run") => {
                    out.push_str(&crate::connections_run::preview(shell, &rest[1..]));
                }
                _ => {
                    out.push_str(&format!(
                        "  {} Would execute: {} {}\n",
                        paint("→", CYAN),
                        paint(&args[0], GREEN),
                        rest.join(" ")
                    ));
                }
            }
        }

        for (kind, target) in redirs {
            let p = Path::new(&target);
            match kind {
                kind if kind.overwrites() => {
                    if let Ok(m) = fs::metadata(p) {
                        out.push_str(&format!(
                            "  {} Would overwrite {} (currently {})\n",
                            paint("!", YELLOW),
                            paint(&target, BOLD),
                            format_bytes(m.len())
                        ));
                    } else {
                        out.push_str(&format!(
                            "  {} Would create {}\n",
                            paint("+", GREEN),
                            paint(&target, BOLD)
                        ));
                    }
                }
                kind if kind.appends() => {
                    out.push_str(&format!(
                        "  {} Would append to {}\n",
                        paint("+", GREEN),
                        paint(&target, BOLD)
                    ));
                }
                RedirectKind::Stdin | RedirectKind::Fd(_, FdOp::Read) => {
                    let status = if p.exists() { "exists" } else { "MISSING!" };
                    out.push_str(&format!(
                        "  {} Would read stdin from {} ({status})\n",
                        paint("<", CYAN),
                        target
                    ));
                }
                RedirectKind::HereDoc
                | RedirectKind::HereString
                | RedirectKind::Fd(_, FdOp::Here) => {
                    out.push_str(&format!(
                        "  {} Would read stdin from text in the command\n",
                        paint("<", CYAN)
                    ));
                }
                RedirectKind::StdoutToErr => {
                    out.push_str(&format!(
                        "  {} Would send stdout to stderr\n",
                        paint("→", CYAN)
                    ));
                }
                RedirectKind::StderrToOut => {
                    out.push_str(&format!(
                        "  {} Would merge stderr into stdout\n",
                        paint("→", CYAN)
                    ));
                }
                RedirectKind::Fd(fd, _) => {
                    out.push_str(&format!(
                        "  {} Would point descriptor {fd} at {}\n",
                        paint("→", CYAN),
                        target.trim_start_matches('&')
                    ));
                }
                // Seen above.
                _ => {}
            }
        }
    }
}

fn preview_rm(args: &[String], out: &mut String) {
    let recursive = args.iter().any(|a| {
        a == "--recursive"
            || (a.starts_with('-') && !a.starts_with("--") && (a.contains('r') || a.contains('R')))
    });
    let paths: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    if paths.is_empty() {
        out.push_str(&paint("  rm: no paths specified\n", DIM));
        return;
    }
    let mut total_files = 0usize;
    let mut total_bytes = 0u64;
    for raw in paths {
        let p = Path::new(raw);
        if !p.exists() && p.symlink_metadata().is_err() {
            out.push_str(&format!(
                "  {} {} (does not exist — would skip/error)\n",
                paint("?", DIM),
                raw
            ));
            continue;
        }
        let (fc, fb) = dir_stats(p, recursive);
        total_files += fc;
        total_bytes += fb;
        let kind = if p.is_dir() { "dir" } else { "file" };
        if p.is_dir() && !recursive {
            out.push_str(&format!(
                "  {} {} (directory — rm without -r will fail)\n",
                paint("✗", YELLOW),
                raw
            ));
        } else {
            out.push_str(&format!(
                "  {} Would DELETE {kind}: {} ({fc} item(s), {})\n",
                paint("−", RED),
                paint(raw, RED),
                format_bytes(fb)
            ));
        }
    }
    out.push_str(&format!(
        "  {} Total impact: {total_files} item(s), {} freed\n",
        paint("Σ", BOLD),
        format_bytes(total_bytes)
    ));
}

fn preview_mv(args: &[String], out: &mut String) {
    let paths: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    if paths.len() < 2 {
        out.push_str(&paint("  mv: need source and destination\n", YELLOW));
        return;
    }
    let dst = Path::new(paths[paths.len() - 1]);
    let dst_is_dir = dst.is_dir();
    for src_s in &paths[..paths.len() - 1] {
        let src = Path::new(src_s);
        let target = if dst_is_dir {
            dst.join(src.file_name().unwrap_or_default())
        } else {
            dst.to_path_buf()
        };
        let overwrite = if target.exists() {
            paint(" [OVERWRITES existing!]", YELLOW)
        } else {
            String::new()
        };
        let src_ok = if src.exists() {
            ""
        } else {
            " (SOURCE MISSING!)"
        };
        out.push_str(&format!(
            "  {} {} → {}{overwrite}{src_ok}\n",
            paint("→", CYAN),
            src_s,
            target.display()
        ));
    }
}

fn preview_cp(args: &[String], out: &mut String) {
    let recursive = args
        .iter()
        .any(|a| a == "-r" || a == "-R" || a == "--recursive");
    let paths: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    if paths.len() < 2 {
        out.push_str(&paint("  cp: need source and destination\n", YELLOW));
        return;
    }
    let dst = Path::new(paths[paths.len() - 1]);
    let dst_is_dir = dst.is_dir();
    for src_s in &paths[..paths.len() - 1] {
        let src = Path::new(src_s);
        let (fc, fb) = dir_stats(src, recursive);
        let target = if dst_is_dir {
            dst.join(src.file_name().unwrap_or_default())
        } else {
            dst.to_path_buf()
        };
        let overwrite = if target.exists() {
            paint(" [OVERWRITES existing!]", YELLOW)
        } else {
            String::new()
        };
        out.push_str(&format!(
            "  {} {} → {} ({fc} item(s), {}){overwrite}\n",
            paint("+", GREEN),
            src_s,
            target.display(),
            format_bytes(fb)
        ));
    }
}

fn preview_chmod(args: &[String], out: &mut String) {
    let positionals: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    if positionals.len() < 2 {
        out.push_str(&paint("  chmod: need mode and target path(s)\n", YELLOW));
        return;
    }
    let new_mode = positionals[0];
    for p_s in &positionals[1..] {
        let p = Path::new(p_s);
        if let Ok(m) = fs::metadata(p) {
            let cur = sys::file_mode(&m).unwrap_or(0) & 0o777;
            out.push_str(&format!(
                "  {} {}: {:o} → {new_mode}\n",
                paint("∆", YELLOW),
                p_s,
                cur
            ));
        } else {
            out.push_str(&format!("  {} {} (does not exist)\n", paint("?", DIM), p_s));
        }
    }
}

fn preview_touch(args: &[String], out: &mut String) {
    for p_s in args.iter().filter(|a| !a.starts_with('-')) {
        let p = Path::new(p_s);
        if p.exists() {
            out.push_str(&format!(
                "  {} Would update timestamp: {p_s}\n",
                paint("~", CYAN)
            ));
        } else {
            out.push_str(&format!(
                "  {} Would create empty file: {p_s}\n",
                paint("+", GREEN)
            ));
        }
    }
}

fn preview_mkdir(args: &[String], out: &mut String) {
    for p_s in args.iter().filter(|a| !a.starts_with('-')) {
        let p = Path::new(p_s);
        if p.exists() {
            out.push_str(&format!("  {} Already exists: {p_s}\n", paint("=", DIM)));
        } else {
            out.push_str(&format!(
                "  {} Would create directory: {p_s}\n",
                paint("+", GREEN)
            ));
        }
    }
}

fn preview_truncate(args: &[String], out: &mut String) {
    for p_s in args.iter().filter(|a| !a.starts_with('-')) {
        let p = Path::new(p_s);
        if let Ok(m) = fs::metadata(p) {
            out.push_str(&format!(
                "  {} Would truncate {p_s} (currently {})\n",
                paint("!", YELLOW),
                format_bytes(m.len())
            ));
        } else {
            out.push_str(&format!(
                "  {} Would create/truncate {p_s}\n",
                paint("+", GREEN)
            ));
        }
    }
}

fn dir_stats(path: &Path, recursive: bool) -> (usize, u64) {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return (0, 0),
    };
    if !meta.is_dir() {
        return (1, meta.len());
    }
    if !recursive {
        return (1, 0);
    }
    let mut files = 1usize;
    let mut bytes = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for e in entries.flatten() {
            let (f, b) = dir_stats(&e.path(), true);
            files += f;
            bytes += b;
        }
    }
    (files, bytes)
}
