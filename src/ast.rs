#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    pub statements: Vec<Statement>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Statement {
    pub kind: StmtKind,
    pub background: bool,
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
    For {
        var: String,
        items: Vec<Word>,
        body: Vec<Statement>,
    },
    While {
        condition: Box<List>,
        body: Vec<Statement>,
    },
    FnDef {
        name: String,
        params: Vec<String>,
        body: Vec<Statement>,
    },
    Return(Option<Word>),
    Break,
    Continue,
    Intent(String),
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
    pub commands: Vec<Command>,
}

/// One stage of a pipeline.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Simple(SimpleCommand),
    /// `if`, `for`, `while`, `return`, `break` or `continue` used as a
    /// command, with the redirections written after it.
    Block {
        kind: Box<StmtKind>,
        redirects: Vec<Redirect>,
        raw: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SimpleCommand {
    pub assignments: Vec<(String, Word)>,
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Redirect {
    pub kind: RedirectKind,
    pub target: Word,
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
                WordPart::VarDefault(name, def) => {
                    out.push_str("${");
                    out.push_str(name);
                    out.push_str(":-");
                    out.push_str(def);
                    out.push('}');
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
    VarDefault(String, String),
    CmdSubst(String),
    /// `$((expr))` integer arithmetic expansion.
    Arith(String),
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
            WordPart::VarDefault(name, def) => format!("${{{name}:-{def}}}"),
            WordPart::CmdSubst(cmd) => format!("$({cmd})"),
            WordPart::Arith(expr) => format!("$(({expr}))"),
        }
    }
}
