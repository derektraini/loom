//! Bounded pure evaluator for OpenUI Lang expressions, built-ins, and actions.

use std::collections::HashMap;

use crate::catalog::{ACTIONS, BUILTINS, COMPONENTS, Spec};
use crate::components;
use crate::form::FieldValue;
use crate::parse::{BinOp, Expr, UnaryOp};
use crate::{
    Action, Document, MAX_DEPTH, MAX_LIST_ITEMS, MAX_MESSAGE, MAX_NEST, MAX_STRING_BYTES, MAX_WORK,
    Node, ParseError, Tone, err, number, web_url,
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<Val>),
    Obj(Vec<(String, Val)>),
    Node(Box<Node>),
    Action(Action),
    Missing,
}

impl Val {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Val::Null => "null",
            Val::Bool(_) => "a boolean",
            Val::Num(_) => "a number",
            Val::Str(_) => "a string",
            Val::List(_) => "a list",
            Val::Obj(_) => "an object",
            Val::Node(_) => "a component",
            Val::Action(_) => "an action",
            Val::Missing => "an unfinished value",
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Val::Null | Val::Missing => false,
            Val::Bool(b) => *b,
            Val::Num(n) => *n != 0.0 && !n.is_nan(),
            Val::Str(s) => !s.is_empty(),
            Val::List(l) => !l.is_empty(),
            Val::Obj(o) => !o.is_empty(),
            Val::Node(_) | Val::Action(_) => true,
        }
    }
}

pub(crate) struct Eval<'a> {
    defs: &'a HashMap<&'a str, (&'a Expr, usize)>,
    pub(crate) vars: HashMap<String, Val>,
    pub(crate) auto_bind: usize,
    streaming: bool,
    visiting: Vec<&'a str>,
    work: usize,
    pub(crate) cells: usize,
}

pub(crate) fn eval_root(
    defs: &HashMap<&str, (&Expr, usize)>,
    var_stmts: &[(&str, &Expr, usize)],
    root: &Expr,
    line: usize,
    streaming: bool,
) -> Result<Document, ParseError> {
    let mut ev = Eval {
        defs,
        vars: HashMap::new(),
        auto_bind: 0,
        streaming,
        visiting: vec!["root"],
        work: 0,
        cells: 0,
    };
    let mut defaults = Vec::new();
    for &(name, expr, sline) in var_stmts {
        let v = ev.eval(expr, 0, 0, sline)?;
        if v != Val::Missing {
            if let Some(fv) = val_to_field_value(&v) {
                defaults.push((name.to_owned(), fv));
            }
            ev.vars.insert(name.to_owned(), v);
        }
    }
    match ev.eval(root, 0, 0, line)? {
        Val::Node(root) => Ok(Document { root: *root, defaults }),
        Val::Missing => err(line, "`root` is not complete yet"),
        other @ (Val::Null
        | Val::Bool(_)
        | Val::Num(_)
        | Val::Str(_)
        | Val::List(_)
        | Val::Obj(_)
        | Val::Action(_)) => err(line, format!("`root` must be a component, not {}", other.kind())),
    }
}

impl<'a> Eval<'a> {
    pub(crate) fn var_default_text(&self, name: &str) -> Option<String> {
        match self.vars.get(name)? {
            Val::Str(s) => Some(s.clone()),
            Val::Num(n) => Some(number(*n)),
            Val::Bool(b) => Some(b.to_string()),
            Val::Null | Val::List(_) | Val::Obj(_) | Val::Node(_) | Val::Action(_) | Val::Missing => None,
        }
    }

    pub(crate) fn var_default_bool(&self, name: &str) -> Option<bool> {
        match self.vars.get(name)? {
            Val::Bool(b) => Some(*b),
            Val::Null
            | Val::Num(_)
            | Val::Str(_)
            | Val::List(_)
            | Val::Obj(_)
            | Val::Node(_)
            | Val::Action(_)
            | Val::Missing => None,
        }
    }

    pub(crate) fn var_default_num(&self, name: &str) -> Option<f64> {
        match self.vars.get(name)? {
            Val::Num(n) => Some(*n),
            Val::Null
            | Val::Bool(_)
            | Val::Str(_)
            | Val::List(_)
            | Val::Obj(_)
            | Val::Node(_)
            | Val::Action(_)
            | Val::Missing => None,
        }
    }

    pub(crate) fn next_auto_bind(&mut self) -> usize {
        let id = self.auto_bind;
        self.auto_bind += 1;
        id
    }

    fn tick(&mut self, line: usize) -> Result<(), ParseError> {
        self.work += 1;
        if self.work > MAX_WORK {
            return err(line, "the program describes too large a tree");
        }
        Ok(())
    }

    fn eval(&mut self, e: &'a Expr, depth: usize, nest: usize, line: usize) -> Result<Val, ParseError> {
        self.tick(line)?;
        if nest > MAX_NEST {
            return err(line, format!("values nested more than {MAX_NEST} deep"));
        }
        match e {
            Expr::Null => Ok(Val::Null),
            Expr::Bool(b) => Ok(Val::Bool(*b)),
            Expr::Num(n) => Ok(Val::Num(*n)),
            Expr::Str(s) => check_string(s.clone(), line),
            Expr::Var(name, _) => {
                Ok(self.vars.get(name.as_str()).cloned().unwrap_or_else(|| Val::Str(format!("${name}"))))
            }
            Expr::Ref(name, rline) => self.eval_ref(name, depth, nest, *rline),
            Expr::List(items) => self.eval_list(items, depth, nest, line),
            Expr::Obj(fields) => self.eval_obj(fields, depth, nest, line),
            Expr::Call { name, at, args, line } => self.eval_call(name, *at, args, depth, nest, *line),
            Expr::Unary { op, expr, line } => self.eval_unary(*op, expr, depth, nest, *line),
            Expr::Binary { op, lhs, rhs, line } => self.eval_binary(*op, lhs, rhs, depth, nest, *line),
            Expr::Ternary { cond, then_e, else_e, line } => {
                let c = self.eval(cond, depth, nest + 1, *line)?;
                if c == Val::Missing {
                    return Ok(Val::Missing);
                }
                if c.truthy() {
                    self.eval(then_e, depth, nest + 1, *line)
                } else {
                    self.eval(else_e, depth, nest + 1, *line)
                }
            }
            Expr::Field { base, field, line } => self.eval_field(base, field, depth, nest, *line),
            Expr::Index { base, index, line } => self.eval_index(base, index, depth, nest, *line),
        }
    }

    fn eval_ref(&mut self, name: &str, depth: usize, nest: usize, line: usize) -> Result<Val, ParseError> {
        let Some(&(def, def_line)) = self.defs.get(name) else {
            return if self.streaming { Ok(Val::Missing) } else { err(line, format!("`{name}` is never defined")) };
        };
        if self.visiting.contains(&name) {
            return err(line, format!("`{name}` refers to itself (a cycle: {} -> {name})", self.visiting.join(" -> ")));
        }
        let Some((&key_ref, _)) = self.defs.get_key_value(name) else {
            return err(line, format!("`{name}` is never defined"));
        };
        self.visiting.push(key_ref);
        let v = self.eval(def, depth, nest + 1, def_line);
        self.visiting.pop();
        v
    }

    fn eval_list(&mut self, items: &'a [Expr], depth: usize, nest: usize, line: usize) -> Result<Val, ParseError> {
        if items.len() > MAX_LIST_ITEMS {
            return err(line, format!("a list has more than {MAX_LIST_ITEMS} items"));
        }
        let mut out = Vec::with_capacity(items.len());
        for it in items {
            let v = self.eval(it, depth, nest + 1, line)?;
            if !matches!(v, Val::Missing) {
                out.push(v);
            }
        }
        Ok(Val::List(out))
    }

    fn eval_obj(&mut self, fields: &'a [(String, Expr)], depth: usize, nest: usize, line: usize) -> Result<Val, ParseError> {
        if fields.len() > MAX_LIST_ITEMS {
            return err(line, format!("an object has more than {MAX_LIST_ITEMS} fields"));
        }
        let mut out = Vec::with_capacity(fields.len());
        for (k, v) in fields {
            let v = self.eval(v, depth, nest + 1, line)?;
            if !matches!(v, Val::Missing) {
                out.push((k.clone(), v));
            }
        }
        Ok(Val::Obj(out))
    }

    fn eval_unary(&mut self, op: UnaryOp, expr: &'a Expr, depth: usize, nest: usize, line: usize) -> Result<Val, ParseError> {
        let v = self.eval(expr, depth, nest + 1, line)?;
        if v == Val::Missing {
            return Ok(Val::Missing);
        }
        match op {
            UnaryOp::Not => Ok(Val::Bool(!v.truthy())),
            UnaryOp::Neg => {
                if let Val::Num(n) = v {
                    Ok(Val::Num(-n))
                } else {
                    err(line, format!("unary `-` needs a number, not {}", v.kind()))
                }
            }
        }
    }

    fn eval_binary(
        &mut self,
        op: BinOp,
        lhs_e: &'a Expr,
        rhs_e: &'a Expr,
        depth: usize,
        nest: usize,
        line: usize,
    ) -> Result<Val, ParseError> {
        let lhs = self.eval(lhs_e, depth, nest + 1, line)?;
        if lhs == Val::Missing {
            return Ok(Val::Missing);
        }
        // Short-circuit logical operators so guards like `total > 0 && x / total > 1` are safe.
        match op {
            BinOp::And => {
                if !lhs.truthy() {
                    return Ok(Val::Bool(false));
                }
                let rhs = self.eval(rhs_e, depth, nest + 1, line)?;
                return Ok(if rhs == Val::Missing { Val::Missing } else { Val::Bool(rhs.truthy()) });
            }
            BinOp::Or => {
                if lhs.truthy() {
                    return Ok(Val::Bool(true));
                }
                let rhs = self.eval(rhs_e, depth, nest + 1, line)?;
                return Ok(if rhs == Val::Missing { Val::Missing } else { Val::Bool(rhs.truthy()) });
            }
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::Eq
            | BinOp::NotEq
            | BinOp::Lt
            | BinOp::LtEq
            | BinOp::Gt
            | BinOp::GtEq => {}
        }
        let rhs = self.eval(rhs_e, depth, nest + 1, line)?;
        if rhs == Val::Missing {
            return Ok(Val::Missing);
        }
        apply_binary(op, lhs, rhs, line)
    }

    fn eval_field(&mut self, base_e: &'a Expr, field: &str, depth: usize, nest: usize, line: usize) -> Result<Val, ParseError> {
        let base = self.eval(base_e, depth, nest + 1, line)?;
        match base {
            Val::Missing => Ok(Val::Missing),
            Val::Obj(fields) => Ok(fields.into_iter().find(|(k, _)| k == field).map_or(Val::Null, |(_, v)| v)),
            Val::List(l) if field == "length" || field == "len" => Ok(Val::Num(l.len() as f64)),
            Val::Str(s) if field == "length" || field == "len" => Ok(Val::Num(s.chars().count() as f64)),
            other @ (Val::Null
            | Val::Bool(_)
            | Val::Num(_)
            | Val::Str(_)
            | Val::List(_)
            | Val::Node(_)
            | Val::Action(_)) => err(line, format!("cannot read `.{field}` on {}", other.kind())),
        }
    }

    fn eval_index(&mut self, base_e: &'a Expr, idx_e: &'a Expr, depth: usize, nest: usize, line: usize) -> Result<Val, ParseError> {
        let base = self.eval(base_e, depth, nest + 1, line)?;
        let idx = self.eval(idx_e, depth, nest + 1, line)?;
        if base == Val::Missing || idx == Val::Missing {
            return Ok(Val::Missing);
        }
        match (base, idx) {
            (Val::List(mut items), Val::Num(n)) if n.is_finite() && n >= 0.0 && n.fract() == 0.0 => {
                let i = n as usize;
                Ok(if i < items.len() { items.swap_remove(i) } else { Val::Null })
            }
            (Val::Obj(fields), Val::Str(key)) => {
                Ok(fields.into_iter().find(|(k, _)| k == &key).map_or(Val::Null, |(_, v)| v))
            }
            (b, i) => err(line, format!("cannot index {} with {}", b.kind(), i.kind())),
        }
    }

    fn eval_call(
        &mut self,
        name: &str,
        at: bool,
        args: &'a [(Option<String>, Expr)],
        depth: usize,
        nest: usize,
        line: usize,
    ) -> Result<Val, ParseError> {
        let spec = if at {
            BUILTINS.iter().chain(ACTIONS).find(|s| s.name == name)
        } else {
            COMPONENTS.iter().find(|s| s.name == name)
        };
        let Some(spec) = spec else {
            return err(line, format!("unknown `{name}`"));
        };
        let depth = if at { depth } else { depth + 1 };
        if depth > MAX_DEPTH {
            return err(line, format!("components nested more than {MAX_DEPTH} deep"));
        }
        let mut bound: Vec<Option<Val>> = vec![None; spec.params.len()];
        let mut next = 0;
        for (key, arg) in args {
            let slot = match key {
                Some(k) => match spec.params.iter().position(|p| p.name == k) {
                    Some(i) => i,
                    None => {
                        return err(line, format!("{} has no parameter `{k}` (it takes {})", spec.name, spec.signature(at)));
                    }
                },
                None => {
                    while next < bound.len() && bound[next].is_some() {
                        next += 1;
                    }
                    if next >= bound.len() {
                        return err(line, format!("too many arguments to {}", spec.signature(at)));
                    }
                    next
                }
            };
            if bound[slot].is_some() {
                return err(line, format!("`{}` is given twice to {}", spec.params[slot].name, spec.name));
            }
            let v = if spec.params[slot].name == "bind" {
                if let Expr::Var(vname, _) = arg {
                    Val::Str(vname.clone())
                } else {
                    self.eval(arg, depth, nest + 1, line)?
                }
            } else {
                self.eval(arg, depth, nest + 1, line)?
            };
            if v == Val::Missing {
                return Ok(Val::Missing);
            }
            bound[slot] = Some(v);
        }
        for (p, v) in spec.params.iter().zip(&bound) {
            if p.required && v.is_none() {
                return err(line, format!("{} needs `{}`", spec.signature(at), p.name));
            }
        }
        let mut a = Args { spec, vals: bound, line };
        Ok(if at { self.builtin(&mut a)? } else { Val::Node(Box::new(components::build(self, &mut a)?)) })
    }

    fn builtin(&mut self, a: &mut Args) -> Result<Val, ParseError> {
        let line = a.line;
        match a.spec.name {
            "Count" => match a.take("list") {
                Some(Val::List(l)) => Ok(Val::Num(l.len() as f64)),
                other => err(line, format!("@Count needs a list, not {}", kind(&other))),
            },
            "Sum" => Ok(Val::Num(self.collect_nums(a, "@Sum")?.into_iter().sum())),
            "Avg" => {
                let nums = self.collect_nums(a, "@Avg")?;
                Ok(Val::Num(if nums.is_empty() { 0.0 } else { nums.iter().sum::<f64>() / nums.len() as f64 }))
            }
            "Min" => {
                let nums = self.collect_nums(a, "@Min")?;
                Ok(nums.into_iter().reduce(f64::min).map_or(Val::Null, Val::Num))
            }
            "Max" => {
                let nums = self.collect_nums(a, "@Max")?;
                Ok(nums.into_iter().reduce(f64::max).map_or(Val::Null, Val::Num))
            }
            "Round" => {
                let n = a.num("number")?;
                let d = a.num_opt("decimals")?.unwrap_or(0.0).round().clamp(0.0, 6.0) as i32;
                let f = 10f64.powi(d);
                Ok(Val::Num((n * f).round() / f))
            }
            _ => self.builtin_format_or_action(a),
        }
    }

    fn builtin_format_or_action(&mut self, a: &mut Args) -> Result<Val, ParseError> {
        let line = a.line;
        match a.spec.name {
            "Pct" => {
                let part = a.num("part")?;
                let total = a.num("total")?;
                let d = a.num_opt("decimals")?.unwrap_or(0.0).round().clamp(0.0, 2.0) as usize;
                let pct = if total == 0.0 { 0.0 } else { (part / total) * 100.0 };
                Ok(Val::Str(format!("{pct:.d$}%")))
            }
            "Money" => {
                let amount = a.num("amount")?;
                let cur = a.text_opt("currency")?.unwrap_or_else(|| "USD".to_owned());
                check_string(format_money(amount, &cur), line)
            }
            "Compact" => check_string(format_compact(a.num("number")?), line),
            "Join" => {
                let Some(Val::List(list)) = a.take("list") else {
                    return err(line, "@Join needs a list");
                };
                let sep = a.text_opt("sep")?.unwrap_or_else(|| ", ".to_owned());
                let mut out = String::new();
                for (i, item) in list.iter().enumerate() {
                    self.tick(line)?;
                    if i > 0 {
                        out.push_str(&sep);
                    }
                    out.push_str(&as_text(item, line)?);
                    if out.len() > MAX_STRING_BYTES {
                        return err(line, "evaluated text is too long");
                    }
                }
                Ok(Val::Str(out))
            }
            "ToAssistant" => {
                let m = a.text("message")?;
                let m = m.trim();
                if m.is_empty() {
                    return err(line, "@ToAssistant needs a message that is not empty");
                }
                if m.chars().count() > MAX_MESSAGE {
                    return err(line, format!("@ToAssistant's message is over {MAX_MESSAGE} characters"));
                }
                Ok(Val::Action(Action::ToAssistant(m.to_owned())))
            }
            "OpenUrl" => match web_url(&a.text("url")?) {
                Some(u) => Ok(Val::Action(Action::OpenUrl(u))),
                None => err(line, "@OpenUrl takes only an http:// or https:// address"),
            },
            "Copy" => {
                let t = a.text("text")?;
                if t.is_empty() {
                    return err(line, "@Copy needs text that is not empty");
                }
                if t.chars().count() > MAX_MESSAGE {
                    return err(line, format!("@Copy text is over {MAX_MESSAGE} characters"));
                }
                Ok(Val::Action(Action::Copy(t)))
            }
            other => err(line, format!("unknown `@{other}`")),
        }
    }

    fn collect_nums(&mut self, a: &mut Args, name: &str) -> Result<Vec<f64>, ParseError> {
        let line = a.line;
        let list = match a.take("list") {
            Some(Val::List(l)) => l,
            other => return err(line, format!("{name} needs a list, not {}", kind(&other))),
        };
        let field = a.text_opt("field")?;
        let mut out = Vec::with_capacity(list.len());
        for v in &list {
            self.tick(line)?;
            let cell = match (&field, v) {
                (Some(f), Val::Obj(fields)) => fields.iter().find(|(k, _)| k == f).map(|(_, v)| v),
                (None, v) => Some(v),
                (Some(f), other) => {
                    return err(line, format!("{name}(list, \"{f}\") needs a list of objects, found {}", other.kind()));
                }
            };
            match cell {
                Some(Val::Num(n)) => out.push(*n),
                Some(Val::Null) | None => {}
                Some(other) => return err(line, format!("{name} reads numbers, found {}", other.kind())),
            }
        }
        Ok(out)
    }
}

fn val_to_field_value(v: &Val) -> Option<FieldValue> {
    match v {
        Val::Str(s) => Some(FieldValue::Text(s.clone())),
        Val::Num(n) => Some(FieldValue::Num(*n)),
        Val::Bool(b) => Some(FieldValue::Bool(*b)),
        Val::List(items) => {
            let bools: Vec<bool> = items
                .iter()
                .filter_map(|it| match it {
                    Val::Bool(b) => Some(*b),
                    Val::Null
                    | Val::Num(_)
                    | Val::Str(_)
                    | Val::List(_)
                    | Val::Obj(_)
                    | Val::Node(_)
                    | Val::Action(_)
                    | Val::Missing => None,
                })
                .collect();
            Some(FieldValue::List(bools))
        }
        Val::Null | Val::Obj(_) | Val::Node(_) | Val::Action(_) | Val::Missing => None,
    }
}

fn check_string(s: String, line: usize) -> Result<Val, ParseError> {
    if s.len() > MAX_STRING_BYTES {
        return err(line, "evaluated text is too long");
    }
    Ok(Val::Str(s))
}

fn apply_binary(op: BinOp, lhs: Val, rhs: Val, line: usize) -> Result<Val, ParseError> {
    match op {
        BinOp::Add => match (&lhs, &rhs) {
            (Val::Num(a), Val::Num(b)) => finite_num(a + b, line),
            (Val::Str(_), _) | (_, Val::Str(_)) => {
                let a = as_text(&lhs, line)?;
                let b = as_text(&rhs, line)?;
                if a.len().saturating_add(b.len()) > MAX_STRING_BYTES {
                    return err(line, "evaluated text is too long");
                }
                Ok(Val::Str(format!("{a}{b}")))
            }
            _ => err(line, format!("cannot add {} and {}", lhs.kind(), rhs.kind())),
        },
        BinOp::Sub => num_pair(&lhs, &rhs, "-", line).and_then(|(a, b)| finite_num(a - b, line)),
        BinOp::Mul => num_pair(&lhs, &rhs, "*", line).and_then(|(a, b)| finite_num(a * b, line)),
        BinOp::Div => {
            let (a, b) = num_pair(&lhs, &rhs, "/", line)?;
            if b == 0.0 {
                return err(line, "cannot divide by zero");
            }
            finite_num(a / b, line)
        }
        BinOp::Eq => Ok(Val::Bool(lhs == rhs)),
        BinOp::NotEq => Ok(Val::Bool(lhs != rhs)),
        BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq => compare_vals(op, &lhs, &rhs, line),
        BinOp::And | BinOp::Or => err(line, "unexpected logical operator"),
    }
}

fn num_pair(lhs: &Val, rhs: &Val, sym: &str, line: usize) -> Result<(f64, f64), ParseError> {
    match (lhs, rhs) {
        (Val::Num(a), Val::Num(b)) => Ok((*a, *b)),
        _ => err(line, format!("`{sym}` needs numbers, not {} and {}", lhs.kind(), rhs.kind())),
    }
}

fn finite_num(n: f64, line: usize) -> Result<Val, ParseError> {
    if n.is_finite() { Ok(Val::Num(n)) } else { err(line, "arithmetic overflow") }
}

fn compare_vals(op: BinOp, lhs: &Val, rhs: &Val, line: usize) -> Result<Val, ParseError> {
    let ord = match (lhs, rhs) {
        (Val::Num(a), Val::Num(b)) => a.partial_cmp(b),
        (Val::Str(a), Val::Str(b)) => Some(a.cmp(b)),
        _ => return err(line, format!("cannot compare {} and {}", lhs.kind(), rhs.kind())),
    };
    let Some(ord) = ord else {
        return Ok(Val::Bool(false));
    };
    let ok = match op {
        BinOp::Lt => ord.is_lt(),
        BinOp::LtEq => ord.is_le(),
        BinOp::Gt => ord.is_gt(),
        BinOp::GtEq => ord.is_ge(),
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Eq | BinOp::NotEq | BinOp::And | BinOp::Or => false,
    };
    Ok(Val::Bool(ok))
}

fn format_money(amount: f64, currency: &str) -> String {
    let neg = amount < 0.0;
    let abs = amount.abs();
    let raw = format!("{abs:.2}");
    let (whole, frac) = raw.split_once('.').unwrap_or((&raw, "00"));
    let mut grouped = String::with_capacity(whole.len() + whole.len() / 3);
    for (idx, ch) in whole.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let whole_grouped: String = grouped.chars().rev().collect();
    let sign = if neg { "-" } else { "" };
    match currency.trim().to_ascii_uppercase().as_str() {
        "USD" | "$" => format!("{sign}${whole_grouped}.{frac}"),
        "EUR" => format!("{sign}\u{20ac}{whole_grouped}.{frac}"),
        "GBP" => format!("{sign}\u{00a3}{whole_grouped}.{frac}"),
        code => format!("{sign}{whole_grouped}.{frac} {code}"),
    }
}

fn format_compact(n: f64) -> String {
    let neg = n < 0.0;
    let abs = n.abs();
    let sign = if neg { "-" } else { "" };
    let trim = |v: f64, suffix: &str| {
        let s = format!("{v:.1}");
        let s = s.strip_suffix(".0").unwrap_or(&s);
        format!("{sign}{s}{suffix}")
    };
    if abs >= 1_000_000_000.0 {
        trim(abs / 1_000_000_000.0, "B")
    } else if abs >= 1_000_000.0 {
        trim(abs / 1_000_000.0, "M")
    } else if abs >= 1_000.0 {
        trim(abs / 1_000.0, "k")
    } else {
        number(n)
    }
}

pub(crate) fn kind(v: &Option<Val>) -> &'static str {
    v.as_ref().map_or("nothing", Val::kind)
}

pub(crate) fn as_text(v: &Val, line: usize) -> Result<String, ParseError> {
    match v {
        Val::Str(s) => Ok(s.clone()),
        Val::Num(n) => Ok(number(*n)),
        Val::Bool(b) => Ok(b.to_string()),
        Val::Null => Ok(String::new()),
        Val::List(_) | Val::Obj(_) | Val::Node(_) | Val::Action(_) | Val::Missing => {
            err(line, format!("expected text, found {}", v.kind()))
        }
    }
}

pub(crate) fn field<'v>(fields: &'v [(String, Val)], names: &[&str]) -> Option<&'v Val> {
    names
        .iter()
        .find_map(|n| fields.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v))
}

pub(crate) struct Args {
    pub(crate) spec: &'static Spec,
    pub(crate) vals: Vec<Option<Val>>,
    pub(crate) line: usize,
}

impl Args {
    pub(crate) fn take(&mut self, name: &str) -> Option<Val> {
        let i = self.spec.params.iter().position(|p| p.name == name)?;
        self.vals[i].take()
    }
    pub(crate) fn text(&mut self, name: &str) -> Result<String, ParseError> {
        let line = self.line;
        match self.take(name) {
            Some(v) => as_text(&v, line).map_err(|_| ParseError {
                line,
                message: format!("`{name}` of {} must be text, not {}", self.spec.name, v.kind()),
            }),
            None => err(line, format!("{} needs `{name}`", self.spec.name)),
        }
    }
    pub(crate) fn text_opt(&mut self, name: &str) -> Result<Option<String>, ParseError> {
        match self.take(name) {
            None | Some(Val::Null) => Ok(None),
            Some(v) => as_text(&v, self.line).map(Some).map_err(|_| ParseError {
                line: self.line,
                message: format!("`{name}` of {} must be text, not {}", self.spec.name, v.kind()),
            }),
        }
    }
    pub(crate) fn num(&mut self, name: &str) -> Result<f64, ParseError> {
        match self.num_opt(name)? {
            Some(n) => Ok(n),
            None => err(self.line, format!("{} needs the number `{name}`", self.spec.name)),
        }
    }
    pub(crate) fn num_opt(&mut self, name: &str) -> Result<Option<f64>, ParseError> {
        match self.take(name) {
            None | Some(Val::Null) => Ok(None),
            Some(Val::Num(n)) => Ok(Some(n)),
            Some(v) => err(self.line, format!("`{name}` of {} must be a number, not {}", self.spec.name, v.kind())),
        }
    }
    pub(crate) fn bool_opt(&mut self, name: &str) -> Result<Option<bool>, ParseError> {
        match self.take(name) {
            None | Some(Val::Null) => Ok(None),
            Some(Val::Bool(b)) => Ok(Some(b)),
            Some(v) => err(self.line, format!("`{name}` of {} must be true or false, not {}", self.spec.name, v.kind())),
        }
    }
    pub(crate) fn gap(&mut self) -> Result<f32, ParseError> {
        Ok(self.num_opt("gap")?.unwrap_or(8.0).clamp(0.0, 48.0) as f32)
    }
    pub(crate) fn choice(&mut self, name: &str, allowed: &'static [&'static str]) -> Result<Option<&'static str>, ParseError> {
        match self.text_opt(name)? {
            None => Ok(None),
            Some(s) => match allowed.iter().find(|a| a.eq_ignore_ascii_case(s.trim())) {
                Some(a) => Ok(Some(*a)),
                None => err(self.line, format!("`{name}` of {} is one of {}, not \"{s}\"", self.spec.name, allowed.join(", "))),
            },
        }
    }
    pub(crate) fn tone(&mut self, allowed: &'static [&'static str], default: Tone) -> Result<Tone, ParseError> {
        Ok(parse_tone(self.choice("tone", allowed)?, default))
    }
    pub(crate) fn node(&mut self, name: &str) -> Result<Node, ParseError> {
        match self.take(name) {
            Some(Val::Node(n)) => Ok(*n),
            other => err(self.line, format!("`{name}` of {} must be a component, not {}", self.spec.name, kind(&other))),
        }
    }
    pub(crate) fn children(&mut self, name: &str) -> Result<Vec<Node>, ParseError> {
        let line = self.line;
        let list = match self.take(name) {
            Some(Val::List(l)) => l,
            Some(Val::Node(n)) => return Ok(vec![*n]),
            other => return err(line, format!("`{name}` of {} must be a list of components, not {}", self.spec.name, kind(&other))),
        };
        list.into_iter()
            .map(|v| {
                if let Val::Node(n) = v {
                    Ok(*n)
                } else {
                    err(line, format!("`{name}` of {} holds components only, found {}", self.spec.name, v.kind()))
                }
            })
            .collect()
    }
}

pub(crate) fn parse_tone(name: Option<&str>, default: Tone) -> Tone {
    match name.map(str::trim) {
        None => default,
        Some(s) if s.eq_ignore_ascii_case("base") => Tone::Base,
        Some(s) if s.eq_ignore_ascii_case("muted") => Tone::Muted,
        Some(s) if s.eq_ignore_ascii_case("faint") => Tone::Faint,
        Some(s) if s.eq_ignore_ascii_case("accent") || s.eq_ignore_ascii_case("info") => Tone::Accent,
        Some(s) if s.eq_ignore_ascii_case("success") => Tone::Success,
        Some(s) if s.eq_ignore_ascii_case("warning") => Tone::Warning,
        Some(s) if s.eq_ignore_ascii_case("danger") || s.eq_ignore_ascii_case("error") => Tone::Danger,
        Some(_) => Tone::Neutral,
    }
}
