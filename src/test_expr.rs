//! The expressions of `test` and `[`.

use std::fs;
use std::path::Path;

use crate::shell::Shell;
use crate::sys;

/// Operators that take one operand.
pub const UNARY: &[&str] = &[
    "-e", "-f", "-d", "-z", "-n", "-s", "-L", "-h", "-x", "-r", "-w", "-p", "-S", "-v", "-o", "-t",
    "-b", "-c", "-g", "-u", "-k", "-O", "-G", "-N",
];
/// Operators between two operands.
pub const BINARY: &[&str] = &[
    "=", "==", "!=", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-nt", "-ot", "-ef", "<", ">",
];

/// Evaluate the words of a `test`. An `Err` is a mistake in the expression,
/// which is status 2 and neither true nor false.
pub fn eval(shell: &Shell, args: &[String]) -> Result<bool, String> {
    // Up to three words the number of words decides what they are, so that
    // `test "$x" = -a` works whatever `$x` holds.
    match args {
        [] => Ok(false),
        [a] => Ok(!a.is_empty()),
        [not, a] if not == "!" => Ok(a.is_empty()),
        // `-a FILE` is an old way to write `-e FILE`.
        [op, a] if op == "-a" => unary(shell, "-e", a),
        [op, a] => unary(shell, op, a),
        [a, op, b] if BINARY.contains(&op.as_str()) => binary(a, op, b),
        [not, rest @ ..] if not == "!" && rest.len() == 2 => Ok(!eval(shell, rest)?),
        _ => {
            let mut at = 0;
            let value = or(shell, args, &mut at)?;
            match args.get(at) {
                None => Ok(value),
                Some(word) => Err(format!("unexpected '{word}'")),
            }
        }
    }
}

fn or(shell: &Shell, args: &[String], at: &mut usize) -> Result<bool, String> {
    let mut value = and(shell, args, at)?;
    while args.get(*at).is_some_and(|a| a == "-o") {
        *at += 1;
        value |= and(shell, args, at)?;
    }
    Ok(value)
}

fn and(shell: &Shell, args: &[String], at: &mut usize) -> Result<bool, String> {
    let mut value = term(shell, args, at)?;
    while args.get(*at).is_some_and(|a| a == "-a") {
        *at += 1;
        value &= term(shell, args, at)?;
    }
    Ok(value)
}

fn term(shell: &Shell, args: &[String], at: &mut usize) -> Result<bool, String> {
    let rest = &args[*at..];
    match rest {
        [] => Err("an expression is missing".to_string()),
        [a, op, b, ..] if BINARY.contains(&op.as_str()) => {
            *at += 3;
            binary(a, op, b)
        }
        [not, _, ..] if not == "!" => {
            *at += 1;
            Ok(!term(shell, args, at)?)
        }
        [open, ..] if open == "(" && rest.len() > 1 => {
            *at += 1;
            let value = or(shell, args, at)?;
            if args.get(*at).map(String::as_str) != Some(")") {
                return Err("missing ')'".to_string());
            }
            *at += 1;
            Ok(value)
        }
        [op, a, ..] if UNARY.contains(&op.as_str()) => {
            *at += 2;
            unary(shell, op, a)
        }
        [a, ..] => {
            *at += 1;
            Ok(!a.is_empty())
        }
    }
}

fn unary(shell: &Shell, op: &str, a: &str) -> Result<bool, String> {
    let path = Path::new(a);
    let meta = || fs::metadata(path);
    Ok(match op {
        "-z" => a.is_empty(),
        "-n" => !a.is_empty(),
        "-e" => path.exists(),
        "-f" => path.is_file(),
        "-d" => path.is_dir(),
        "-s" => meta().is_ok_and(|m| m.len() > 0),
        "-L" | "-h" => fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()),
        "-x" => meta().is_ok_and(|m| sys::is_executable(path, &m)),
        "-r" => sys::can_read(path),
        "-w" => sys::can_write(path),
        "-p" => meta().is_ok_and(|m| sys::is_fifo(&m)),
        "-S" => meta().is_ok_and(|m| sys::is_socket(&m)),
        "-v" => shell.get_list(a).is_some() || shell.get_var(a).is_some(),
        "-o" => crate::builtins::option_is_on(shell, a).unwrap_or(false),
        "-t" => match a.trim().parse() {
            Ok(fd) => crate::ioctx::is_terminal(fd),
            Err(_) => return Err(format!("{op}: '{a}' is not a whole number")),
        },
        "-O" => path.exists() && sys::owned_by_me(path),
        // Changed since it was last read.
        "-N" => meta().is_ok_and(|m| match (m.modified(), m.accessed()) {
            (Ok(modified), Ok(read)) => modified >= read,
            _ => false,
        }),
        "-b" | "-c" | "-g" | "-u" | "-k" | "-G" => {
            let test = op.chars().nth(1).unwrap_or('-');
            meta().is_ok_and(|m| sys::file_test(test, &m))
        }
        _ => return Err(format!("unknown operator '{op}'")),
    })
}

fn binary(a: &str, op: &str, b: &str) -> Result<bool, String> {
    let number = |s: &str| {
        s.trim()
            .parse::<i64>()
            .map_err(|_| format!("{op}: '{s}' is not a whole number"))
    };
    let modified = |p: &str| fs::metadata(p).and_then(|m| m.modified()).ok();
    Ok(match op {
        "=" | "==" => a == b,
        "!=" => a != b,
        "<" => a < b,
        ">" => a > b,
        "-eq" => number(a)? == number(b)?,
        "-ne" => number(a)? != number(b)?,
        "-lt" => number(a)? < number(b)?,
        "-le" => number(a)? <= number(b)?,
        "-gt" => number(a)? > number(b)?,
        "-ge" => number(a)? >= number(b)?,
        // A file that exists is newer than one that does not.
        "-nt" => modified(a).is_some_and(|x| modified(b).map_or(true, |y| x > y)),
        "-ot" => modified(b).is_some_and(|y| modified(a).map_or(true, |x| x < y)),
        "-ef" => sys::same_file(Path::new(a), Path::new(b)),
        _ => return Err(format!("unknown operator '{op}'")),
    })
}
