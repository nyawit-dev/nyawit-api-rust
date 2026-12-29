//! Pohon sintaks abstrak hasil parser.
//!
//! Setiap node membawa [`Span`] (baris/kolom 1-based) agar error runtime
//! bisa menunjuk posisi yang tepat di sumber.

use std::rc::Rc;

/// Posisi 1-based di sumber skrip.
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

/// Operator unary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    /// `-x`
    Neg,
    /// `!x`
    Not,
    /// `+x`
    Pos,
}

/// Operator biner, dari yang paling longgar ikatannya di parser:
/// `||`, `&&`, kesetaraan, perbandingan, penjumlahan, perkalian.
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
    /// Simbol operator untuk pesan error.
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

/// Definisi fungsi: deklarasi `fn nama(...) { ... }` maupun ekspresi
/// fungsi anonim `fn(...) { ... }`.
#[derive(Debug, Clone, PartialEq)]
pub struct FnDef {
    /// `None` untuk fungsi anonim.
    pub name: Option<String>,
    pub params: Vec<String>,
    /// Badan fungsi dibagi bersama (`Rc`): membuat closure — termasuk
    /// di dalam loop — tidak menyalin seluruh AST badannya.
    pub body: Rc<Vec<Stmt>>,
}

/// Ekspresi beserta posisinya.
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
    /// Pasangan kunci-nilai; kunci sudah menjadi string saat parse
    /// (dari literal string atau identifier).
    Map(Vec<(String, Expr)>),
    Ident(String),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// Panggilan. Callee biasanya identifier atau rantai member
    /// (`obj.metode(...)`) yang diteruskan ke builtin/host sebagai nama
    /// bertitik; callee lain harus bernilai fungsi pengguna.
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
    /// Ekspresi fungsi anonim (closure).
    Fn(FnDef),
}

/// Statement beserta posisinya.
#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    /// `let nama = expr;` — `init` `None` berarti `null`.
    Let {
        name: String,
        init: Option<Expr>,
    },
    /// `target = expr;` atau bentuk majemuk `target += expr;` dan
    /// sejenisnya (`op` terisi). Target harus identifier, indeks, atau
    /// member yang berakar pada identifier.
    Assign {
        target: Expr,
        op: Option<BinOp>,
        value: Expr,
    },
    /// Deklarasi fungsi bernama di scope saat ini.
    FnDecl(FnDef),
    /// `if`/`else if` berantai: daftar (kondisi, badan), lalu `else`
    /// opsional.
    If {
        branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Option<Vec<Stmt>>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    /// `for nama in expr { ... }`.
    For {
        var: String,
        iterable: Expr,
        body: Vec<Stmt>,
    },
    /// `return expr;` — `None` berarti mengembalikan `null`.
    Return(Option<Expr>),
    Break,
    Continue,
    /// Blok telanjang `{ ... }` dengan scope sendiri.
    Block(Vec<Stmt>),
    /// Ekspresi sebagai statement; nilainya (juga lewat blok/`if`)
    /// menjadi hasil program bila tidak ada `return` tingkat teratas.
    Expr(Expr),
}
