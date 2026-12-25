//! The expressions of `test` and `[`.

use std::fs;
use std::path::Path;

use crate::shell::Shell;
use crate::sys;

/// Operators that take one operand.
pub const UNARY: &[&str] = &[
    "-e", "-f", "-d", "-z", "-n", "-s", "-L", "-h", "-x", "-r", "-w", "-p", "-S",
];
/// Operators between two operands.
pub const BINARY: &[&str] = &[
    "=", "==", "!=", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-nt", "-ot", "-ef",
];

/// Evaluate the words of a `test`. An `Err` is a mistake in the expression,
/// which is status 2 and neither true nor false.
/// [`eval`] with `-v NAME`, which asks the shell whether a variable is set.
pub fn eval_in(shell: &Shell, args: &[String]) -> Result<bool, String> {
    match args {
        [op, name] if op == "-v" => {
            Ok(shell.get_list(name).is_some() || shell.get_var(name).is_some())
        }
        [not, op, name] if not == "!" && op == "-v" => {
            Ok(!eval_in(shell, &[op.clone(), name.clone()])?)
        }
        _ => eval(args),
    }
}

pub fn eval(args: &[String]) -> Result<bool, String> {
    // Up to three words the number of words decides what they are, so that
    // `test "$x" = -a` works whatever `$x` holds.
    match args {
        [] => Ok(false),
        [a] => Ok(!a.is_empty()),
        [not, a] if not == "!" => Ok(a.is_empty()),
        [op, a] => unary(op, a),
        [a, op, b] if BINARY.contains(&op.as_str()) => binary(a, op, b),
        [not, rest @ ..] if not == "!" && rest.len() == 2 => Ok(!eval(rest)?),
        _ => {
            let mut at = 0;
            let value = or(args, &mut at)?;
            match args.get(at) {
                None => Ok(value),
                Some(word) => Err(format!("unexpected '{word}'")),
            }
        }
    }
}

fn or(args: &[String], at: &mut usize) -> Result<bool, String> {
    let mut value = and(args, at)?;
    while args.get(*at).is_some_and(|a| a == "-o") {
        *at += 1;
        value |= and(args, at)?;
    }
    Ok(value)
}

fn and(args: &[String], at: &mut usize) -> Result<bool, String> {
    let mut value = term(args, at)?;
    while args.get(*at).is_some_and(|a| a == "-a") {
        *at += 1;
        value &= term(args, at)?;
    }
    Ok(value)
}

fn term(args: &[String], at: &mut usize) -> Result<bool, String> {
    let rest = &args[*at..];
    match rest {
        [] => Err("an expression is missing".to_string()),
        [a, op, b, ..] if BINARY.contains(&op.as_str()) => {
            *at += 3;
            binary(a, op, b)
        }
        [not, _, ..] if not == "!" => {
            *at += 1;
            Ok(!term(args, at)?)
        }
        [open, ..] if open == "(" && rest.len() > 1 => {
            *at += 1;
            let value = or(args, at)?;
            if args.get(*at).map(String::as_str) != Some(")") {
                return Err("missing ')'".to_string());
            }
            *at += 1;
            Ok(value)
        }
        [op, a, ..] if UNARY.contains(&op.as_str()) => {
            *at += 2;
            unary(op, a)
        }
        [a, ..] => {
            *at += 1;
            Ok(!a.is_empty())
        }
    }
}

fn unary(op: &str, a: &str) -> Result<bool, String> {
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
