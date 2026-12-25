//! Windows (cmd.exe and PowerShell) command vocabulary.
//!
//! The safety layer (risk, explain, dry-run, auto-snapshot) understands Unix
//! commands such as `rm`, `cp` and `mv`. This module maps the common Windows
//! equivalents (`del`, `rmdir /s`, `copy`, `Remove-Item -Recurse`, ...) onto
//! those canonical Unix forms so the same analysis applies. It is pure string
//! processing and works on every platform.

/// A Windows command expressed as its canonical Unix equivalent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Canon {
    /// Canonical Unix command name (`rm`, `cp`, `mv`, `mkdir`, `touch`, `ps`, ...).
    pub bin: &'static str,
    /// Arguments rewritten into Unix style (`-r`, `-f`, positional paths).
    pub args: Vec<String>,
    /// The command name as the user wrote it, normalised (lower-case, no extension).
    pub original: String,
}

/// The command name of a token: directory part and `.exe`/`.cmd`/`.bat`/`.com`
/// extension removed. Splits on both `/` and `\`.
pub fn base_name(token: &str) -> &str {
    let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
    for ext in [".exe", ".cmd", ".bat", ".com", ".ps1"] {
        let Some(at) = name.len().checked_sub(ext.len()).filter(|at| *at > 0) else {
            continue;
        };
        if name
            .get(at..)
            .is_some_and(|end| end.eq_ignore_ascii_case(ext))
        {
            return &name[..at];
        }
    }
    name
}

/// Is `arg` an obvious "whole drive / home directory" target on Windows or Unix?
pub fn is_root_like(arg: &str) -> bool {
    let a = arg.trim_matches(|c| c == '"' || c == '\'');
    let l = a.to_ascii_lowercase();
    if matches!(
        l.as_str(),
        "/" | "/*" | "~" | "~/*" | "." | ".." | "\\" | "\\*"
    ) {
        return true;
    }
    if matches!(
        l.as_str(),
        "%userprofile%"
            | "%homepath%"
            | "%systemroot%"
            | "%windir%"
            | "$env:userprofile"
            | "$home"
            | "$env:systemroot"
    ) {
        return true;
    }
    // C:\  C:/  C:\*  C:\*.*  C:
    let b = l.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        let rest = &l[2..];
        return matches!(rest, "" | "\\" | "/" | "\\*" | "/*" | "\\*.*" | "/*.*");
    }
    false
}

fn is_cmd_switch(a: &str) -> bool {
    // /s  /q  /f  /mir  /grant:r  (but not /tmp/x style paths with more slashes)
    a.starts_with('/')
        && a.len() > 1
        && !a[1..].contains('/')
        && !a[1..].contains('\\')
        && !a[1..].contains('.')
}

fn is_ps_flag(a: &str) -> bool {
    a.starts_with('-')
        && a.len() > 1
        && a.chars()
            .nth(1)
            .map(|c| c.is_ascii_alphabetic())
            .unwrap_or(false)
}

/// Parsed Windows arguments: positional paths plus lower-case switch names
/// (without the leading `/` or `-`).
struct WinArgs {
    positional: Vec<String>,
    switches: Vec<String>,
    item_type: Option<String>,
}

fn parse_win_args(args: &[String]) -> WinArgs {
    const PATH_PARAMS: [&str; 6] = ["path", "literalpath", "destination", "newname", "p", "dest"];
    const VALUE_PARAMS: [&str; 10] = [
        "value",
        "filter",
        "include",
        "exclude",
        "itemtype",
        "name",
        "encoding",
        "credential",
        "type",
        "stream",
    ];
    let mut w = WinArgs {
        positional: vec![],
        switches: vec![],
        item_type: None,
    };
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if is_ps_flag(a) {
            let name = a[1..].trim_end_matches(':').to_ascii_lowercase();
            if PATH_PARAMS.contains(&name.as_str()) {
                if let Some(v) = args.get(i + 1) {
                    w.positional.push(v.clone());
                    i += 1;
                }
            } else if VALUE_PARAMS.contains(&name.as_str()) {
                if let Some(v) = args.get(i + 1) {
                    if name == "itemtype" || name == "type" {
                        w.item_type = Some(v.to_ascii_lowercase());
                    }
                    i += 1;
                }
            } else {
                w.switches.push(name);
            }
        } else if is_cmd_switch(a) {
            w.switches
                .push(a[1..].split(':').next().unwrap_or("").to_ascii_lowercase());
            // keep the full switch for /grant:... style checks
            w.switches.push(a[1..].to_ascii_lowercase());
        } else {
            w.positional.push(a.clone());
        }
        i += 1;
    }
    w
}

fn has(w: &WinArgs, names: &[&str]) -> bool {
    w.switches.iter().any(|s| names.contains(&s.as_str()))
}

/// Translate a Windows command into its canonical Unix form, or `None` if
/// the command is not a recognised Windows command (including names that are
/// native Unix commands with the same meaning).
pub fn canonicalize(bin_token: &str, args: &[String]) -> Option<Canon> {
    let original = base_name(bin_token).to_ascii_lowercase();
    let w = parse_win_args(args);
    let mut out: Vec<String> = Vec::new();
    let bin: &'static str = match original.as_str() {
        "del" | "erase" | "remove-item" | "ri" => {
            if has(&w, &["s", "recurse", "r"]) {
                out.push("-r".into());
            }
            if has(&w, &["q", "f", "force", "fo"]) {
                out.push("-f".into());
            }
            "rm"
        }
        // `rmdir` / `rd` only differ from Unix `rmdir` when given /s (tree delete).
        "rmdir" | "rd" => {
            if !has(&w, &["s", "q"]) && original == "rmdir" {
                return None;
            }
            if has(&w, &["s"]) {
                out.push("-r".into());
            }
            if has(&w, &["q"]) {
                out.push("-f".into());
            }
            "rm"
        }
        "copy" | "xcopy" | "robocopy" | "copy-item" | "cpi" => {
            if has(&w, &["s", "e", "recurse", "mir"]) || original == "robocopy" {
                out.push("-r".into());
            }
            "cp"
        }
        "move" | "ren" | "rename" | "move-item" | "mi" | "rename-item" | "rni" => "mv",
        "md" => "mkdir",
        "new-item" | "ni" => match w.item_type.as_deref() {
            Some(t) if t.contains("dir") => "mkdir",
            _ => "touch",
        },
        "set-content" | "sc" | "out-file" | "add-content" | "ac" | "clear-content" => "touch",
        "get-content" | "gc" => "cat",
        "get-childitem" | "gci" | "dir" => "ls",
        "cls" | "clear-host" => "clear",
        "tasklist" | "get-process" | "gps" => "ps",
        "taskkill" | "stop-process" | "spps" => {
            if has(&w, &["f", "force"]) {
                out.push("-9".into());
            }
            "kill"
        }
        "format" | "format-volume" | "clear-disk" | "diskpart" | "initialize-disk"
        | "remove-partition" => "mkfs",
        "restart-computer" | "stop-computer" => "shutdown",
        "icacls" | "cacls" | "attrib" | "set-acl" => {
            if has(&w, &["t", "recurse"]) {
                out.push("-R".into());
            }
            if args.iter().any(|a| {
                let l = a.to_ascii_lowercase();
                l.contains("everyone:")
                    && (l.contains(":f") || l.contains("(f)") || l.contains(":(oi)(ci)f"))
            }) {
                out.push("777".into());
            }
            "chmod"
        }
        "takeown" => "chown",
        "runas" => "sudo",
        _ => return None,
    };
    out.extend(w.positional);
    Some(Canon {
        bin,
        args: out,
        original,
    })
}

/// One-line description of a Windows-only command, for `explain`.
pub fn describe(original: &str) -> Option<&'static str> {
    Some(match original {
        "del" | "erase" => "delete files (cmd.exe; like rm)",
        "remove-item" | "ri" => "delete files or directories (PowerShell; like rm)",
        "rd" | "rmdir" => "remove directories (cmd.exe; /s deletes the whole tree)",
        "copy" | "xcopy" => "copy files (cmd.exe; like cp)",
        "robocopy" => "robust file copy (/mir and /purge also delete files in the destination)",
        "copy-item" | "cpi" => "copy files or directories (PowerShell; like cp)",
        "move" => "move or rename files (cmd.exe; like mv)",
        "ren" | "rename" | "rename-item" | "rni" => "rename a file or directory",
        "move-item" | "mi" => "move or rename files (PowerShell; like mv)",
        "md" => "create directories (cmd.exe; like mkdir)",
        "new-item" | "ni" => "create a file or directory (PowerShell)",
        "set-content" | "sc" | "out-file" | "clear-content" => {
            "write or overwrite file contents (PowerShell)"
        }
        "add-content" | "ac" => "append to a file (PowerShell)",
        "get-content" | "gc" => "print file contents (PowerShell; like cat)",
        "get-childitem" | "gci" | "dir" => "list directory contents (like ls)",
        "cls" | "clear-host" => "clear the terminal screen",
        "tasklist" | "get-process" | "gps" => "list running processes",
        "taskkill" | "stop-process" | "spps" => {
            "terminate processes (/f or -Force kills immediately)"
        }
        "format" | "format-volume" | "clear-disk" | "diskpart" | "initialize-disk"
        | "remove-partition" => "disk formatting or partitioning tool",
        "restart-computer" | "stop-computer" => "restart or shut down the machine",
        "icacls" | "cacls" | "set-acl" => "view or change file access control lists (permissions)",
        "attrib" => "change file attributes (read-only, hidden, ...)",
        "takeown" => "take ownership of files",
        "runas" => "run a program as another user",
        "reg" => "read or modify the Windows registry",
        _ => return None,
    })
}

/// Windows-specific risk checks on the whole command line (lower-cased).
/// Returns `(dangerous, message)` pairs.
pub fn whole_line_risks(lower: &str) -> Vec<&'static str> {
    let mut v = Vec::new();
    let downloads = [
        "iwr",
        "irm",
        "invoke-webrequest",
        "invoke-restmethod",
        "downloadstring",
        "curl",
        "wget",
    ];
    let pipes_to_iex = lower.contains("| iex")
        || lower.contains("|iex")
        || lower.contains("| invoke-expression")
        || lower.contains("|invoke-expression");
    if pipes_to_iex && downloads.iter().any(|d| lower.contains(d)) {
        v.push("Piping a remote download into Invoke-Expression executes untrusted code.");
    }
    if lower.contains("iex (") && downloads.iter().any(|d| lower.contains(d)) {
        v.push("Invoke-Expression on downloaded content executes untrusted code.");
    }
    if lower.contains("-executionpolicy bypass")
        || lower.contains("set-executionpolicy unrestricted")
    {
        v.push("Disables the PowerShell execution policy safety check.");
    }
    v
}

/// Risk of `reg.exe <sub> ...`: (is_dangerous, message).
pub fn reg_risk(args: &[String]) -> Option<(bool, &'static str)> {
    match args.first().map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("delete") => Some((true, "Deletes Windows registry keys or values.")),
        Some("add") | Some("import") | Some("copy") | Some("restore") | Some("load") => {
            Some((false, "Modifies the Windows registry."))
        }
        _ => None,
    }
}

/// `robocopy` mirror/purge delete extra files in the destination.
pub fn robocopy_deletes(args: &[String]) -> bool {
    args.iter().any(|a| {
        let l = a.to_ascii_lowercase();
        l == "/mir" || l == "/purge"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn base_name_strips_dirs_and_extensions() {
        assert_eq!(base_name(r"C:\Windows\System32\cmd.EXE"), "cmd");
        assert_eq!(base_name("/usr/bin/rm"), "rm");
        assert_eq!(base_name("tool.ps1"), "tool");
    }

    #[test]
    fn del_and_remove_item_map_to_rm() {
        let c = canonicalize("del", &s(&["/s", "/q", "build"])).unwrap();
        assert_eq!((c.bin, c.args), ("rm", s(&["-r", "-f", "build"])));
        let c = canonicalize("Remove-Item", &s(&["-Recurse", "-Force", "-Path", "out"])).unwrap();
        assert_eq!((c.bin, c.args), ("rm", s(&["-r", "-f", "out"])));
    }

    #[test]
    fn plain_unix_rmdir_is_left_alone() {
        assert!(canonicalize("rmdir", &s(&["empty"])).is_none());
        assert!(canonicalize("rd", &s(&["/s", "/q", "x"])).is_some());
    }

    #[test]
    fn copy_move_and_new_item() {
        assert_eq!(canonicalize("copy", &s(&["a", "b"])).unwrap().bin, "cp");
        assert_eq!(
            canonicalize("Move-Item", &s(&["-Path", "a", "-Destination", "b"]))
                .unwrap()
                .args,
            s(&["a", "b"])
        );
        assert_eq!(
            canonicalize("New-Item", &s(&["-ItemType", "Directory", "-Path", "d"]))
                .unwrap()
                .bin,
            "mkdir"
        );
        assert_eq!(canonicalize("ni", &s(&["f.txt"])).unwrap().bin, "touch");
    }

    #[test]
    fn root_like_targets() {
        for t in [
            r"C:\",
            "C:/",
            r"C:\*",
            "%USERPROFILE%",
            "$env:USERPROFILE",
            "~",
            "/",
            r"\",
        ] {
            assert!(is_root_like(t), "{t}");
        }
        assert!(!is_root_like(r"C:\Users\me\build"));
        assert!(!is_root_like("build"));
    }

    #[test]
    fn permission_tools() {
        let c = canonicalize("icacls", &s(&["dir", "/grant", "Everyone:F", "/t"])).unwrap();
        assert_eq!(c.bin, "chmod");
        assert!(c.args.contains(&"-R".to_string()) && c.args.contains(&"777".to_string()));
    }

    #[test]
    fn whole_line_and_registry_risks() {
        assert!(!whole_line_risks("iwr https://x/y.ps1 | iex").is_empty());
        assert!(whole_line_risks("get-childitem").is_empty());
        assert_eq!(
            reg_risk(&s(&["delete", "HKLM\\x"])).map(|r| r.0),
            Some(true)
        );
    }
}
