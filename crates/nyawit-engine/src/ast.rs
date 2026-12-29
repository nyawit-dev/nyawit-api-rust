//! The abstract syntax tree produced by the parser.
//!
//! Every node carries a [`Span`] (1-based line/column) so runtime
//! errors can point at the exact position in the source.

use std::rc::Rc;

/// A 1-based position in the script source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub line: usize,
    pub column: usize,
}

impl Span {
    pub fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }
}

/// Unary operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    /// `-x`
    Neg,
    /// `!x`
    Not,
    /// `+x`
    Pos,
}

/// Binary operator, from loosest binding in the parser:
/// `||`, `&&`, equality, comparison, addition, multiplication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    And,
    Or,
}

impl BinOp {
    /// Operator symbol for error messages.
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "%",
            BinOp::Eq => "==",
            BinOp::NotEq => "!=",
            BinOp::Lt => "<",
            BinOp::LtEq => "<=",
            BinOp::Gt => ">",
            BinOp::GtEq => ">=",
            BinOp::And => "&&",
            BinOp::Or => "||",
        }
    }
}

/// Function definition: a `fn name(...) { ... }` declaration or an
/// anonymous function expression `fn(...) { ... }`.
#[derive(Debug, Clone, PartialEq)]
pub struct FnDef {
    /// `None` for anonymous functions.
    pub name: Option<String>,
    pub params: Vec<String>,
    /// The function body is shared (`Rc`): creating a closure — including
    /// inside a loop — does not copy the whole body AST.
    pub body: Rc<Vec<Stmt>>,
}

/// An expression with its position.
#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    List(Vec<Expr>),
    /// Key-value pairs; keys are already strings at parse time
    /// (from a string literal or an identifier).
    Map(Vec<(String, Expr)>),
    Ident(String),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// A call. The callee is usually an identifier or a member chain
    /// (`obj.method(...)`) forwarded to the builtin/host as a dotted
    /// name; any other callee must evaluate to a user function.
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    Member {
        target: Box<Expr>,
        name: String,
    },
    /// An anonymous function expression (closure).
    Fn(FnDef),
}

/// A statement with its position.
#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    /// `let name = expr;` — `init` of `None` means `null`.
    Let {
        name: String,
        init: Option<Expr>,
    },
    /// `target = expr;` or a compound form like `target += expr;`
    /// (`op` set). The target must be an identifier, index, or member
    /// rooted at an identifier.
    Assign {
        target: Expr,
        op: Option<BinOp>,
        value: Expr,
    },
    /// A named function declaration in the current scope.
    FnDecl(FnDef),
    /// Chained `if`/`else if`: a list of (condition, body), then an
    /// optional `else`.
    If {
        branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Option<Vec<Stmt>>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    /// `for name in expr { ... }`.
    For {
        var: String,
        iterable: Expr,
        body: Vec<Stmt>,
    },
    /// `return expr;` — `None` means returning `null`.
    Return(Option<Expr>),
    Break,
    Continue,
    /// A bare block `{ ... }` with its own scope.
    Block(Vec<Stmt>),
    /// An expression as a statement; its value (also through a block/`if`)
    /// becomes the program result when there is no top-level `return`.
    Expr(Expr),
}
