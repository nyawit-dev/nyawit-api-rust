//! Lexer: mengubah sumber menjadi daftar token berposisi.
//!
//! Komentar `//` sampai akhir baris dan `/* ... */` (tidak bersarang)
//! dilewati. Baris baru tidak signifikan: titik koma opsional dan parser
//! yang menentukan akhir statement dari struktur ekspresi.

use crate::error::Error;

/// Jenis token.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Ident(String),
    Number(f64),
    String(String),
    // Kata kunci
    Let,
    Fn,
    If,
    Else,
    While,
    For,
    In,
    Return,
    Break,
    Continue,
    True,
    False,
    Null,
    // Simbol
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AndAnd,
    OrOr,
    Bang,
    Assign,
    PlusAssign,
    MinusAssign,
    StarAssign,
    SlashAssign,
    PercentAssign,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semicolon,
    Colon,
    Dot,
    Eof,
}

impl TokenKind {
    /// Uraian singkat untuk pesan error parser.
    pub fn describe(&self) -> String {
        match self {
            TokenKind::Ident(name) => format!("identifier '{name}'"),
            TokenKind::Number(n) => format!("angka {n}"),
            TokenKind::String(_) => "string".to_string(),
            TokenKind::Let => "'let'".to_string(),
            TokenKind::Fn => "'fn'".to_string(),
            TokenKind::If => "'if'".to_string(),
            TokenKind::Else => "'else'".to_string(),
            TokenKind::While => "'while'".to_string(),
            TokenKind::For => "'for'".to_string(),
            TokenKind::In => "'in'".to_string(),
            TokenKind::Return => "'return'".to_string(),
            TokenKind::Break => "'break'".to_string(),
            TokenKind::Continue => "'continue'".to_string(),
            TokenKind::True => "'true'".to_string(),
            TokenKind::False => "'false'".to_string(),
            TokenKind::Null => "'null'".to_string(),
            TokenKind::Plus => "'+'".to_string(),
            TokenKind::Minus => "'-'".to_string(),
            TokenKind::Star => "'*'".to_string(),
            TokenKind::Slash => "'/'".to_string(),
            TokenKind::Percent => "'%'".to_string(),
            TokenKind::EqEq => "'=='".to_string(),
            TokenKind::NotEq => "'!='".to_string(),
            TokenKind::Lt => "'<'".to_string(),
            TokenKind::LtEq => "'<='".to_string(),
            TokenKind::Gt => "'>'".to_string(),
            TokenKind::GtEq => "'>='".to_string(),
            TokenKind::AndAnd => "'&&'".to_string(),
            TokenKind::OrOr => "'||'".to_string(),
            TokenKind::Bang => "'!'".to_string(),
            TokenKind::Assign => "'='".to_string(),
            TokenKind::PlusAssign => "'+='".to_string(),
            TokenKind::MinusAssign => "'-='".to_string(),
            TokenKind::StarAssign => "'*='".to_string(),
            TokenKind::SlashAssign => "'/='".to_string(),
            TokenKind::PercentAssign => "'%='".to_string(),
            TokenKind::LParen => "'('".to_string(),
            TokenKind::RParen => "')'".to_string(),
            TokenKind::LBrace => "'{'".to_string(),
            TokenKind::RBrace => "'}'".to_string(),
            TokenKind::LBracket => "'['".to_string(),
            TokenKind::RBracket => "']'".to_string(),
            TokenKind::Comma => "','".to_string(),
            TokenKind::Semicolon => "';'".to_string(),
            TokenKind::Colon => "':'".to_string(),
            TokenKind::Dot => "'.'".to_string(),
            TokenKind::Eof => "akhir sumber".to_string(),
        }
    }
}

/// Token beserta posisi awalnya (baris/kolom 1-based, kolom dalam
/// karakter Unicode).
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub line: usize,
    pub column: usize,
}

struct Lexer<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    line: usize,
    column: usize,
}

/// Tokenisasi seluruh sumber. Token terakhir selalu [`TokenKind::Eof`].
pub fn lex(source: &str) -> Result<Vec<Token>, Error> {
    let mut lexer = Lexer {
        chars: source.chars().peekable(),
        line: 1,
        column: 1,
    };
    let mut tokens = Vec::new();
    loop {
        lexer.skip_space_and_comments()?;
        let line = lexer.line;
        let column = lexer.column;
        let Some(ch) = lexer.bump() else {
            tokens.push(Token {
                kind: TokenKind::Eof,
                line,
                column,
            });
            return Ok(tokens);
        };
        let kind = match ch {
            '+' => lexer.two('=', TokenKind::PlusAssign, TokenKind::Plus),
            '-' => lexer.two('=', TokenKind::MinusAssign, TokenKind::Minus),
            '*' => lexer.two('=', TokenKind::StarAssign, TokenKind::Star),
            '/' => lexer.two('=', TokenKind::SlashAssign, TokenKind::Slash),
            '%' => lexer.two('=', TokenKind::PercentAssign, TokenKind::Percent),
            '=' => lexer.two('=', TokenKind::EqEq, TokenKind::Assign),
            '!' => lexer.two('=', TokenKind::NotEq, TokenKind::Bang),
            '<' => lexer.two('=', TokenKind::LtEq, TokenKind::Lt),
            '>' => lexer.two('=', TokenKind::GtEq, TokenKind::Gt),
            '&' => {
                if lexer.eat('&') {
                    TokenKind::AndAnd
                } else {
                    return Err(Error::lex(
                        "karakter '&' tidak dikenal; maksudnya '&&'?",
                        line,
                        column,
                    ));
                }
            }
            '|' => {
                if lexer.eat('|') {
                    TokenKind::OrOr
                } else {
                    return Err(Error::lex(
                        "karakter '|' tidak dikenal; maksudnya '||'?",
                        line,
                        column,
                    ));
                }
            }
            '(' => TokenKind::LParen,
            ')' => TokenKind::RParen,
            '{' => TokenKind::LBrace,
            '}' => TokenKind::RBrace,
            '[' => TokenKind::LBracket,
            ']' => TokenKind::RBracket,
            ',' => TokenKind::Comma,
            ';' => TokenKind::Semicolon,
            ':' => TokenKind::Colon,
            '.' if !lexer.peek().is_some_and(|c| c.is_ascii_digit()) => TokenKind::Dot,
            '"' | '\'' => TokenKind::String(lexer.string(ch, line, column)?),
            c if c.is_ascii_digit() || c == '.' => {
                TokenKind::Number(lexer.number(c, line, column)?)
            }
            c if c == '_' || c.is_alphabetic() => {
                let mut name = String::new();
                name.push(c);
                while let Some(&next) = lexer.chars.peek() {
                    if next == '_' || next.is_alphanumeric() {
                        name.push(next);
                        lexer.bump();
                    } else {
                        break;
                    }
                }
                keyword_or_ident(name)
            }
            other => {
                return Err(Error::lex(
                    format!("karakter '{other}' tidak dikenal"),
                    line,
                    column,
                ));
            }
        };
        tokens.push(Token { kind, line, column });
    }
}

fn keyword_or_ident(name: String) -> TokenKind {
    match name.as_str() {
        "let" => TokenKind::Let,
        "fn" => TokenKind::Fn,
        "if" => TokenKind::If,
        "else" => TokenKind::Else,
        "while" => TokenKind::While,
        "for" => TokenKind::For,
        "in" => TokenKind::In,
        "return" => TokenKind::Return,
        "break" => TokenKind::Break,
        "continue" => TokenKind::Continue,
        "true" => TokenKind::True,
        "false" => TokenKind::False,
        "null" => TokenKind::Null,
        _ => TokenKind::Ident(name),
    }
}

impl Lexer<'_> {
    fn peek(&mut self) -> Option<char> {
        self.chars.peek().copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.chars.next()?;
        if ch == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(ch)
    }

    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn two(&mut self, second: char, both: TokenKind, single: TokenKind) -> TokenKind {
        if self.eat(second) { both } else { single }
    }

    fn skip_space_and_comments(&mut self) -> Result<(), Error> {
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() || c == '\u{feff}' => {
                    self.bump();
                }
                Some('/') => {
                    // Perlu intip dua karakter: kloning iterator murah
                    // karena hanya penunjuk ke sisa string.
                    let mut lookahead = self.chars.clone();
                    lookahead.next();
                    match lookahead.next() {
                        Some('/') => {
                            while let Some(c) = self.peek() {
                                if c == '\n' {
                                    break;
                                }
                                self.bump();
                            }
                        }
                        Some('*') => {
                            let line = self.line;
                            let column = self.column;
                            self.bump();
                            self.bump();
                            let mut closed = false;
                            while let Some(c) = self.bump() {
                                if c == '*' && self.peek() == Some('/') {
                                    self.bump();
                                    closed = true;
                                    break;
                                }
                            }
                            if !closed {
                                return Err(Error::lex(
                                    "komentar '/*' tidak ditutup dengan '*/'",
                                    line,
                                    column,
                                ));
                            }
                        }
                        _ => return Ok(()),
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn number(&mut self, first: char, line: usize, column: usize) -> Result<f64, Error> {
        // Heksadesimal 0x...
        if first == '0' && matches!(self.peek(), Some('x' | 'X')) {
            self.bump();
            let mut text = String::new();
            while let Some(c) = self.peek() {
                if c.is_ascii_hexdigit() || c == '_' {
                    if c != '_' {
                        text.push(c);
                    }
                    self.bump();
                } else {
                    break;
                }
            }
            if text.is_empty() {
                return Err(Error::lex(
                    "angka heksadesimal '0x' tanpa digit",
                    line,
                    column,
                ));
            }
            let value = u64::from_str_radix(&text, 16)
                .map_err(|_| Error::lex("angka heksadesimal terlalu besar", line, column))?;
            return Ok(value as f64);
        }

        let mut text = String::new();
        text.push(first);
        let mut seen_dot = first == '.';
        while let Some(c) = self.peek() {
            match c {
                c if c.is_ascii_digit() => {
                    text.push(c);
                    self.bump();
                }
                '_' => {
                    self.bump();
                }
                '.' if !seen_dot => {
                    // Jangan telan '.' milik member access, mis. `1.foo`
                    // tidak valid, tetapi `1..` juga bukan angka; titik
                    // hanya bagian angka bila diikuti digit.
                    let mut lookahead = self.chars.clone();
                    lookahead.next();
                    if lookahead.next().is_some_and(|n| n.is_ascii_digit()) {
                        seen_dot = true;
                        text.push('.');
                        self.bump();
                    } else {
                        break;
                    }
                }
                'e' | 'E' => {
                    text.push(c);
                    self.bump();
                    if matches!(self.peek(), Some('+' | '-')) {
                        text.push(self.bump().expect("peeked"));
                    }
                    if !self.peek().is_some_and(|n| n.is_ascii_digit()) {
                        return Err(Error::lex("eksponen angka tidak lengkap", line, column));
                    }
                    while let Some(d) = self.peek() {
                        if d.is_ascii_digit() {
                            text.push(d);
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    break;
                }
                _ => break,
            }
        }
        let value = text
            .parse::<f64>()
            .map_err(|_| Error::lex(format!("angka '{text}' tidak valid"), line, column))?;
        // Kebijakan angka non-finite: bahasa ini tidak punya inf/NaN.
        // Literal yang meluap (1e999) adalah error, bukan diam-diam inf.
        if !value.is_finite() {
            return Err(Error::lex(
                format!("angka '{text}' di luar rentang angka berhingga"),
                line,
                column,
            ));
        }
        Ok(value)
    }

    fn string(&mut self, quote: char, line: usize, column: usize) -> Result<String, Error> {
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                return Err(Error::lex("string tidak ditutup", line, column));
            };
            match ch {
                c if c == quote => return Ok(out),
                '\n' => {
                    return Err(Error::lex(
                        "string tidak boleh mengandung baris baru mentah; gunakan \\n",
                        line,
                        column,
                    ));
                }
                '\\' => {
                    let esc_line = self.line;
                    let esc_column = self.column;
                    let Some(esc) = self.bump() else {
                        return Err(Error::lex("string tidak ditutup", line, column));
                    };
                    match esc {
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        '0' => out.push('\0'),
                        '\\' => out.push('\\'),
                        '"' => out.push('"'),
                        '\'' => out.push('\''),
                        '/' => out.push('/'),
                        'x' => {
                            let code = self.hex_digits(2, esc_line, esc_column)?;
                            let ch = char::from_u32(code).ok_or_else(|| {
                                Error::lex("escape \\x tidak valid", esc_line, esc_column)
                            })?;
                            out.push(ch);
                        }
                        'u' => {
                            let code = if self.eat('{') {
                                let mut value: u32 = 0;
                                let mut digits = 0;
                                loop {
                                    match self.bump() {
                                        Some('}') => break,
                                        Some(c) if c.is_ascii_hexdigit() => {
                                            value = value
                                                .checked_mul(16)
                                                .and_then(|v| {
                                                    v.checked_add(c.to_digit(16).expect("hex"))
                                                })
                                                .ok_or_else(|| {
                                                    Error::lex(
                                                        "escape \\u{...} terlalu besar",
                                                        esc_line,
                                                        esc_column,
                                                    )
                                                })?;
                                            digits += 1;
                                        }
                                        _ => {
                                            return Err(Error::lex(
                                                "escape \\u{...} tidak valid",
                                                esc_line,
                                                esc_column,
                                            ));
                                        }
                                    }
                                }
                                if digits == 0 {
                                    return Err(Error::lex(
                                        "escape \\u{} kosong",
                                        esc_line,
                                        esc_column,
                                    ));
                                }
                                value
                            } else {
                                self.hex_digits(4, esc_line, esc_column)?
                            };
                            let ch = char::from_u32(code).ok_or_else(|| {
                                Error::lex(
                                    "escape \\u bukan karakter Unicode valid",
                                    esc_line,
                                    esc_column,
                                )
                            })?;
                            out.push(ch);
                        }
                        other => {
                            return Err(Error::lex(
                                format!("escape '\\{other}' tidak dikenal"),
                                esc_line,
                                esc_column,
                            ));
                        }
                    }
                }
                c => out.push(c),
            }
        }
    }

    fn hex_digits(&mut self, count: usize, line: usize, column: usize) -> Result<u32, Error> {
        let mut value: u32 = 0;
        for _ in 0..count {
            match self.bump() {
                Some(c) if c.is_ascii_hexdigit() => {
                    value = value * 16 + c.to_digit(16).expect("hex");
                }
                _ => {
                    return Err(Error::lex(
                        "escape heksadesimal tidak lengkap",
                        line,
                        column,
                    ));
                }
            }
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(source: &str) -> Vec<TokenKind> {
        lex(source)
            .expect("lex ok")
            .into_iter()
            .map(|t| t.kind)
            .collect()
    }

    #[test]
    fn tokens_and_comments() {
        assert_eq!(
            kinds("let x = 1; // komentar\n/* blok */ x += 2.5e2"),
            vec![
                TokenKind::Let,
                TokenKind::Ident("x".to_string()),
                TokenKind::Assign,
                TokenKind::Number(1.0),
                TokenKind::Semicolon,
                TokenKind::Ident("x".to_string()),
                TokenKind::PlusAssign,
                TokenKind::Number(250.0),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn string_escapes() {
        assert_eq!(
            kinds(r#""a\nbé\u{1F600}" 'c'"#),
            vec![
                TokenKind::String("a\nbé\u{1F600}".to_string()),
                TokenKind::String("c".to_string()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lex_errors_have_position() {
        let err = lex("let x = \"abc").expect_err("harus gagal");
        assert_eq!(err.line(), Some(1));
        assert!(lex("/* tidak ditutup").is_err());
        assert!(lex("a & b").is_err());
        assert!(lex(r#""\q""#).is_err());
    }

    #[test]
    fn hex_and_underscores() {
        assert_eq!(
            kinds("0xFF 1_000 .5"),
            vec![
                TokenKind::Number(255.0),
                TokenKind::Number(1000.0),
                TokenKind::Number(0.5),
                TokenKind::Eof,
            ]
        );
    }
}
