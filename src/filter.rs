//! `where` and `sort-by`: filter and sort the rows of a table.
//!
//! The rows come straight from a builtin such as `files` earlier in the
//! pipeline, or from a JSON array of objects on standard input.

use std::cmp::Ordering;
use std::io::{IsTerminal, Read};

use serde_json::Value;

use crate::ansi::strip_ansi;
use crate::ioctx;
use crate::table::Table;

const OPERATORS: &[&str] = &["=", "==", "!=", ">", ">=", "<", "<=", "contains"];

pub fn is_operator(s: &str) -> bool {
    OPERATORS.contains(&s)
}

struct Test {
    col: usize,
    op: String,
    value: String,
}

/// `where COLUMN OP VALUE [and|or COLUMN OP VALUE]... [--json]`
pub fn cmd_where(args: &[String]) -> i32 {
    run("where", args, |table, args| {
        // `or` separates groups of tests joined by `and`.
        let mut groups: Vec<Vec<Test>> = vec![Vec::new()];
        for chunk in args.chunks(4) {
            let [col, op, value, rest @ ..] = chunk else {
                return Err("usage: where COLUMN OP VALUE [and|or COLUMN OP VALUE]...".into());
            };
            if !is_operator(op) {
                return Err(format!(
                    "unknown operator '{op}' (use one of: {})",
                    OPERATORS.join(" ")
                ));
            }
            if let Some(group) = groups.last_mut() {
                group.push(Test {
                    col: column(&table, col)?,
                    op: op.clone(),
                    value: value.clone(),
                });
            }
            match rest.first().map(String::as_str) {
                Some("or") => groups.push(Vec::new()),
                None | Some("and") => {}
                Some(w) => return Err(format!("expected 'and' or 'or', found '{w}'")),
            }
        }
        if args.len() % 4 != 3 {
            return Err("expected COLUMN OP VALUE after 'and' or 'or'".into());
        }
        let keep = (0..table.rows.len())
            .filter(|&row| {
                groups
                    .iter()
                    .any(|g| g.iter().all(|t| test_cell(&table, row, t)))
            })
            .collect::<Vec<_>>();
        Ok(pick_rows(&table, &keep))
    })
}

/// `sort-by COLUMN [-r] [--json]`
pub fn cmd_sort_by(args: &[String]) -> i32 {
    run("sort-by", args, |table, args| {
        let reverse = args.iter().any(|a| a == "-r" || a == "--reverse");
        let names: Vec<&String> = args
            .iter()
            .filter(|a| *a != "-r" && *a != "--reverse")
            .collect();
        let [name] = names[..] else {
            return Err("usage: sort-by COLUMN [-r]".into());
        };
        let col = column(&table, name)?;
        let numbers: Vec<Option<f64>> = (0..table.rows.len())
            .map(|r| cell_number(&table, r, col))
            .collect();
        let texts: Vec<String> = (0..table.rows.len())
            .map(|r| cell_text(&table, r, col).to_lowercase())
            .collect();
        let numeric = numbers.iter().any(Option::is_some);
        let mut order: Vec<usize> = (0..table.rows.len()).collect();
        order.sort_by(|&a, &b| {
            let ord = match (numbers[a], numbers[b]) {
                (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
                // Cells without a number, such as the size of a directory,
                // go last in either direction.
                (Some(_), None) => return Ordering::Less,
                (None, Some(_)) => return Ordering::Greater,
                (None, None) if numeric => return Ordering::Equal,
                (None, None) => texts[a].cmp(&texts[b]),
            };
            if reverse {
                ord.reverse()
            } else {
                ord
            }
        });
        Ok(pick_rows(&table, &order))
    })
}

fn run(
    name: &str,
    args: &[String],
    f: impl FnOnce(Table, &[String]) -> Result<Table, String>,
) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let args: Vec<String> = args.iter().filter(|a| *a != "--json").cloned().collect();
    match read_table().and_then(|t| f(t, &args)) {
        Ok(table) => {
            table.emit(json);
            0
        }
        Err(e) => {
            errln!("intentshell: {name}: {e}");
            2
        }
    }
}

fn read_table() -> Result<Table, String> {
    if let Some(t) = ioctx::take_table() {
        return Ok(t);
    }
    let mut bytes = Vec::new();
    match ioctx::stdin_file() {
        Ok(Some(mut f)) => f.read_to_end(&mut bytes),
        // Do not wait for someone to type JSON.
        Ok(None) if std::io::stdin().is_terminal() => Ok(0),
        Ok(None) => std::io::stdin().read_to_end(&mut bytes),
        Err(e) => Err(e),
    }
    .map_err(|e| format!("reading input: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    if text.trim().is_empty() {
        return Err("no input (pipe a table such as `files` or a JSON array into it)".into());
    }
    let rows = match serde_json::from_str(&text) {
        Ok(Value::Array(rows)) => rows,
        _ => return Err("the input is neither a table nor a JSON array".into()),
    };
    table_from_json(rows)
}

fn table_from_json(rows: Vec<Value>) -> Result<Table, String> {
    let mut headers: Vec<String> = Vec::new();
    for row in &rows {
        let Value::Object(map) = row else {
            return Err("the JSON array must contain objects".into());
        };
        for k in map.keys() {
            if !headers.contains(k) {
                headers.push(k.clone());
            }
        }
    }
    let mut table = Table::new(headers.clone());
    for row in &rows {
        let cells: Vec<String> = headers
            .iter()
            .map(|h| match row.get(h) {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
            })
            .collect();
        table.add_row(cells);
    }
    table.origin = rows;
    Ok(table)
}

/// Columns go by their heading or their JSON key, ignoring case.
fn column(table: &Table, name: &str) -> Result<usize, String> {
    let key = |s: &str| s.to_lowercase().replace(' ', "_");
    let found = table.headers.iter().position(|h| key(h) == key(name));
    match found {
        Some(i) => Ok(i),
        // An empty JSON array has no columns to check against.
        None if table.headers.is_empty() => Ok(0),
        None => Err(format!(
            "no column '{name}' (columns: {})",
            table
                .headers
                .iter()
                .map(|h| key(h))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn pick_rows(table: &Table, order: &[usize]) -> Table {
    let mut out = Table::new(table.headers.clone());
    out.max_width = table.max_width;
    for &row in order {
        out.add_row(table.rows[row].clone());
        for col in 0..table.headers.len() {
            if let Some(v) = table.exact.get(&(row, col)) {
                out.set_exact(col, *v);
            }
        }
        if let Some(v) = table.origin.get(row) {
            out.origin.push(v.clone());
        }
    }
    out
}

fn cell_text(table: &Table, row: usize, col: usize) -> String {
    table.rows[row]
        .get(col)
        .map(|s| strip_ansi(s))
        .unwrap_or_default()
}

fn cell_number(table: &Table, row: usize, col: usize) -> Option<f64> {
    if let Some(v) = table.exact.get(&(row, col)) {
        return Some(*v);
    }
    let text = cell_text(table, row, col);
    parse_quantity(&text, text.trim_end().ends_with(" ago"))
}

fn test_cell(table: &Table, row: usize, t: &Test) -> bool {
    let text = cell_text(table, row, t.col);
    if t.op == "contains" {
        return text.to_lowercase().contains(&t.value.to_lowercase());
    }
    // `m` is minutes for a time and megabytes for anything else.
    let is_time = text.trim_end().ends_with(" ago");
    let ord = match (
        cell_number(table, row, t.col),
        parse_quantity(&t.value, is_time),
    ) {
        (Some(a), Some(b)) => a.partial_cmp(&b),
        // A number has no order relative to text such as `-`.
        (None, Some(_)) | (Some(_), None) if !matches!(t.op.as_str(), "=" | "==" | "!=") => None,
        _ => Some(text.as_str().cmp(t.value.as_str())),
    };
    match (t.op.as_str(), ord) {
        ("=" | "==", o) => o == Some(Ordering::Equal),
        ("!=", o) => o != Some(Ordering::Equal),
        (_, None) => false,
        (">", Some(o)) => o == Ordering::Greater,
        (">=", Some(o)) => o != Ordering::Less,
        ("<", Some(o)) => o == Ordering::Less,
        ("<=", Some(o)) => o != Ordering::Greater,
        _ => false,
    }
}

/// `42`, `1.5%`, `10 MB`, `1.2G` or, with `time`, `3h ago` and `7d`.
/// Sizes come out in bytes and times in seconds.
fn parse_quantity(text: &str, time: bool) -> Option<f64> {
    let text = text.trim();
    let text = text.strip_suffix(" ago").unwrap_or(text);
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
        .unwrap_or(text.len());
    let number: f64 = text[..split].parse().ok()?;
    let unit = text[split..].trim().to_lowercase();
    let factor = if time {
        match unit.as_str() {
            "" | "s" => 1.0,
            "m" | "min" => 60.0,
            "h" => 3600.0,
            "d" => 86_400.0,
            "w" => 604_800.0,
            _ => return None,
        }
    } else {
        let power = match unit.as_str() {
            "" | "b" | "%" => 0,
            "k" | "kb" | "ki" | "kib" => 1,
            "m" | "mb" | "mi" | "mib" => 2,
            "g" | "gb" | "gi" | "gib" => 3,
            "t" | "tb" | "ti" | "tib" => 4,
            "p" | "pb" | "pi" | "pib" => 5,
            _ => return None,
        };
        1024f64.powi(power)
    };
    Some(number * factor)
}
