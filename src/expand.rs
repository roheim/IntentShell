use std::fs;
use std::path::{Path, PathBuf};

use crate::arith::Num;
use crate::ast::{ParamOp, Word, WordPart};
use crate::pattern::{escape, is_pattern, opens_group, Pattern};
use crate::shell::Shell;

pub fn expand_words(shell: &mut Shell, words: &[Word]) -> Vec<String> {
    let mut out = Vec::new();
    // `local x=$y` is an assignment, which is not split into words.
    let declares = shell.options.sh
        && words
            .first()
            .and_then(Word::as_literal)
            .is_some_and(|w| DECLARING.contains(&w.as_str()));
    for w in words {
        if declares && crate::parser::try_split_assignment(w).is_some() {
            out.push(expand_word_single(shell, w));
            continue;
        }
        let expanded = expand_word_with_glob(shell, w);
        out.extend(expanded);
    }
    out
}

/// Builtins that take assignments as arguments.
const DECLARING: &[&str] = &["declare", "export", "local", "readonly", "typeset"];

/// A word as a regular expression: what was quoted matches as it is.
pub(crate) fn expand_regex(shell: &mut Shell, word: &Word) -> String {
    let mut out = String::new();
    for part in &word.parts {
        let quoted = matches!(part, WordPart::SingleQuoted(_) | WordPart::DoubleQuoted(_));
        let one = Word {
            parts: vec![part.clone()],
        };
        for c in expand_word_single(shell, &one).chars() {
            if quoted && ".[]()*+?{}|^$\\".contains(c) {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

/// Expand to exactly one string; several items are joined by spaces.
pub fn expand_word_single(shell: &mut Shell, word: &Word) -> String {
    let fields = expand_fields(shell, &word.parts);
    let texts: Vec<String> = fields.into_iter().map(|f| f.text).collect();
    texts.join(" ")
}

pub fn expand_word_with_glob(shell: &mut Shell, word: &Word) -> Vec<String> {
    let words = match shell.options.no_braces {
        true => None,
        false => crate::brace::expand(word),
    };
    if let Some(words) = words {
        // `{a,}` gives one word less, as an empty one is dropped.
        let words = words.iter().filter(|w| !w.parts.is_empty());
        return words.flat_map(|w| expand_braced(shell, w)).collect();
    }
    expand_braced(shell, word)
}

/// [`expand_word_with_glob`] for a word without braces left to expand.
fn expand_braced(shell: &mut Shell, word: &Word) -> Vec<String> {
    let mut out = Vec::new();
    let mut fields = Fields::default();
    if shell.options.sh {
        let ifs = shell.get_var("IFS");
        fields.separators = Some(ifs.unwrap_or_else(|| " \t\n".to_string()));
    }
    add_parts(shell, &word.parts, &mut fields);
    for f in fields.finish() {
        let matches = if f.glob && !shell.noglob {
            expand_glob(shell, &f.pattern)
        } else {
            Vec::new()
        };
        if !matches.is_empty() {
            out.extend(matches);
            continue;
        }
        if f.glob && !shell.noglob {
            if shell.shopt.is_on("failglob") {
                errln!("intentshell: no match: {}", f.text);
                shell.expand_failed = true;
            }
            if shell.shopt.is_on("nullglob") {
                continue;
            }
        }
        out.push(f.text);
    }
    out
}

/// The value of a variable or of an assignment.
pub enum Value {
    Text(String),
    List(Vec<String>),
}

impl Value {
    pub fn into_text(self) -> String {
        match self {
            Value::Text(s) => s,
            Value::List(items) => items.join(" "),
        }
    }
}

/// Expand the right-hand side of an assignment. `[a b]` and an unquoted list
/// variable on its own give a list, everything else text.
pub fn expand_value(shell: &mut Shell, word: &Word) -> Value {
    // Under `set -o sh` only a list written out is one.
    let sh = shell.options.sh;
    match word.parts.as_slice() {
        // `[a-z]` is a pattern there.
        [WordPart::List {
            items,
            brackets: true,
        }] if sh && items.len() < 2 => {
            let inner = items.first().map(|w| expand_word_single(shell, w));
            Value::Text(format!("[{}]", inner.unwrap_or_default()))
        }
        [WordPart::List { items, .. }] => {
            let mut out = Vec::new();
            for item in items {
                match item.parts.as_slice() {
                    // One item per line of output.
                    [WordPart::CmdSubst(cmd)] if !sh => {
                        out.extend(command_output(shell, cmd).lines().map(str::to_string));
                    }
                    _ => out.extend(expand_word_with_glob(shell, item)),
                }
            }
            Value::List(out)
        }
        [WordPart::Pairs(items)] => {
            // Without their keys; `assign_pairs` is for those.
            let texts = items.iter().map(|(_, v)| expand_word_single(shell, v));
            Value::List(texts.collect())
        }
        [WordPart::Var(name)] if name != "@" && !sh => match shell.get_list(name) {
            Some(items) => Value::List(items.to_vec()),
            None => Value::Text(expand_word_single(shell, word)),
        },
        [WordPart::Param { name, op, .. }] if name != "@" && !sh => expand_param(shell, name, op),
        _ => Value::Text(expand_word_single(shell, word)),
    }
}

/// One of the words that a source word expands to.
#[derive(Default)]
struct Field {
    text: String,
    /// `text` as a pattern, in which only characters written unquoted are
    /// special.
    pattern: String,
    /// Contains an unquoted pattern character.
    glob: bool,
}

/// Collects fields. Only lists and `$@` ever start a new one.
#[derive(Default)]
struct Fields {
    done: Vec<Field>,
    cur: Option<Field>,
    /// `set -o sh`: split what variables hold at these characters.
    separators: Option<String>,
}

impl Fields {
    fn cur(&mut self) -> &mut Field {
        self.cur.get_or_insert_with(Field::default)
    }

    /// Add text in which no character is special.
    fn push(&mut self, s: &str) {
        let f = self.cur();
        f.text.push_str(s);
        f.pattern.push_str(&escape(s));
    }

    fn finish(mut self) -> Vec<Field> {
        self.done.extend(self.cur.take());
        self.done
    }

    /// Add what an unquoted expansion gave under `set -o sh`: patterns in it
    /// count, and it may be split into words.
    fn push_active(&mut self, s: &str) {
        let Some(separators) = self.separators.clone() else {
            let f = self.cur();
            f.text.push_str(s);
            f.pattern.push_str(s);
            return;
        };
        // White space ended a word, so the next separator adds no empty one.
        let mut ended = false;
        for c in s.chars() {
            if !separators.contains(c) {
                ended = false;
                let f = self.cur();
                f.glob |= matches!(c, '*' | '?' | '[')
                    || (f.pattern.chars().next_back()).is_some_and(|p| opens_group(p, Some(c)));
                f.text.push(c);
                f.pattern.push(c);
            } else if let Some(field) = self.cur.take() {
                self.done.push(field);
                ended = c.is_whitespace();
            } else if !c.is_whitespace() {
                if !ended {
                    self.done.push(Field::default());
                }
                ended = false;
            }
        }
    }

    /// The first item joins the text before it, the last the text after it.
    fn push_items(&mut self, items: &[String]) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.done.extend(self.cur.take());
            }
            self.push(item);
        }
    }

    fn push_value(&mut self, v: Value) {
        match v {
            Value::Text(s) => self.push(&s),
            Value::List(items) => self.push_items(&items),
        }
    }
}

fn expand_fields(shell: &mut Shell, parts: &[WordPart]) -> Vec<Field> {
    let mut f = Fields::default();
    add_parts(shell, parts, &mut f);
    f.finish()
}

fn add_parts(shell: &mut Shell, parts: &[WordPart], f: &mut Fields) {
    for (idx, part) in parts.iter().enumerate() {
        match part {
            WordPart::Literal(s) => {
                let text = if idx == 0 { expand_tilde(s) } else { s.clone() };
                let cur = f.cur();
                cur.glob |= is_pattern(&text);
                cur.text.push_str(&text);
                cur.pattern.push_str(&text.replace('\\', "\\\\"));
            }
            WordPart::DoubleQuoted(inner) => {
                // `"$@"` and `"${@:2}"` keep one word for each argument.
                let is_args = |p: &WordPart| match p {
                    WordPart::Var(n) => n == "@",
                    WordPart::Param { name, op, .. } => match op {
                        ParamOp::Substring { .. } => name == "@",
                        ParamOp::All { star, .. }
                        | ParamOp::Keys { star }
                        | ParamOp::Names { star } => !star,
                        _ => false,
                    },
                    _ => false,
                };
                // `"${a[*]}"` is joined with the first character of `IFS`.
                let is_joined = |p: &WordPart| {
                    matches!(
                        p,
                        WordPart::Param {
                            op: ParamOp::All { star: true, .. }
                                | ParamOp::Keys { star: true }
                                | ParamOp::Names { star: true },
                            ..
                        }
                    )
                };
                if inner.is_empty() {
                    f.push("");
                }
                for p in inner {
                    if is_args(p) {
                        match p {
                            WordPart::Var(_) => f.push_items(&shell.positional_args.clone()),
                            _ => f.push_value(expand_part(shell, p)),
                        }
                    } else if is_joined(p) {
                        let text = match expand_part(shell, p) {
                            Value::List(items) => items.join(&shell.separator()),
                            Value::Text(s) => s,
                        };
                        f.push(&text);
                    } else {
                        let s = expand_part(shell, p).into_text();
                        f.push(&s);
                    }
                }
            }
            WordPart::Var(_)
            | WordPart::Param { .. }
            | WordPart::CmdSubst(_)
            | WordPart::Arith(_)
                if shell.options.sh =>
            {
                // `${1+"$@"}`: the word there has quotes of its own.
                if let Some(word) = chosen_operand(shell, part) {
                    for part in &word.parts {
                        match part {
                            // Blanks between its words split it.
                            WordPart::Literal(s) => f.push_active(&expand_tilde(s)),
                            part => add_parts(shell, std::slice::from_ref(part), f),
                        }
                    }
                    continue;
                }
                match expand_part(shell, part) {
                    Value::Text(s) => f.push_active(&s),
                    Value::List(items) => {
                        for (i, item) in items.iter().enumerate() {
                            if i > 0 {
                                let ended = f.cur.take();
                                f.done.extend(ended);
                            }
                            f.push_active(item);
                        }
                    }
                }
            }
            _ => {
                let v = expand_part(shell, part);
                f.push_value(v);
            }
        }
    }
}

/// The word that `${x:-word}` or `${x:+word}` comes to, if it does.
fn chosen_operand<'a>(shell: &Shell, part: &'a WordPart) -> Option<&'a Word> {
    let WordPart::Param { name, op, .. } = part else {
        return None;
    };
    let value = match name.as_str() {
        "@" | "*" => (!shell.positional_args.is_empty()).then(|| shell.positional_args.join(" ")),
        _ => shell.get_var(name),
    };
    let (op, there) = match op {
        ParamOp::IfUnset(op) => (&**op, value.is_some()),
        op => (op, value.is_some_and(|v| !v.is_empty())),
    };
    match op {
        ParamOp::Default(word) if !there => Some(word),
        ParamOp::Alternative(word) if there => Some(word),
        _ => None,
    }
}

/// Expand anything but unquoted literals and double-quoted text.
fn expand_part(shell: &mut Shell, part: &WordPart) -> Value {
    match part {
        WordPart::Literal(s) | WordPart::SingleQuoted(s) => Value::Text(s.clone()),
        WordPart::DoubleQuoted(_) => Value::Text(
            expand_fields(shell, std::slice::from_ref(part))
                .into_iter()
                .map(|f| f.text)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        WordPart::Var(name) => match whole_list(shell, name) {
            Some(items) => Value::List(items.to_vec()),
            None => Value::Text(value_of(shell, name)),
        },
        WordPart::Param { name, op, .. } => expand_param(shell, name, op),
        WordPart::List { .. } | WordPart::Pairs(_) => expand_value(
            shell,
            &Word {
                parts: vec![part.clone()],
            },
        ),
        WordPart::Arith(expr) => Value::Text(expand_arith(shell, expr).to_string()),
        WordPart::ProcSubst { reads, command } => {
            if let Some(skipped) = &mut shell.preview {
                let text = format!("{}({command})", if *reads { '>' } else { '<' });
                skipped.push(text.clone());
                return Value::Text(text);
            }
            match crate::procsub::start(shell, command, *reads) {
                Ok(path) => Value::Text(path),
                Err(e) => {
                    errln!("intentshell: process substitution: {e}");
                    shell.expand_failed = true;
                    Value::Text(String::new())
                }
            }
        }
        WordPart::CmdSubst(cmd) => {
            let captured = command_output(shell, cmd);
            Value::Text(captured.trim_end_matches(&['\n', '\r'][..]).to_string())
        }
    }
}

/// The items that `$name` stands for, if it is a list. Under `set -o sh` it is
/// the first item instead.
fn whole_list<'a>(shell: &'a Shell, name: &str) -> Option<&'a [String]> {
    let items = shell.get_list(name)?;
    // `$FUNCNAME` is the function that runs, in every mode.
    let first = shell.options.sh || shell.calls.list(name).is_some();
    (name == "@" || !first).then_some(items)
}

/// The text of `$name`. Under `set -u` an unset one is an error.
fn value_of(shell: &mut Shell, name: &str) -> String {
    if name != "@" && shell.get_list(name).is_some() && whole_list(shell, name).is_none() {
        return shell.get_var(&format!("{name}[0]")).unwrap_or_default();
    }
    shell.get_var(name).unwrap_or_else(|| {
        if shell.nounset {
            errln!("intentshell: {name}: unbound variable");
            shell.expand_failed = true;
            shell.expand_fatal = true;
        }
        String::new()
    })
}

fn command_output(shell: &mut Shell, cmd: &str) -> String {
    if let Some(skipped) = &mut shell.preview {
        let text = format!("$({cmd})");
        skipped.push(text.clone());
        return text;
    }
    let (text, status) = crate::exec::capture_command(shell, cmd);
    shell.subst_status = Some(status);
    text
}

/// Evaluate an arithmetic expression. An error is printed, and the command
/// that needed the value does not run.
/// Plain names are looked up by the evaluator; `${...}` with an operator and
/// `$(...)` are expanded first.
/// [`expand_arith`] where only a whole number makes sense.
pub(crate) fn expand_int(shell: &mut Shell, expr: &str) -> i64 {
    expand_arith(shell, expr).int().unwrap_or_else(|e| {
        errln!("intentshell: arithmetic: {e}");
        shell.expand_failed = true;
        0
    })
}

pub(crate) fn expand_arith(shell: &mut Shell, expr: &str) -> Num {
    let mut text = expr.to_string();
    if expr.contains("${") || expr.contains("$(") || expr.contains('`') {
        let chars: Vec<char> = expr.chars().collect();
        if let Ok(parts) = crate::lexer::lex_quoted_text(&chars, &mut 0) {
            text.clear();
            for p in &parts {
                match p {
                    WordPart::Literal(s) => text.push_str(s),
                    WordPart::Var(n) => text.push_str(&format!("${n}")),
                    _ => {
                        let v = expand_part(shell, p).into_text();
                        let mut v = v.trim().to_string();
                        // `$(date +%m)` gives 08, which is eight and not octal.
                        if let Ok(n) = v.parse::<i64>() {
                            v = n.to_string();
                        }
                        text.push_str(&format!("({})", if v.is_empty() { "0" } else { &v }));
                    }
                }
            }
        }
    }
    match crate::arith::eval_assigning(shell, &text) {
        Ok((value, assigned)) => {
            for (name, v) in assigned {
                shell.set_var(&name, &v.to_string());
            }
            value
        }
        Err(e) => {
            errln!("intentshell: arithmetic: {e}");
            shell.expand_failed = true;
            Num::Int(0)
        }
    }
}

fn expand_param(shell: &mut Shell, name: &str, op: &ParamOp) -> Value {
    // These operators are how a script asks about a variable that may be unset.
    let may_be_unset = matches!(
        op,
        ParamOp::Default(_)
            | ParamOp::Assign(_)
            | ParamOp::Alternative(_)
            | ParamOp::Required(_)
            | ParamOp::IfUnset(_)
    );
    if let Some(text) = describe(shell, name, op) {
        return text;
    }
    // `${@:2}` counts arguments, from `$0` as argument 0.
    if let ParamOp::Substring { offset, length } = op {
        if name == "@" || name == "*" {
            let offset = expand_int(shell, offset);
            let length = length.as_ref().map(|l| expand_int(shell, l));
            let mut all = vec![shell.script_name.clone()];
            all.extend(shell.positional_args.iter().cloned());
            let chosen = slice(&all, offset, length);
            return if name == "@" {
                Value::List(chosen.to_vec())
            } else {
                Value::Text(chosen.join(" "))
            };
        }
    }
    match op {
        ParamOp::Count => {
            let count = match shell.get_list(name) {
                Some(items) => items.len(),
                None => usize::from(shell.get_var(name).is_some()),
            };
            return Value::Text(count.to_string());
        }
        ParamOp::Names { .. } => return Value::List(shell.names_with(name)),
        ParamOp::Keys { .. } => return Value::List(shell.list_keys(name)),
        ParamOp::All { op, .. } => {
            let items = match shell.get_list(name) {
                Some(items) => items.to_vec(),
                None => shell.get_var(name).into_iter().collect(),
            };
            let items = Value::List(items);
            return match op {
                Some(op) => apply(shell, name, items, op),
                None => items,
            };
        }
        ParamOp::Index(index) => {
            let item = item_name(shell, name, index);
            return Value::Text(shell.get_var(&item).unwrap_or_default());
        }
        ParamOp::Item { index, op } => {
            let item = item_name(shell, name, index);
            let value = shell.get_var(&item).unwrap_or_default();
            return apply(shell, &item, Value::Text(value), op);
        }
        _ => {}
    }
    let base = match whole_list(shell, name) {
        Some(items) => Value::List(items.to_vec()),
        None if may_be_unset && shell.get_list(name).is_none() => {
            Value::Text(shell.get_var(name).unwrap_or_default())
        }
        None => Value::Text(value_of(shell, name)),
    };
    apply(shell, name, base, op)
}

/// `${name@A}`, `${name@K}` and `${name@k}`: a variable written as a command, or
/// the keys and items of a list.
fn describe(shell: &mut Shell, name: &str, op: &ParamOp) -> Option<Value> {
    // `[@]` and `[*]` are about the whole list, `[INDEX]` about one item.
    let (kind, whole, index) = match op {
        ParamOp::Transform(kind) => (*kind, false, None),
        ParamOp::All { op: Some(op), .. } => match &**op {
            ParamOp::Transform(kind) => (*kind, true, None),
            _ => return None,
        },
        ParamOp::Item { index, op } => match &**op {
            ParamOp::Transform(kind) => (*kind, false, Some(index)),
            _ => return None,
        },
        _ => return None,
    };
    if !matches!(kind, 'A' | 'K' | 'k') {
        return None;
    }
    if name == "@" || name == "*" {
        let all: Vec<String> = shell.positional_args.iter().map(|a| quoted(a)).collect();
        let set = if kind == 'A' { "set -- " } else { "" };
        return Some(Value::Text(format!("{set}{}", all.join(" "))));
    }
    let is_list = shell.get_list(name).is_some();
    if is_list && index.is_none() && (whole || !shell.options.sh) {
        if kind == 'A' {
            let text = crate::morecmds::declaration(shell, name);
            return Some(Value::Text(text.unwrap_or_default()));
        }
        let keys = shell.list_keys(name);
        let items = shell.get_list(name).unwrap_or_default().to_vec();
        let pairs = keys.into_iter().zip(items);
        return Some(if kind == 'k' {
            Value::List(pairs.flat_map(|(k, v)| [k, v]).collect())
        } else {
            let texts: Vec<String> = pairs.map(|(k, v)| format!("{k} {}", quoted(&v))).collect();
            Value::Text(texts.join(" "))
        });
    }
    let item = match index {
        Some(index) => item_name(shell, name, index),
        None if is_list => format!("{name}[0]"),
        None => name.to_string(),
    };
    let Some(value) = shell.get_var(&item).map(|v| quoted(&v)) else {
        return Some(Value::Text(String::new()));
    };
    let flags = shell.flags_of(name);
    Some(Value::Text(match (kind, flags.as_str()) {
        ('A', "") => format!("{name}={value}"),
        ('A', flags) => format!("declare -{flags} {name}={value}"),
        _ => value,
    }))
}

/// `name[index]` with the index worked out: the text of a key for a list with
/// names, else a number.
pub(crate) fn item_name(shell: &mut Shell, name: &str, index: &str) -> String {
    if !shell.is_map(name) {
        return format!("{name}[{}]", expand_int(shell, index));
    }
    let chars: Vec<char> = index.chars().collect();
    let key = match crate::lexer::lex_key(&chars) {
        Ok(word) => expand_word_single(shell, &word),
        Err(_) => index.to_string(),
    };
    format!("{name}[{key}]")
}

/// Work the operator `op` of `${name...}` out for the value `base`.
fn apply(shell: &mut Shell, name: &str, base: Value, op: &ParamOp) -> Value {
    let empty = match &base {
        Value::Text(s) => s.is_empty(),
        Value::List(items) => items.is_empty(),
    };
    let map = |f: &dyn Fn(&str) -> String| match &base {
        Value::Text(s) => Value::Text(f(s)),
        Value::List(items) => Value::List(items.iter().map(|s| f(s)).collect()),
    };
    match op {
        ParamOp::IfUnset(op) => {
            let set = match &base {
                Value::List(items) => !items.is_empty(),
                Value::Text(_) => shell.get_var(name).is_some(),
            };
            match &**op {
                ParamOp::Alternative(w) if set => Value::Text(expand_word_single(shell, w)),
                _ if set => base,
                op => apply(shell, name, Value::Text(String::new()), op),
            }
        }
        ParamOp::Default(w) if empty => Value::Text(expand_word_single(shell, w)),
        ParamOp::Assign(w) if empty => {
            let v = expand_word_single(shell, w);
            if crate::parser::is_valid_ident(name) || crate::shell::split_item(name).is_some() {
                shell.set_var(name, &v);
            }
            Value::Text(v)
        }
        ParamOp::Alternative(_) if empty => Value::Text(String::new()),
        ParamOp::Alternative(w) => Value::Text(expand_word_single(shell, w)),
        ParamOp::Required(w) if empty => {
            let message = expand_word_single(shell, w);
            let message = if message.is_empty() {
                "is empty or not set"
            } else {
                &message
            };
            errln!("intentshell: {name}: {message}");
            shell.expand_failed = true;
            shell.expand_fatal = true;
            Value::Text(String::new())
        }
        ParamOp::Default(_) | ParamOp::Assign(_) | ParamOp::Required(_) => base,
        ParamOp::Substring { offset, length } => {
            let offset = expand_int(shell, offset);
            let length = length.as_ref().map(|l| expand_int(shell, l));
            match base {
                Value::Text(s) => {
                    let chars: Vec<char> = s.chars().collect();
                    Value::Text(slice(&chars, offset, length).iter().collect())
                }
                Value::List(items) => Value::List(slice(&items, offset, length).to_vec()),
            }
        }
        ParamOp::Case {
            upper,
            all,
            pattern,
        } => {
            let only = pattern
                .as_ref()
                .map(|p| Pattern::new(&expand_pattern(shell, p)));
            map(&|s| change_case(s, *upper, *all, only.as_ref()))
        }
        ParamOp::Indirect => {
            let other = base.into_text();
            match whole_list(shell, &other) {
                Some(items) => Value::List(items.to_vec()),
                None if crate::parser::is_valid_ident(&other) || other.parse::<usize>().is_ok() => {
                    Value::Text(value_of(shell, &other))
                }
                None => {
                    errln!("intentshell: {name}: '{other}' is not the name of a variable");
                    shell.expand_failed = true;
                    Value::Text(String::new())
                }
            }
        }
        ParamOp::Transform(kind) => map(&|s| match kind {
            // Quoted so that the shell reads it back as this text.
            'Q' => quoted(s),
            'U' => s.to_uppercase(),
            'L' => s.to_lowercase(),
            'E' => crate::lexer::decode_escapes(s),
            'a' => shell.flags_of(name),
            _ => change_case(s, true, false, None),
        }),
        ParamOp::Length => Value::Text(
            match &base {
                Value::Text(s) => s.chars().count(),
                Value::List(items) => items.len(),
            }
            .to_string(),
        ),
        // These come with a name and are dealt with before.
        ParamOp::Index(_)
        | ParamOp::Item { .. }
        | ParamOp::All { .. }
        | ParamOp::Count
        | ParamOp::Names { .. }
        | ParamOp::Keys { .. } => base,
        ParamOp::TrimStart { pattern, longest } => {
            let pat = Pattern::new(&expand_pattern(shell, pattern));
            map(&|s| pat.trim_start(s, *longest))
        }
        ParamOp::TrimEnd { pattern, longest } => {
            let pat = Pattern::new(&expand_pattern(shell, pattern));
            map(&|s| pat.trim_end(s, *longest))
        }
        ParamOp::Replace {
            pattern,
            with,
            all,
            anchor,
        } => {
            let pat = pattern_of(shell, pattern);
            let with = expand_word_single(shell, with);
            map(&|s| match anchor {
                Some(c) => pat.replace_at(s, &with, *c == '%'),
                None => pat.replace(s, &with, *all),
            })
        }
    }
}

/// `${x:offset:length}`: a negative offset or length counts from the end.
fn slice<T>(items: &[T], offset: i64, length: Option<i64>) -> &[T] {
    let len = items.len() as i64;
    let start = if offset < 0 {
        len.saturating_add(offset)
    } else {
        offset
    };
    if !(0..=len).contains(&start) {
        return &[];
    }
    let end = match length {
        None => len,
        Some(n) if n < 0 => len.saturating_add(n),
        Some(n) => start.saturating_add(n),
    };
    &items[start as usize..end.clamp(start, len) as usize]
}

fn change_case(s: &str, upper: bool, all: bool, only: Option<&Pattern>) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.chars().enumerate() {
        let chosen = (all || i == 0) && only.map_or(true, |p| p.matches(&c.to_string()));
        match (chosen, upper) {
            (false, _) => out.push(c),
            (true, true) => out.extend(c.to_uppercase()),
            (true, false) => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// Expand a word used as a pattern (`match`, `${x%pat}`). As with file
/// globs, only characters written unquoted are special.
pub fn expand_pattern(shell: &mut Shell, word: &Word) -> String {
    let fields = expand_fields(shell, &word.parts);
    let patterns: Vec<String> = fields.into_iter().map(|f| f.pattern).collect();
    patterns.join(" ")
}

pub fn expand_tilde(s: &str) -> String {
    let Some(rest) = s.strip_prefix('~') else {
        return s.to_string();
    };
    let (user, path) = rest.split_once('/').unwrap_or((rest, ""));
    let home = match user {
        "" => crate::sys::home_dir(),
        "+" => Some(crate::shell::current_directory(None)),
        "-" => std::env::var_os("OLDPWD").map(PathBuf::from),
        name => crate::sys::user_home(name),
    };
    let Some(home) = home else {
        return s.to_string();
    };
    if rest.contains('/') {
        home.join(path).to_string_lossy().to_string()
    } else {
        home.to_string_lossy().to_string()
    }
}

/// `word` as a pattern for text, which `shopt -s nocasematch` acts on.
pub(crate) fn pattern_of(shell: &mut Shell, word: &Word) -> Pattern {
    let text = expand_pattern(shell, word);
    Pattern::new(&text).ignoring_case(shell.shopt.is_on("nocasematch"))
}

/// The files that `pattern` matches, in order. `shopt` has some of the rules.
pub fn expand_glob(shell: &Shell, pattern: &str) -> Vec<String> {
    let shopt = &shell.shopt;
    if !is_pattern(pattern) {
        return vec![];
    }
    let is_abs = pattern.starts_with('/');
    let parts: Vec<&str> = pattern.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return vec![];
    }

    let start_dir = if is_abs {
        crate::sys::root_dir()
    } else {
        PathBuf::from(".")
    };

    let mut current = vec![start_dir];
    for (idx, seg) in parts.iter().enumerate() {
        let mut next = Vec::new();
        let is_last = idx + 1 == parts.len();

        if *seg == "**" && shopt.is_on("globstar") {
            // Recursive match
            let hidden = shopt.is_on("dotglob");
            for base in &current {
                match is_last {
                    false => next.push(base.clone()),
                    // `dir/**` gives `dir/` too, but `**` not the current one.
                    true if idx > 0 => next.push(base.join("")),
                    true => {}
                }
                collect_recursive(base, &mut next, 0, hidden, is_last);
            }
            current = next;
            continue;
        }

        let pat = Pattern::new(seg).ignoring_case(shopt.is_on("nocaseglob"));
        let plain = pat.literal();
        for base in &current {
            if let Some(name) = plain.as_ref().filter(|_| !shopt.is_on("nocaseglob")) {
                let cand = base.join(name);
                if cand.exists() || cand.symlink_metadata().is_ok() {
                    next.push(cand);
                }
            } else if let Ok(entries) = fs::read_dir(base) {
                let show_hidden = pat.wants_hidden() || shopt.is_on("dotglob");
                for entry in entries.flatten() {
                    let fname = entry.file_name().to_string_lossy().to_string();
                    if fname.starts_with('.') && !show_hidden {
                        continue;
                    }
                    if pat.matches(&fname) {
                        let p = entry.path();
                        if is_last || p.is_dir() {
                            next.push(p);
                        }
                    }
                }
            }
        }
        current = next;
        if current.is_empty() {
            break;
        }
    }

    // `*/` stands for directories only.
    let slash = if pattern.ends_with('/') { "/" } else { "" };
    let mut results: Vec<String> = current
        .into_iter()
        .filter(|p| slash.is_empty() || p.is_dir())
        .map(|p| format_glob_path(&p, is_abs) + slash)
        .collect();
    results.sort();
    results
}

fn collect_recursive(dir: &Path, out: &mut Vec<PathBuf>, depth: usize, hidden: bool, files: bool) {
    if depth > 12 {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') && !hidden {
                continue;
            }
            let p = entry.path();
            if files || p.is_dir() {
                out.push(p.clone());
            }
            if p.is_dir() {
                collect_recursive(&p, out, depth + 1, hidden, files);
            }
        }
    }
}

fn format_glob_path(p: &Path, is_abs: bool) -> String {
    let s = p.to_string_lossy().to_string();
    if is_abs {
        s
    } else {
        // On Windows the entries of `.` are called `.\name`.
        let bare = s.strip_prefix("./");
        let bare = bare.or_else(|| s.strip_prefix(".\\").filter(|_| cfg!(windows)));
        bare.unwrap_or(&s).to_string()
    }
}

pub fn glob_match(pattern: &str, text: &str) -> bool {
    Pattern::new(pattern).matches(text)
}

/// `text` in quotes, on one line: `$'...'` if it has control characters.
fn quoted(text: &str) -> String {
    if !text.chars().any(char::is_control) {
        return format!("'{}'", text.replace('\'', "'\\''"));
    }
    let mut out = String::from("$'");
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\x1b' => out.push_str("\\E"),
            '\\' | '\'' => out.extend(['\\', c]),
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}
