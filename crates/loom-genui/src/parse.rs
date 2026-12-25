//! Recursive-descent parser for OpenUI Lang statements and pure expressions.

use crate::catalog::{ACTIONS, BUILTINS, COMPONENTS, DROPPED};
use crate::lex::{Tok, Token};
use crate::{MAX_NEST, MAX_STATEMENTS, ParseError, err};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnaryOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    And,
    Or,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Expr {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Ref(String, usize),
    Var(String, usize),
    List(Vec<Expr>),
    Obj(Vec<(String, Expr)>),
    Call { name: String, at: bool, args: Vec<(Option<String>, Expr)>, line: usize },
    Unary { op: UnaryOp, expr: Box<Expr>, line: usize },
    Binary { op: BinOp, lhs: Box<Expr>, rhs: Box<Expr>, line: usize },
    Ternary { cond: Box<Expr>, then_e: Box<Expr>, else_e: Box<Expr>, line: usize },
    Field { base: Box<Expr>, field: String, line: usize },
    Index { base: Box<Expr>, index: Box<Expr>, line: usize },
}

pub(crate) struct Stmt {
    pub(crate) name: String,
    pub(crate) is_var: bool,
    pub(crate) value: Expr,
    pub(crate) line: usize,
}

enum PErr {
    Incomplete,
    Hard(ParseError),
}

impl From<ParseError> for PErr {
    fn from(e: ParseError) -> PErr {
        PErr::Hard(e)
    }
}

struct Parser<'a> {
    toks: &'a [Token],
    i: usize,
    nest: usize,
}

pub(crate) fn statements(toks: &[Token], streaming: bool) -> Result<Vec<Stmt>, ParseError> {
    let mut p = Parser { toks, i: 0, nest: 0 };
    let mut out = Vec::new();
    loop {
        p.skip_newlines();
        if p.peek() == &Tok::Eof {
            return Ok(out);
        }
        match p.statement() {
            Ok(s) => out.push(s),
            Err(PErr::Incomplete) if streaming => return Ok(out),
            Err(PErr::Incomplete) => return err(p.line(), "the program ends in the middle of a statement"),
            Err(PErr::Hard(e)) => return Err(e),
        }
        if out.len() > MAX_STATEMENTS {
            return err(0, format!("more than {MAX_STATEMENTS} statements"));
        }
    }
}

impl Parser<'_> {
    fn peek(&self) -> &Tok {
        &self.toks[self.i.min(self.toks.len() - 1)].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.i + n).min(self.toks.len() - 1)].tok
    }
    fn line(&self) -> usize {
        self.toks[self.i.min(self.toks.len() - 1)].line
    }
    fn bump(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.i < self.toks.len() - 1 {
            self.i += 1;
        }
        t
    }
    fn skip_newlines(&mut self) {
        while self.peek() == &Tok::Newline {
            self.bump();
        }
    }
    fn unexpected<T>(&self, wanted: &str) -> Result<T, PErr> {
        let t = self.peek();
        if matches!(t, Tok::Eof) {
            Err(PErr::Incomplete)
        } else {
            Err(PErr::Hard(ParseError {
                line: self.line(),
                message: format!("expected {wanted}, found {}", describe(t)),
            }))
        }
    }
    fn expect(&mut self, t: Tok, wanted: &str) -> Result<(), PErr> {
        if *self.peek() == t {
            self.bump();
            Ok(())
        } else {
            self.unexpected(wanted)
        }
    }
    fn enter(&mut self, line: usize) -> Result<(), PErr> {
        self.nest += 1;
        if self.nest > MAX_NEST {
            return Err(PErr::Hard(ParseError {
                line,
                message: format!("expressions nested more than {MAX_NEST} deep"),
            }));
        }
        Ok(())
    }

    fn statement(&mut self) -> Result<Stmt, PErr> {
        let line = self.line();
        let tok = self.peek().clone();
        let (name, is_var) = if let Tok::Ident(name) = tok {
            (name, false)
        } else if let Tok::Var(name) = tok {
            (name, true)
        } else {
            return self.unexpected("a statement (`name = ...`)");
        };
        self.bump();
        self.expect(Tok::Eq, "`=` after the name")?;
        let value = self.expr()?;
        if matches!(self.peek(), Tok::Newline | Tok::Eof) {
            Ok(Stmt { name, is_var, value, line })
        } else {
            self.unexpected("the end of the line")
        }
    }

    fn expr(&mut self) -> Result<Expr, PErr> {
        self.ternary()
    }

    fn ternary(&mut self) -> Result<Expr, PErr> {
        let cond = self.logical_or()?;
        if *self.peek() != Tok::Question {
            return Ok(cond);
        }
        let line = self.line();
        self.enter(line)?;
        self.bump();
        self.skip_newlines();
        let then_e = self.expr()?;
        self.skip_newlines();
        self.expect(Tok::Colon, "`:` in ternary expression")?;
        self.skip_newlines();
        let else_e = self.expr()?;
        self.nest -= 1;
        Ok(Expr::Ternary { cond: Box::new(cond), then_e: Box::new(then_e), else_e: Box::new(else_e), line })
    }

    fn logical_or(&mut self) -> Result<Expr, PErr> {
        let mut lhs = self.logical_and()?;
        while *self.peek() == Tok::OrOr {
            let line = self.line();
            self.bump();
            self.skip_newlines();
            let rhs = self.logical_and()?;
            lhs = Expr::Binary { op: BinOp::Or, lhs: Box::new(lhs), rhs: Box::new(rhs), line };
        }
        Ok(lhs)
    }

    fn logical_and(&mut self) -> Result<Expr, PErr> {
        let mut lhs = self.equality()?;
        while *self.peek() == Tok::AndAnd {
            let line = self.line();
            self.bump();
            self.skip_newlines();
            let rhs = self.equality()?;
            lhs = Expr::Binary { op: BinOp::And, lhs: Box::new(lhs), rhs: Box::new(rhs), line };
        }
        Ok(lhs)
    }

    fn equality(&mut self) -> Result<Expr, PErr> {
        let mut lhs = self.comparison()?;
        loop {
            let op = if *self.peek() == Tok::EqEq {
                BinOp::Eq
            } else if *self.peek() == Tok::NotEq {
                BinOp::NotEq
            } else {
                break;
            };
            let line = self.line();
            self.bump();
            let rhs = self.comparison()?;
            lhs = Expr::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs), line };
        }
        Ok(lhs)
    }

    fn comparison(&mut self) -> Result<Expr, PErr> {
        let mut lhs = self.additive()?;
        loop {
            let op = if *self.peek() == Tok::Lt {
                BinOp::Lt
            } else if *self.peek() == Tok::LtEq {
                BinOp::LtEq
            } else if *self.peek() == Tok::Gt {
                BinOp::Gt
            } else if *self.peek() == Tok::GtEq {
                BinOp::GtEq
            } else {
                break;
            };
            let line = self.line();
            self.bump();
            let rhs = self.additive()?;
            lhs = Expr::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs), line };
        }
        Ok(lhs)
    }

    fn additive(&mut self) -> Result<Expr, PErr> {
        let mut lhs = self.multiplicative()?;
        loop {
            let op = if *self.peek() == Tok::Plus {
                BinOp::Add
            } else if *self.peek() == Tok::Minus {
                BinOp::Sub
            } else {
                break;
            };
            let line = self.line();
            self.bump();
            let rhs = self.multiplicative()?;
            lhs = Expr::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs), line };
        }
        Ok(lhs)
    }

    fn multiplicative(&mut self) -> Result<Expr, PErr> {
        let mut lhs = self.unary()?;
        loop {
            let op = if *self.peek() == Tok::Star {
                BinOp::Mul
            } else if *self.peek() == Tok::Slash {
                BinOp::Div
            } else {
                break;
            };
            let line = self.line();
            self.bump();
            let rhs = self.unary()?;
            lhs = Expr::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs), line };
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<Expr, PErr> {
        let op = if *self.peek() == Tok::Minus {
            UnaryOp::Neg
        } else if *self.peek() == Tok::Bang {
            UnaryOp::Not
        } else {
            return self.postfix();
        };
        let line = self.line();
        self.enter(line)?;
        self.bump();
        let inner = self.unary()?;
        self.nest -= 1;
        Ok(Expr::Unary { op, expr: Box::new(inner), line })
    }

    fn postfix(&mut self) -> Result<Expr, PErr> {
        let mut base = self.primary()?;
        loop {
            if *self.peek() == Tok::Dot {
                let line = self.line();
                self.bump();
                let t = self.bump();
                let field = if let Tok::Ident(f) = t {
                    f
                } else if matches!(t, Tok::Eof) {
                    return Err(PErr::Incomplete);
                } else {
                    return Err(PErr::Hard(ParseError {
                        line,
                        message: format!("expected field name after `.`, found {}", describe(&t)),
                    }));
                };
                base = Expr::Field { base: Box::new(base), field, line };
            } else if *self.peek() == Tok::LBrack {
                let line = self.line();
                self.enter(line)?;
                self.bump();
                self.skip_newlines();
                let idx = self.expr()?;
                self.skip_newlines();
                self.expect(Tok::RBrack, "`]`")?;
                self.nest -= 1;
                base = Expr::Index { base: Box::new(base), index: Box::new(idx), line };
            } else {
                break;
            }
        }
        Ok(base)
    }

    fn primary(&mut self) -> Result<Expr, PErr> {
        let line = self.line();
        let t = self.bump();
        if let Tok::Str(s) = t {
            Ok(Expr::Str(s))
        } else if let Tok::Num(n) = t {
            Ok(Expr::Num(n))
        } else if matches!(t, Tok::LParen) {
            self.enter(line)?;
            self.skip_newlines();
            let inner = self.expr()?;
            self.skip_newlines();
            self.expect(Tok::RParen, "`)`")?;
            self.nest -= 1;
            Ok(inner)
        } else if let Tok::Ident(id) = t {
            self.ident_expr(id, line)
        } else if let Tok::At(name) = t {
            self.at_expr(name, line)
        } else if let Tok::Var(name) = t {
            if self.peek() == &Tok::LParen {
                return Err(PErr::Hard(ParseError {
                    line,
                    message: "`$state(...)` is not supported: declare card defaults as `$name = value`".into(),
                }));
            }
            Ok(Expr::Var(name, line))
        } else if matches!(t, Tok::LBrack) {
            self.list(line)
        } else if matches!(t, Tok::LBrace) {
            self.object(line)
        } else if matches!(t, Tok::Eof) {
            Err(PErr::Incomplete)
        } else {
            Err(PErr::Hard(ParseError {
                line,
                message: format!("expected a value, found {}", describe(&t)),
            }))
        }
    }

    fn ident_expr(&mut self, id: String, line: usize) -> Result<Expr, PErr> {
        match id.as_str() {
            "true" => Ok(Expr::Bool(true)),
            "false" => Ok(Expr::Bool(false)),
            "null" => Ok(Expr::Null),
            _ if self.peek() == &Tok::LParen => {
                if let Some((_, why)) = DROPPED.iter().find(|(n, _)| *n == id && matches!(*n, "Query" | "Mutation")) {
                    return Err(PErr::Hard(ParseError { line, message: (*why).to_owned() }));
                }
                if !COMPONENTS.iter().any(|c| c.name == id) {
                    return Err(PErr::Hard(ParseError {
                        line,
                        message: format!(
                            "`{id}` is not a component Loom knows ({})",
                            COMPONENTS.iter().map(|c| c.name).collect::<Vec<_>>().join(", ")
                        ),
                    }));
                }
                self.call(id, false, line)
            }
            _ => Ok(Expr::Ref(id, line)),
        }
    }

    fn at_expr(&mut self, name: String, line: usize) -> Result<Expr, PErr> {
        if let Some((_, why)) = DROPPED.iter().find(|(n, _)| *n == name && matches!(*n, "Set" | "Run")) {
            return Err(PErr::Hard(ParseError { line, message: (*why).to_owned() }));
        }
        if !BUILTINS.iter().chain(ACTIONS).any(|b| b.name == name) {
            return Err(PErr::Hard(ParseError {
                line,
                message: format!("`@{name}` is not a built-in or action Loom knows"),
            }));
        }
        if self.peek() != &Tok::LParen {
            return self.unexpected(&format!("`(` after @{name}"));
        }
        self.call(name, true, line)
    }

    fn list(&mut self, line: usize) -> Result<Expr, PErr> {
        self.enter(line)?;
        let mut items = Vec::new();
        loop {
            self.skip_newlines();
            if self.peek() == &Tok::RBrack {
                self.bump();
                break;
            }
            items.push(self.expr()?);
            self.skip_newlines();
            if *self.peek() == Tok::Comma {
                self.bump();
            } else if *self.peek() != Tok::RBrack {
                return self.unexpected("`,` or `]`");
            }
        }
        self.nest -= 1;
        Ok(Expr::List(items))
    }

    fn object(&mut self, line: usize) -> Result<Expr, PErr> {
        self.enter(line)?;
        let mut fields = Vec::new();
        loop {
            self.skip_newlines();
            let t = self.bump();
            let key = if matches!(t, Tok::RBrace) {
                break;
            } else if let Tok::Ident(k) | Tok::Str(k) = t {
                k
            } else if matches!(t, Tok::Eof) {
                return Err(PErr::Incomplete);
            } else {
                return Err(PErr::Hard(ParseError {
                    line: self.line(),
                    message: format!("expected an object key, found {}", describe(&t)),
                }));
            };
            self.skip_newlines();
            if !matches!(self.peek(), Tok::Colon | Tok::Eq) {
                return self.unexpected("`:` after an object key");
            }
            self.bump();
            self.skip_newlines();
            let v = self.expr()?;
            if fields.iter().any(|(k, _): &(String, Expr)| *k == key) {
                return Err(PErr::Hard(ParseError {
                    line,
                    message: format!("the key `{key}` appears twice in one object"),
                }));
            }
            fields.push((key, v));
            self.skip_newlines();
            if *self.peek() == Tok::Comma {
                self.bump();
            } else if *self.peek() != Tok::RBrace {
                return self.unexpected("`,` or `}`");
            }
        }
        self.nest -= 1;
        Ok(Expr::Obj(fields))
    }

    fn call(&mut self, name: String, at: bool, line: usize) -> Result<Expr, PErr> {
        self.expect(Tok::LParen, "`(`")?;
        self.enter(line)?;
        let mut args = Vec::new();
        loop {
            self.skip_newlines();
            if self.peek() == &Tok::RParen {
                self.bump();
                break;
            }
            let named = match (self.peek().clone(), self.peek_at(1)) {
                (Tok::Ident(n), Tok::Colon | Tok::Eq) => Some(n),
                _ => None,
            };
            if named.is_some() {
                self.bump();
                self.bump();
                self.skip_newlines();
            }
            let v = self.expr()?;
            args.push((named, v));
            self.skip_newlines();
            if *self.peek() == Tok::Comma {
                self.bump();
            } else if *self.peek() != Tok::RParen {
                return self.unexpected("`,` or `)`");
            }
        }
        self.nest -= 1;
        Ok(Expr::Call { name, at, args, line })
    }
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("`{s}`"),
        Tok::At(s) => format!("`@{s}`"),
        Tok::Var(s) => format!("`${s}`"),
        Tok::Str(_) => "a string".into(),
        Tok::Num(_) => "a number".into(),
        Tok::Newline => "the end of the line".into(),
        Tok::Eof => "the end".into(),
        Tok::LParen => "`(`".into(),
        Tok::RParen => "`)`".into(),
        Tok::LBrack => "`[`".into(),
        Tok::RBrack => "`]`".into(),
        Tok::LBrace => "`{`".into(),
        Tok::RBrace => "`}`".into(),
        Tok::Comma => "`,`".into(),
        Tok::Colon => "`:`".into(),
        Tok::Dot => "`.`".into(),
        Tok::Question => "`?`".into(),
        Tok::Eq => "`=`".into(),
        Tok::EqEq => "`==`".into(),
        Tok::NotEq => "`!=`".into(),
        Tok::Lt => "`<`".into(),
        Tok::LtEq => "`<=`".into(),
        Tok::Gt => "`>`".into(),
        Tok::GtEq => "`>=`".into(),
        Tok::Plus => "`+`".into(),
        Tok::Minus => "`-`".into(),
        Tok::Star => "`*`".into(),
        Tok::Slash => "`/`".into(),
        Tok::AndAnd => "`&&`".into(),
        Tok::OrOr => "`||`".into(),
        Tok::Bang => "`!`".into(),
    }
}
