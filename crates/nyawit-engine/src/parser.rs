//! Recursive-descent parser.
//!
//! Semicolons are optional at the end of simple statements: an
//! expression is parsed as far as the next token can still continue it
//! (operator, call, index, member), then the next statement begins. As
//! a consequence `a` on one line and `- b` on the next reads as
//! `a - b`, and a `return` followed by an expression on the next line
//! returns that expression. A `{ ... }` block needs no semicolon after
//! it.

use std::rc::Rc;

use crate::ast::{BinOp, Expr, ExprKind, FnDef, Span, Stmt, StmtKind, UnOp};
use crate::error::Error;
use crate::lexer::{Token, TokenKind, lex};

/// Maximum parser recursion depth (nested expressions/blocks).
/// Exceeding it is a syntax error, not a stack overflow.
const MAX_DEPTH: usize = 128;

/// Maximum operator/postfix chain length at one precedence level
/// (`1 + 1 + 1 + ...`, `a.b.c...`). Bounds the AST depth formed by the
/// parser's iterative loops.
const MAX_CHAIN: usize = 128;

/// Maximum source size parsed by [`parse`] without an explicit limit
/// (same as the `Limits::max_source_bytes` default).
pub const MAX_SOURCE_BYTES: usize = 1_000_000;

/// Parse source into a list of top-level statements, with the built-in
/// size limit [`MAX_SOURCE_BYTES`].
pub fn parse(source: &str) -> Result<Vec<Stmt>, Error> {
    parse_with_limit(source, MAX_SOURCE_BYTES)
}

/// Like [`parse`], with a caller-supplied source size limit (`0`
/// disables this limit; [`crate::Engine::run`] forwards
/// `Limits::max_source_bytes` here).
pub fn parse_with_limit(source: &str, max_source_bytes: usize) -> Result<Vec<Stmt>, Error> {
    if max_source_bytes > 0 && source.len() > max_source_bytes {
        return Err(Error::limit(
            format!(
                "script source of {} bytes exceeds the {} byte limit",
                source.len(),
                max_source_bytes
            ),
            1,
            1,
        ));
    }
    let tokens = lex(source)?;
    let mut parser = Parser {
        tokens,
        pos: 0,
        depth: 0,
    };
    parser.program()
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn program(&mut self) -> Result<Vec<Stmt>, Error> {
        let mut stmts = Vec::new();
        while !self.at(&TokenKind::Eof) {
            if self.eat(&TokenKind::Semicolon) {
                continue;
            }
            stmts.push(self.statement()?);
        }
        Ok(stmts)
    }

    // -- token utilities ------------------------------------------------

    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn span(&self) -> Span {
        let token = self.peek();
        Span::new(token.line, token.column)
    }

    fn at(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(kind)
    }

    fn bump(&mut self) -> Token {
        let token = self.peek().clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        token
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, what: &str) -> Result<Token, Error> {
        if self.at(kind) {
            Ok(self.bump())
        } else {
            Err(self.error_here(format!(
                "expected {what}, found {}",
                self.peek().kind.describe()
            )))
        }
    }

    fn error_here(&self, message: String) -> Error {
        let token = self.peek();
        Error::parse(message, token.line, token.column)
    }

    fn enter(&mut self) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.error_here("expression/block nested too deeply".to_string()));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    fn chain_guard(&self, count: usize) -> Result<(), Error> {
        if count > MAX_CHAIN {
            Err(self.error_here("expression chain too long".to_string()))
        } else {
            Ok(())
        }
    }

    fn ident(&mut self, what: &str) -> Result<String, Error> {
        match self.peek().kind.clone() {
            TokenKind::Ident(name) => {
                self.bump();
                Ok(name)
            }
            _ => Err(self.error_here(format!(
                "expected {what}, found {}",
                self.peek().kind.describe()
            ))),
        }
    }

    /// Closing semicolon of a simple statement: optional either way.
    fn terminator(&mut self) {
        while self.eat(&TokenKind::Semicolon) {}
    }

    // -- statements -----------------------------------------------------

    #[allow(clippy::too_many_lines)] // one match arm per statement keyword
    fn statement(&mut self) -> Result<Stmt, Error> {
        let span = self.span();
        let kind = match self.peek().kind.clone() {
            TokenKind::Let => {
                self.bump();
                let name = self.ident("variable name after 'let'")?;
                let init = if self.eat(&TokenKind::Assign) {
                    Some(self.expression()?)
                } else {
                    None
                };
                self.terminator();
                StmtKind::Let { name, init }
            }
            TokenKind::Fn => {
                // `fn name(...)` is a declaration; `fn(...)` in statement
                // position is an anonymous function expression.
                let next_is_ident = matches!(
                    self.tokens.get(self.pos + 1).map(|t| &t.kind),
                    Some(TokenKind::Ident(_))
                );
                if next_is_ident {
                    self.bump();
                    let def = self.fn_def_rest(true)?;
                    StmtKind::FnDecl(def)
                } else {
                    let expr = self.expression()?;
                    self.terminator();
                    StmtKind::Expr(expr)
                }
            }
            TokenKind::If => self.if_stmt()?,
            TokenKind::While => {
                self.bump();
                let cond = self.expression()?;
                let body = self.block()?;
                StmtKind::While { cond, body }
            }
            TokenKind::For => {
                self.bump();
                let var = self.ident("variable name after 'for'")?;
                self.expect(&TokenKind::In, "'in' after the 'for' variable")?;
                let iterable = self.expression()?;
                let body = self.block()?;
                StmtKind::For {
                    var,
                    iterable,
                    body,
                }
            }
            TokenKind::Return => {
                self.bump();
                let value = if self.at(&TokenKind::Semicolon)
                    || self.at(&TokenKind::RBrace)
                    || self.at(&TokenKind::Eof)
                {
                    None
                } else {
                    Some(self.expression()?)
                };
                self.terminator();
                StmtKind::Return(value)
            }
            TokenKind::Break => {
                self.bump();
                self.terminator();
                StmtKind::Break
            }
            TokenKind::Continue => {
                self.bump();
                self.terminator();
                StmtKind::Continue
            }
            TokenKind::LBrace => StmtKind::Block(self.block()?),
            _ => {
                let expr = self.expression()?;
                let assign_op = match self.peek().kind {
                    TokenKind::Assign => Some(None),
                    TokenKind::PlusAssign => Some(Some(BinOp::Add)),
                    TokenKind::MinusAssign => Some(Some(BinOp::Sub)),
                    TokenKind::StarAssign => Some(Some(BinOp::Mul)),
                    TokenKind::SlashAssign => Some(Some(BinOp::Div)),
                    TokenKind::PercentAssign => Some(Some(BinOp::Mod)),
                    _ => None,
                };
                if let Some(op) = assign_op {
                    self.bump();
                    if !is_assignable(&expr) {
                        return Err(Error::parse(
                            "the left side of an assignment must be a variable, index, or member",
                            expr.span.line,
                            expr.span.column,
                        ));
                    }
                    let value = self.expression()?;
                    self.terminator();
                    StmtKind::Assign {
                        target: expr,
                        op,
                        value,
                    }
                } else {
                    self.terminator();
                    StmtKind::Expr(expr)
                }
            }
        };
        Ok(Stmt { kind, span })
    }

    fn if_stmt(&mut self) -> Result<StmtKind, Error> {
        let mut branches = Vec::new();
        let mut else_body = None;
        loop {
            self.expect(&TokenKind::If, "'if'")?;
            let cond = self.expression()?;
            let body = self.block()?;
            branches.push((cond, body));
            if !self.eat(&TokenKind::Else) {
                break;
            }
            if self.at(&TokenKind::If) {
                continue;
            }
            else_body = Some(self.block()?);
            break;
        }
        Ok(StmtKind::If {
            branches,
            else_body,
        })
    }

    fn block(&mut self) -> Result<Vec<Stmt>, Error> {
        self.enter()?;
        let result = self.block_inner();
        self.leave();
        result
    }

    fn block_inner(&mut self) -> Result<Vec<Stmt>, Error> {
        self.expect(&TokenKind::LBrace, "'{' to open the block")?;
        let mut stmts = Vec::new();
        while !self.at(&TokenKind::RBrace) {
            if self.at(&TokenKind::Eof) {
                return Err(self.error_here("block is not closed with '}'".to_string()));
            }
            if self.eat(&TokenKind::Semicolon) {
                continue;
            }
            stmts.push(self.statement()?);
        }
        self.bump(); // '}'
        Ok(stmts)
    }

    /// After the `fn` keyword: optional name, parameters, body.
    fn fn_def_rest(&mut self, named: bool) -> Result<FnDef, Error> {
        let name = if named {
            Some(self.ident("function name after 'fn'")?)
        } else {
            None
        };
        self.expect(&TokenKind::LParen, "'(' after the function name")?;
        let mut params = Vec::new();
        if !self.at(&TokenKind::RParen) {
            loop {
                let param = self.ident("parameter name")?;
                if params.contains(&param) {
                    return Err(self.error_here(format!("parameter '{param}' is written twice")));
                }
                params.push(param);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if self.at(&TokenKind::RParen) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen, "')' after the parameters")?;
        let body = self.block()?;
        Ok(FnDef {
            name,
            params,
            body: Rc::new(body),
        })
    }

    // -- expressions ----------------------------------------------------

    fn expression(&mut self) -> Result<Expr, Error> {
        self.enter()?;
        let result = self.or_expr();
        self.leave();
        result
    }

    fn or_expr(&mut self) -> Result<Expr, Error> {
        let mut left = self.and_expr()?;
        let mut chain = 0;
        while self.at(&TokenKind::OrOr) {
            chain += 1;
            self.chain_guard(chain)?;
            let span = self.span();
            self.bump();
            let right = self.and_expr()?;
            left = Expr {
                kind: ExprKind::Binary(BinOp::Or, Box::new(left), Box::new(right)),
                span,
            };
        }
        Ok(left)
    }

    fn and_expr(&mut self) -> Result<Expr, Error> {
        let mut left = self.equality_expr()?;
        let mut chain = 0;
        while self.at(&TokenKind::AndAnd) {
            chain += 1;
            self.chain_guard(chain)?;
            let span = self.span();
            self.bump();
            let right = self.equality_expr()?;
            left = Expr {
                kind: ExprKind::Binary(BinOp::And, Box::new(left), Box::new(right)),
                span,
            };
        }
        Ok(left)
    }

    fn equality_expr(&mut self) -> Result<Expr, Error> {
        let mut left = self.comparison_expr()?;
        let mut chain = 0;
        loop {
            chain += 1;
            self.chain_guard(chain)?;
            let op = if self.at(&TokenKind::EqEq) {
                BinOp::Eq
            } else if self.at(&TokenKind::NotEq) {
                BinOp::NotEq
            } else {
                break;
            };
            let span = self.span();
            self.bump();
            let right = self.comparison_expr()?;
            left = Expr {
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
                span,
            };
        }
        Ok(left)
    }

    fn comparison_expr(&mut self) -> Result<Expr, Error> {
        let mut left = self.additive_expr()?;
        let mut chain = 0;
        loop {
            chain += 1;
            self.chain_guard(chain)?;
            let op = match self.peek().kind {
                TokenKind::Lt => BinOp::Lt,
                TokenKind::LtEq => BinOp::LtEq,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::GtEq => BinOp::GtEq,
                _ => break,
            };
            let span = self.span();
            self.bump();
            let right = self.additive_expr()?;
            left = Expr {
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
                span,
            };
        }
        Ok(left)
    }

    fn additive_expr(&mut self) -> Result<Expr, Error> {
        let mut left = self.multiplicative_expr()?;
        let mut chain = 0;
        loop {
            chain += 1;
            self.chain_guard(chain)?;
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            let span = self.span();
            self.bump();
            let right = self.multiplicative_expr()?;
            left = Expr {
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
                span,
            };
        }
        Ok(left)
    }

    fn multiplicative_expr(&mut self) -> Result<Expr, Error> {
        let mut left = self.unary_expr()?;
        let mut chain = 0;
        loop {
            chain += 1;
            self.chain_guard(chain)?;
            let op = match self.peek().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            let span = self.span();
            self.bump();
            let right = self.unary_expr()?;
            left = Expr {
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
                span,
            };
        }
        Ok(left)
    }

    fn unary_expr(&mut self) -> Result<Expr, Error> {
        let span = self.span();
        let op = match self.peek().kind {
            TokenKind::Minus => Some(UnOp::Neg),
            TokenKind::Bang => Some(UnOp::Not),
            TokenKind::Plus => Some(UnOp::Pos),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            self.enter()?;
            let inner = self.unary_expr();
            self.leave();
            return Ok(Expr {
                kind: ExprKind::Unary(op, Box::new(inner?)),
                span,
            });
        }
        self.postfix_expr()
    }

    fn postfix_expr(&mut self) -> Result<Expr, Error> {
        let mut expr = self.primary_expr()?;
        let mut chain = 0;
        loop {
            chain += 1;
            self.chain_guard(chain)?;
            let span = self.span();
            match self.peek().kind.clone() {
                TokenKind::LParen => {
                    self.bump();
                    let mut args = Vec::new();
                    if !self.at(&TokenKind::RParen) {
                        loop {
                            args.push(self.expression()?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                            if self.at(&TokenKind::RParen) {
                                break;
                            }
                        }
                    }
                    self.expect(&TokenKind::RParen, "')' after the arguments")?;
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                        },
                        span,
                    };
                }
                TokenKind::LBracket => {
                    self.bump();
                    let index = self.expression()?;
                    self.expect(&TokenKind::RBracket, "']' after the index")?;
                    expr = Expr {
                        kind: ExprKind::Index {
                            target: Box::new(expr),
                            index: Box::new(index),
                        },
                        span,
                    };
                }
                TokenKind::Dot => {
                    self.bump();
                    let name = self.ident("member name after '.'")?;
                    expr = Expr {
                        kind: ExprKind::Member {
                            target: Box::new(expr),
                            name,
                        },
                        span,
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn primary_expr(&mut self) -> Result<Expr, Error> {
        let token = self.peek().clone();
        let span = Span::new(token.line, token.column);
        let kind = match token.kind {
            TokenKind::Null => {
                self.bump();
                ExprKind::Null
            }
            TokenKind::True => {
                self.bump();
                ExprKind::Bool(true)
            }
            TokenKind::False => {
                self.bump();
                ExprKind::Bool(false)
            }
            TokenKind::Number(n) => {
                self.bump();
                ExprKind::Number(n)
            }
            TokenKind::String(s) => {
                self.bump();
                ExprKind::String(s)
            }
            TokenKind::Ident(name) => {
                self.bump();
                ExprKind::Ident(name)
            }
            TokenKind::Fn => {
                self.bump();
                ExprKind::Fn(self.fn_def_rest(false)?)
            }
            TokenKind::LParen => {
                self.bump();
                let inner = self.expression()?;
                self.expect(&TokenKind::RParen, "closing ')'")?;
                return Ok(inner);
            }
            TokenKind::LBracket => {
                self.bump();
                let mut items = Vec::new();
                if !self.at(&TokenKind::RBracket) {
                    loop {
                        items.push(self.expression()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if self.at(&TokenKind::RBracket) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RBracket, "closing ']' of the list")?;
                ExprKind::List(items)
            }
            TokenKind::LBrace => {
                self.bump();
                let mut entries = Vec::new();
                if !self.at(&TokenKind::RBrace) {
                    loop {
                        let key = match self.peek().kind.clone() {
                            TokenKind::String(s) => {
                                self.bump();
                                s
                            }
                            TokenKind::Ident(name) => {
                                self.bump();
                                name
                            }
                            _ => {
                                return Err(self.error_here(format!(
                                    "map key must be a string or identifier, found {}",
                                    self.peek().kind.describe()
                                )));
                            }
                        };
                        self.expect(&TokenKind::Colon, "':' after the map key")?;
                        let value = self.expression()?;
                        entries.push((key, value));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if self.at(&TokenKind::RBrace) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RBrace, "closing '}' of the map")?;
                ExprKind::Map(entries)
            }
            _ => {
                return Err(Error::parse(
                    format!("expected an expression, found {}", token.kind.describe()),
                    token.line,
                    token.column,
                ));
            }
        };
        Ok(Expr { kind, span })
    }
}

/// A valid assignment target: an identifier, or an index/member chain
/// rooted at an identifier.
fn is_assignable(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Ident(_) => true,
        ExprKind::Index { target, .. } | ExprKind::Member { target, .. } => is_assignable(target),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_program() {
        let source = r#"
            let x = [1, 2, {"k": true, other: null}];
            fn add(a, b) { return a + b; }
            if x[0] == 1 { x[1] = add(2, 3); }
            else if false { }
            else { }
            while x[1] < 10 { x[1] += 1; if x[1] == 9 { break; } }
            for item in x { continue; }
            let f = fn(n) { return n * 2; };
            f(21)
        "#;
        let stmts = parse(source).expect("parse ok");
        assert_eq!(stmts.len(), 7);
    }

    #[test]
    fn semicolons_optional() {
        let stmts = parse("let a = 1\nlet b = 2\na + b").expect("parse ok");
        assert_eq!(stmts.len(), 3);
    }

    #[test]
    fn precedence_shape() {
        // 1 + 2 * 3 == 7 && !false  ->  ((1 + (2*3)) == 7) && (!false)
        let stmts = parse("1 + 2 * 3 == 7 && !false").expect("parse ok");
        let StmtKind::Expr(expr) = &stmts[0].kind else {
            panic!("not an expression");
        };
        let ExprKind::Binary(BinOp::And, left, _) = &expr.kind else {
            panic!("root is not &&");
        };
        assert!(matches!(left.kind, ExprKind::Binary(BinOp::Eq, _, _)));
    }

    #[test]
    fn parse_errors_have_position() {
        let err = parse("let = 1").expect_err("must fail");
        assert_eq!(err.line(), Some(1));
        assert!(parse("if true { let x = ").is_err());
        assert!(parse("1 = 2").is_err());
        assert!(parse("fn f(a, a) {}").is_err());
    }
}
