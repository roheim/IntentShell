#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    pub statements: Vec<Statement>,
}

impl Script {
    /// The arguments of a script that is a single simple command.
    pub fn only_args(&self) -> Option<&[Word]> {
        let [Statement {
            kind: StmtKind::List(list),
            ..
        }] = self.statements.as_slice()
        else {
            return None;
        };
        match list.first.commands.as_slice() {
            [Command::Simple(command)] if list.rest.is_empty() => command.words.get(1..),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Statement {
    pub kind: StmtKind,
    pub background: bool,
    /// For one in the background, how it was written, without the `&`.
    pub source: String,
    /// Byte offset in the parsed source.
    pub start: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    List(List),
    If {
        condition: Box<List>,
        then_body: Vec<Statement>,
        elif_branches: Vec<(List, Vec<Statement>)>,
        else_body: Option<Vec<Statement>>,
    },
    /// `for`, or with `menu` the `select` that asks which item to take.
    For {
        var: String,
        items: Vec<Word>,
        menu: bool,
        body: Vec<Statement>,
    },
    While {
        /// `until`: run the body while the condition fails.
        until: bool,
        condition: Box<List>,
        body: Vec<Statement>,
    },
    FnDef {
        /// The definition as it was written.
        source: String,
        name: String,
        params: Vec<String>,
        body: Vec<Statement>,
    },
    /// `match WORD` with arms of comma-separated patterns.
    Match {
        subject: Word,
        arms: Vec<MatchArm>,
        else_body: Option<Vec<Statement>>,
    },
    /// `try ... catch ... end`: the body stops at its first failing command.
    Try {
        body: Vec<Statement>,
        catch_body: Option<Vec<Statement>>,
    },
    /// `{ ...; }`: commands that are redirected or piped as one.
    Group(Vec<Statement>),
    /// `( ... )`: commands whose changes to the shell are undone.
    Subshell(Vec<Statement>),
    /// `[[ ... ]]`.
    Cond(Box<CondExpr>),
    /// `(( ... ))`.
    Arith(String),
    /// `for ((init; condition; step))`.
    ForArith {
        init: String,
        condition: String,
        step: String,
        body: Vec<Statement>,
    },
    /// `coproc NAME command`.
    Coproc {
        name: String,
        body: Vec<Statement>,
    },
    Return(Option<Word>),
    Break,
    Continue,
    Intent(String),
}

/// The expression between `[[` and `]]`.
#[derive(Debug, Clone, PartialEq)]
pub enum CondExpr {
    Or(Box<CondExpr>, Box<CondExpr>),
    And(Box<CondExpr>, Box<CondExpr>),
    Not(Box<CondExpr>),
    /// `-f WORD` and the other tests of one word.
    Unary(String, Word),
    /// `A == B` and the other comparisons.
    Binary(Word, String, Word),
    /// A word alone: is it not empty?
    Word(Word),
}

impl CondExpr {
    /// Every word of the expression.
    pub fn words(&self) -> Vec<&Word> {
        match self {
            CondExpr::Or(a, b) | CondExpr::And(a, b) => {
                let mut words = a.words();
                words.extend(b.words());
                words
            }
            CondExpr::Not(a) => a.words(),
            CondExpr::Unary(_, w) | CondExpr::Word(w) => vec![w],
            CondExpr::Binary(a, _, b) => vec![a, b],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub patterns: Vec<Word>,
    pub body: Vec<Statement>,
    pub then: ArmEnd,
}

/// What happens after the commands of an arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmEnd {
    /// `;;`: nothing more.
    Done,
    /// `;&`: the commands of the next arm run too.
    FallThrough,
    /// `;;&`: the patterns after it are tried as well.
    TestNext,
}

#[derive(Debug, Clone, PartialEq)]
pub struct List {
    pub first: Pipeline,
    pub rest: Vec<(ListOp, Pipeline)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListOp {
    And, // &&
    Or,  // ||
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pipeline {
    pub negated: bool,
    /// `time a | b`: report how long it took.
    pub timed: bool,
    pub commands: Vec<Command>,
}

/// One stage of a pipeline.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Simple(SimpleCommand),
    /// `if`, `for`, `while`, `match`, `try`, `{ }`, `( )`, `return`, `break`
    /// or `continue` used as a command, with the redirections written after it.
    Block {
        kind: Box<StmtKind>,
        redirects: Vec<Redirect>,
        /// Byte offset in the parsed source.
        start: usize,
        raw: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SimpleCommand {
    pub assignments: Vec<(String, Word)>,
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
    /// Byte offset in the parsed source.
    pub start: usize,
    /// Its line there, counted from 1.
    pub line: usize,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Redirect {
    pub kind: RedirectKind,
    pub target: Word,
    /// `{name}>`: the shell chooses the descriptor and puts it in `name`.
    pub var: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectKind {
    StdoutTrunc,  // >
    StdoutAppend, // >>
    Stdin,        // <
    StderrTrunc,  // 2>
    StderrAppend, // 2>>
    StderrToOut,  // 2>&1
    StdoutToErr,  // >&2
    BothTrunc,    // &>
    BothAppend,   // &>>
    HereDoc,      // <<WORD, with the text as the target
    HereString,   // <<<
    /// Any other, as `3>`, `2>|` or `<>`.
    Fd(u32, FdOp),
}

/// What a redirection does with its descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FdOp {
    Read,      // N<
    ReadWrite, // N<>
    Write,     // N>
    Clobber,   // N>|, also with `set -C`
    Append,    // N>>
    Dup,       // N>&M and N<&M, or N>&- to close it
    Here,      // N<<WORD and N<<<
}

impl RedirectKind {
    /// Does it take the standard input from somewhere?
    pub fn feeds_stdin(self) -> bool {
        matches!(
            self,
            RedirectKind::Stdin
                | RedirectKind::HereDoc
                | RedirectKind::HereString
                | RedirectKind::Fd(0, _)
        )
    }

    /// Does it empty or create its target? `false` for those that add to it.
    pub fn overwrites(self) -> bool {
        matches!(
            self,
            RedirectKind::StdoutTrunc
                | RedirectKind::StderrTrunc
                | RedirectKind::BothTrunc
                | RedirectKind::Fd(_, FdOp::Write | FdOp::Clobber)
        )
    }

    /// Does it add to its target?
    pub fn appends(self) -> bool {
        matches!(
            self,
            RedirectKind::StdoutAppend
                | RedirectKind::StderrAppend
                | RedirectKind::BothAppend
                | RedirectKind::Fd(_, FdOp::Append | FdOp::ReadWrite)
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub parts: Vec<WordPart>,
}

impl Word {
    pub fn plain(s: impl Into<String>) -> Self {
        Self {
            parts: vec![WordPart::Literal(s.into())],
        }
    }

    pub fn as_literal(&self) -> Option<String> {
        let mut out = String::new();
        for p in &self.parts {
            match p {
                WordPart::Literal(s) | WordPart::SingleQuoted(s) => out.push_str(s),
                _ => return None,
            }
        }
        Some(out)
    }

    pub fn is_plain_literal(&self) -> bool {
        self.parts.iter().all(|p| matches!(p, WordPart::Literal(_)))
    }

    pub fn raw_approx(&self) -> String {
        let mut out = String::new();
        for p in &self.parts {
            match p {
                WordPart::Pairs(_) => out.push_str(&p.raw_approx()),
                WordPart::Literal(s) => out.push_str(s),
                WordPart::SingleQuoted(s) => {
                    out.push('\'');
                    out.push_str(s);
                    out.push('\'');
                }
                WordPart::DoubleQuoted(inner) => {
                    out.push('"');
                    for ip in inner {
                        out.push_str(&ip.raw_approx());
                    }
                    out.push('"');
                }
                WordPart::Var(name) => {
                    out.push('$');
                    out.push_str(name);
                }
                WordPart::Param { .. } | WordPart::List { .. } | WordPart::ProcSubst { .. } => {
                    out.push_str(&p.raw_approx())
                }
                WordPart::CmdSubst(cmd) => {
                    out.push_str("$(");
                    out.push_str(cmd);
                    out.push(')');
                }
                WordPart::Arith(expr) => {
                    out.push_str("$((");
                    out.push_str(expr);
                    out.push_str("))");
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum WordPart {
    Literal(String),
    SingleQuoted(String),
    DoubleQuoted(Vec<WordPart>),
    Var(String),
    /// `${name...}` with an operator; `raw` is the source text.
    Param {
        name: String,
        op: ParamOp,
        raw: String,
    },
    CmdSubst(String),
    /// `<(command)`, or `>(command)` when the command reads.
    ProcSubst {
        reads: bool,
        command: String,
    },
    /// `$((expr))` integer arithmetic expansion.
    Arith(String),
    /// `[a b c]` as the value of an assignment.
    List {
        items: Vec<Word>,
        /// Written `[a b]`. `set -o sh` takes `[a-z]` for text.
        brackets: bool,
    },
    /// `([key]=a b)` as the value of an assignment: items, some with their
    /// place.
    Pairs(Vec<(Option<Word>, Word)>),
}

/// What `${name...}` does with the variable.
#[derive(Debug, Clone, PartialEq)]
pub enum ParamOp {
    /// `${name:-word}`
    Default(Word),
    /// `${name:=word}`
    Assign(Word),
    /// `${name:+word}`
    Alternative(Word),
    /// `${#name}`
    Length,
    /// `${name[expr]}`
    Index(String),
    /// `${name[expr]...}` with one of the other operators.
    Item { index: String, op: Box<ParamOp> },
    /// `${name[@]}`, and `${name[*]}` with `star`: all items, which inside
    /// double quotes are one word each, or with `star` one word.
    All {
        star: bool,
        op: Option<Box<ParamOp>>,
    },
    /// `${!prefix@}` and `${!prefix*}`: the names of variables that start so.
    Names { star: bool },
    /// `${name-text}`: like the operator inside, but a variable that is set and
    /// empty counts as set.
    IfUnset(Box<ParamOp>),
    /// `${#name[@]}`
    Count,
    /// `${!name[@]}`
    Keys { star: bool },
    /// `${x:?message}`: the variable must not be empty.
    Required(Word),
    /// `${x:offset}`, `${x:offset:length}`
    Substring {
        offset: String,
        length: Option<String>,
    },
    /// `${x^^}`, `${x,,}`, and `${x^}`, `${x,}` for the first letter only;
    /// with a pattern, only the letters it matches.
    Case {
        upper: bool,
        all: bool,
        pattern: Option<Word>,
    },
    /// `${!name}`: the variable whose name `name` holds.
    Indirect,
    /// `${x@Q}`, `${x@U}`, `${x@L}`, `${x@u}`.
    Transform(char),
    /// `${name#pat}`, `${name##pat}`
    TrimStart { pattern: Word, longest: bool },
    /// `${name%pat}`, `${name%%pat}`
    TrimEnd { pattern: Word, longest: bool },
    /// `${name/pat/with}`, `${name//pat/with}`, and with an `anchor` of `#` or
    /// `%` only at the start or the end.
    Replace {
        anchor: Option<char>,
        pattern: Word,
        with: Word,
        all: bool,
    },
}

impl WordPart {
    pub fn raw_approx(&self) -> String {
        match self {
            WordPart::Literal(s) => s.clone(),
            WordPart::SingleQuoted(s) => format!("'{s}'"),
            WordPart::DoubleQuoted(inner) => {
                let mut s = String::from("\"");
                for p in inner {
                    s.push_str(&p.raw_approx());
                }
                s.push('"');
                s
            }
            WordPart::Var(name) => format!("${name}"),
            WordPart::Param { raw, .. } => raw.clone(),
            WordPart::List { items, .. } => format!(
                "[{}]",
                items
                    .iter()
                    .map(Word::raw_approx)
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            WordPart::Pairs(items) => {
                let items: Vec<String> = items
                    .iter()
                    .map(|(key, value)| match key {
                        Some(key) => format!("[{}]={}", key.raw_approx(), value.raw_approx()),
                        None => value.raw_approx(),
                    })
                    .collect();
                format!("({})", items.join(" "))
            }
            WordPart::CmdSubst(cmd) => format!("$({cmd})"),
            WordPart::ProcSubst { reads, command } => {
                format!("{}({command})", if *reads { '>' } else { '<' })
            }
            WordPart::Arith(expr) => format!("$(({expr}))"),
        }
    }
}
