//! Streaming-safe lexer for OpenUI Lang programs and pure expressions.

use crate::{ParseError, err};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tok {
    Ident(String),
    At(String),
    Var(String),
    Str(String),
    Num(f64),
    LParen,
    RParen,
    LBrack,
    RBrack,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    Question,
    Eq,
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Plus,
    Minus,
    Star,
    Slash,
    AndAnd,
    OrOr,
    Bang,
    Newline,
    Eof,
}

#[derive(Clone, Debug)]
pub(crate) struct Token {
    pub(crate) tok: Tok,
    pub(crate) line: usize,
}

fn lex_string(b: &[char], i: &mut usize, line: &mut usize, streaming: bool) -> Result<Option<Token>, ParseError> {
    let (start_line, quote) = (*line, b[*i]);
    let mut s = String::new();
    *i += 1;
    let mut closed = false;
    while *i < b.len() {
        let c = b[*i];
        if c == quote {
            closed = true;
            *i += 1;
            break;
        }
        if c == '\n' {
            *line += 1;
        }
        if c == '\\' {
            let Some(&e) = b.get(*i + 1) else { break };
            *i += 2;
            match e {
                'n' => s.push('\n'),
                't' => s.push('\t'),
                'r' => {}
                '\\' | '"' | '\'' | '/' => s.push(e),
                'u' => {
                    let hex: String = b.iter().skip(*i).take(4).collect();
                    if hex.len() < 4 {
                        *i = b.len();
                        break;
                    }
                    match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        Some(ch) => s.push(ch),
                        None => return err(*line, "a bad \\u escape in a string"),
                    }
                    *i += 4;
                }
                other => return err(*line, format!("an unknown escape \\{other} in a string")),
            }
            continue;
        }
        s.push(c);
        *i += 1;
    }
    if !closed {
        return if streaming { Ok(None) } else { err(start_line, "a string is never closed") };
    }
    Ok(Some(Token { tok: Tok::Str(s), line: start_line }))
}

fn lex_number(b: &[char], i: &mut usize, line: usize) -> Result<Token, ParseError> {
    let start = *i;
    *i += 1;
    while *i < b.len() && (b[*i].is_ascii_digit() || b[*i] == '.' || b[*i] == '_') {
        *i += 1;
    }
    if *i < b.len() && (b[*i] == 'e' || b[*i] == 'E') {
        let mut j = *i + 1;
        if j < b.len() && (b[j] == '+' || b[j] == '-') {
            j += 1;
        }
        if j < b.len() && b[j].is_ascii_digit() {
            *i = j;
            while *i < b.len() && b[*i].is_ascii_digit() {
                *i += 1;
            }
        }
    }
    let text: String = b[start..*i].iter().filter(|c| **c != '_').collect();
    match text.parse::<f64>() {
        Ok(n) if n.is_finite() => Ok(Token { tok: Tok::Num(n), line }),
        _ => err(line, format!("`{text}` is not a number")),
    }
}

fn lex_at(b: &[char], i: &mut usize, line: usize, streaming: bool) -> Result<Option<Token>, ParseError> {
    let start = *i + 1;
    let mut j = start;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == '_') {
        j += 1;
    }
    if j == start {
        return if streaming && j == b.len() {
            Ok(None)
        } else {
            err(line, "`@` must be followed by a built-in or action name")
        };
    }
    *i = j;
    Ok(Some(Token { tok: Tok::At(b[start..j].iter().collect()), line }))
}

fn lex_var(b: &[char], i: &mut usize, line: usize, streaming: bool) -> Result<Option<Token>, ParseError> {
    let start = *i + 1;
    let mut j = start;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == '_') {
        j += 1;
    }
    if j == start {
        return if streaming && j == b.len() {
            Ok(None)
        } else {
            err(line, "`$` must be followed by a variable name (e.g. `$env`)")
        };
    }
    *i = j;
    Ok(Some(Token { tok: Tok::Var(b[start..j].iter().collect()), line }))
}

fn lex_punct(b: &[char], i: &mut usize, line: usize) -> Result<Option<Token>, ParseError> {
    let c = b[*i];
    let next = b.get(*i + 1).copied();
    let (tok, len) = match (c, next) {
        ('=', Some('=')) => (Tok::EqEq, 2),
        ('!', Some('=')) => (Tok::NotEq, 2),
        ('<', Some('=')) => (Tok::LtEq, 2),
        ('>', Some('=')) => (Tok::GtEq, 2),
        ('&', Some('&')) => (Tok::AndAnd, 2),
        ('|', Some('|')) => (Tok::OrOr, 2),
        ('(', _) => (Tok::LParen, 1),
        (')', _) => (Tok::RParen, 1),
        ('[', _) => (Tok::LBrack, 1),
        (']', _) => (Tok::RBrack, 1),
        ('{', _) => (Tok::LBrace, 1),
        ('}', _) => (Tok::RBrace, 1),
        (',', _) => (Tok::Comma, 1),
        (':', _) => (Tok::Colon, 1),
        ('?', _) => (Tok::Question, 1),
        ('=', _) => (Tok::Eq, 1),
        ('<', _) => (Tok::Lt, 1),
        ('>', _) => (Tok::Gt, 1),
        ('+', _) => (Tok::Plus, 1),
        ('-', _) => (Tok::Minus, 1),
        ('*', _) => (Tok::Star, 1),
        ('/', _) => (Tok::Slash, 1),
        ('!', _) => (Tok::Bang, 1),
        _ => return Ok(None),
    };
    *i += len;
    Ok(Some(Token { tok, line }))
}

pub(crate) fn lex(src: &str, streaming: bool) -> Result<Vec<Token>, ParseError> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let (mut i, mut line) = (0usize, 1usize);
    while i < b.len() {
        let c = b[i];
        match c {
            '\n' => {
                out.push(Token { tok: Tok::Newline, line });
                line += 1;
                i += 1;
            }
            ';' => {
                out.push(Token { tok: Tok::Newline, line });
                i += 1;
            }
            c if c.is_whitespace() => i += 1,
            '#' => while i < b.len() && b[i] != '\n' { i += 1; },
            '/' if b.get(i + 1) == Some(&'/') => while i < b.len() && b[i] != '\n' { i += 1; },
            '"' | '\'' => match lex_string(&b, &mut i, &mut line, streaming)? {
                Some(tok) => out.push(tok),
                None => break,
            },
            '@' => match lex_at(&b, &mut i, line, streaming)? {
                Some(tok) => out.push(tok),
                None => break,
            },
            '$' => match lex_var(&b, &mut i, line, streaming)? {
                Some(tok) => out.push(tok),
                None => break,
            },
            '.' => {
                let follows_value = out.last().is_some_and(|t| {
                    matches!(t.tok, Tok::Ident(_) | Tok::RParen | Tok::RBrack | Tok::RBrace)
                });
                if !follows_value && b.get(i + 1).is_some_and(char::is_ascii_digit) {
                    out.push(lex_number(&b, &mut i, line)?);
                } else {
                    out.push(Token { tok: Tok::Dot, line });
                    i += 1;
                }
            }
            c if c.is_ascii_digit() => out.push(lex_number(&b, &mut i, line)?),
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                    i += 1;
                }
                out.push(Token { tok: Tok::Ident(b[start..i].iter().collect()), line });
            }
            _ => match lex_punct(&b, &mut i, line)? {
                Some(tok) => out.push(tok),
                None => return err(line, format!("unexpected `{c}`")),
            },
        }
    }
    out.push(Token { tok: Tok::Eof, line });
    Ok(out)
}
