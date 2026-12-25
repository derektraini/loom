//! Pure card-scoped form state, bounded pattern validation, and message formatting for Phase 2
//! generative UI forms (zero external dependencies, zero ReDoS).

use std::collections::HashMap;

use crate::Node;

/// Typed value held by a card-scoped `$var` binding.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldValue {
    Text(String),
    Bool(bool),
    Num(f64),
    List(Vec<bool>),
}

impl FieldValue {
    /// Human-readable representation used for submit messages and `$var` template interpolation.
    pub fn display_text(&self, checklist_labels: Option<&[String]>) -> String {
        match self {
            FieldValue::Text(s) => s.trim().to_owned(),
            FieldValue::Bool(b) => if *b { "yes" } else { "no" }.to_owned(),
            FieldValue::Num(n) => crate::number(*n),
            FieldValue::List(bits) => {
                if let Some(labels) = checklist_labels {
                    let chosen: Vec<&str> = labels
                        .iter()
                        .zip(bits.iter())
                        .filter_map(|(l, &on)| on.then_some(l.as_str()))
                        .collect();
                    if chosen.is_empty() { "(none)".to_owned() } else { chosen.join(", ") }
                } else {
                    let done = bits.iter().filter(|&&b| b).count();
                    format!("{done}/{}", bits.len())
                }
            }
        }
    }
}

/// Allowed single-line `Input` kinds (`"password"` is explicitly rejected at parse time).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputKind {
    #[default]
    Text,
    Number,
    Email,
    Url,
}

/// Declarative validation rules checked locally on submit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldRule {
    pub required: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub min_len: Option<usize>,
    pub max_len: Option<usize>,
    pub pattern: Option<String>,
}

/// Metadata extracted for every interactive form control in a document (in reading order).
#[derive(Clone, Debug)]
pub struct FormControlMeta {
    pub bind: String,
    pub label: String,
    pub default: FieldValue,
    pub rule: FieldRule,
    pub kind: Option<InputKind>,
    pub checklist_labels: Option<Vec<String>>,
}

/// Convert a control label into a fallback slug binding key when `bind:` is omitted.
pub fn slug_bind(label: &str, index: usize) -> String {
    let mut out = String::new();
    let mut prev_sep = true;
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_end_matches('_');
    if trimmed.is_empty() {
        format!("field_{index}")
    } else {
        trimmed.to_owned()
    }
}

fn control_meta(
    bind: &str,
    label: &str,
    default: FieldValue,
    rule: FieldRule,
    kind: Option<InputKind>,
) -> FormControlMeta {
    FormControlMeta {
        bind: bind.to_owned(),
        label: label.to_owned(),
        default,
        rule,
        kind,
        checklist_labels: None,
    }
}

/// Convert a Node into `FormControlMeta` if it is an interactive form control.
#[expect(clippy::wildcard_enum_match_arm, reason = "non-form components produce no form control metadata")]
fn push_control(n: &Node) -> Option<FormControlMeta> {
    match n {
        Node::Input { label, bind, value, kind, rule, .. } => {
            Some(control_meta(bind, label, FieldValue::Text(value.clone()), rule.clone(), Some(*kind)))
        }
        Node::TextArea { label, bind, value, rule, .. } => {
            Some(control_meta(bind, label, FieldValue::Text(value.clone()), rule.clone(), Some(InputKind::Text)))
        }
        Node::Select { label, bind, value, required, .. } | Node::Radio { label, bind, value, required, .. } => {
            let rule = FieldRule { required: *required, ..FieldRule::default() };
            Some(control_meta(bind, label, FieldValue::Text(value.clone()), rule, None))
        }
        Node::Segmented { label, bind, value, .. } => {
            Some(control_meta(bind, label, FieldValue::Text(value.clone()), FieldRule::default(), None))
        }
        Node::Toggle { label, bind, value, .. } | Node::Checkbox { label, bind, value, .. } => {
            Some(control_meta(bind, label, FieldValue::Bool(*value), FieldRule::default(), None))
        }
        Node::Stepper { label, bind, value, min, max, .. } | Node::Slider { label, bind, value, min, max, .. } => {
            let rule = FieldRule { min: Some(*min), max: Some(*max), ..FieldRule::default() };
            Some(control_meta(bind, label, FieldValue::Num(*value), rule, None))
        }
        Node::Checklist { items, bind: Some(bind) } => Some(FormControlMeta {
            checklist_labels: Some(items.iter().map(|(l, _)| l.clone()).collect()),
            ..control_meta(bind, bind, FieldValue::List(items.iter().map(|(_, c)| *c).collect()), FieldRule::default(), None)
        }),
        _ => None,
    }
}

/// Collect every form control inside a node tree in reading order for validation and submission.
pub fn collect_controls(root: &Node) -> Vec<FormControlMeta> {
    fn walk(n: &Node, out: &mut Vec<FormControlMeta>) {
        if let Some(ctl) = push_control(n) {
            out.push(ctl);
            return;
        }
        if let Node::Card { children, .. }
        | Node::Stack { children, .. }
        | Node::Row { children, .. }
        | Node::Form { children, .. } = n
        {
            for c in children {
                walk(c, out);
            }
        } else if let Node::Tabs { items } = n {
            for t in items {
                walk(&t.content, out);
            }
        } else if let Node::Disclosure { content, .. } = n {
            walk(content, out);
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

fn validate_text_kind(trimmed: &str, rule: &FieldRule, kind: InputKind) -> Option<String> {
    match kind {
        InputKind::Text => None,
        InputKind::Number => match trimmed.parse::<f64>() {
            Ok(n) if n.is_finite() => {
                if let Some(lo) = rule.min
                    && n < lo
                {
                    return Some(format!("Must be at least {}", crate::number(lo)));
                }
                if let Some(hi) = rule.max
                    && n > hi
                {
                    return Some(format!("Must be at most {}", crate::number(hi)));
                }
                None
            }
            _ => Some("Must be a number".to_owned()),
        },
        InputKind::Email => {
            let valid = trimmed.split_once('@').is_some_and(|(u, d)| {
                !u.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && !trimmed.contains(char::is_whitespace)
            });
            if !valid {
                Some("Enter a valid email".to_owned())
            } else {
                None
            }
        }
        InputKind::Url => {
            if crate::web_url(trimmed).is_none() {
                Some("Enter an http:// or https:// URL".to_owned())
            } else {
                None
            }
        }
    }
}

/// Validate one field value against its declarative rule and input kind.
pub fn validate_field(value: &FieldValue, rule: &FieldRule, kind: Option<InputKind>) -> Option<String> {
    match value {
        FieldValue::Text(s) => {
            let trimmed = s.trim();
            if rule.required && trimmed.is_empty() {
                return Some("Required".to_owned());
            }
            if trimmed.is_empty() {
                return None;
            }
            let len = trimmed.chars().count();
            if let Some(min_l) = rule.min_len
                && len < min_l
            {
                return Some(format!("At least {min_l} characters"));
            }
            if let Some(max_l) = rule.max_len
                && len > max_l
            {
                return Some(format!("At most {max_l} characters"));
            }
            if let Some(k) = kind
                && let Some(err) = validate_text_kind(trimmed, rule, k)
            {
                return Some(err);
            }
            if let Some(pat) = &rule.pattern
                && !pattern_matches(pat, trimmed)
            {
                return Some("Does not match expected format".to_owned());
            }
            None
        }
        FieldValue::Num(n) => {
            if !n.is_finite() {
                return Some("Must be a number".to_owned());
            }
            if let Some(lo) = rule.min
                && *n < lo
            {
                return Some(format!("Must be at least {}", crate::number(lo)));
            }
            if let Some(hi) = rule.max
                && *n > hi
            {
                return Some(format!("Must be at most {}", crate::number(hi)));
            }
            None
        }
        FieldValue::Bool(_) | FieldValue::List(_) => None,
    }
}

/// Validation result for a form: errors keyed by binding name and resolved `(bind, label, value)` tuples.
#[derive(Clone, Debug, Default)]
pub struct FormValidation {
    pub errors: HashMap<String, String>,
    pub fields: Vec<(String, String, String)>,
}

/// Validate all controls in `controls` against current `values` (falling back to control defaults).
pub fn validate_form(
    controls: &[FormControlMeta],
    values: &HashMap<String, FieldValue>,
) -> FormValidation {
    let mut errors = HashMap::new();
    let mut fields = Vec::with_capacity(controls.len());
    for ctl in controls {
        let val = values.get(&ctl.bind).unwrap_or(&ctl.default);
        if let Some(err) = validate_field(val, &ctl.rule, ctl.kind) {
            errors.insert(ctl.bind.clone(), err);
        }
        let shown = val.display_text(ctl.checklist_labels.as_deref());
        fields.push((ctl.bind.clone(), ctl.label.clone(), shown));
    }
    FormValidation { errors, fields }
}

/// Format the outgoing `@ToAssistant` message when a form is submitted.
/// If `template` contains `$bind` tokens, substitutes them directly; otherwise appends `Label: value`
/// lines after the optional header (`template` or `title`).
pub fn format_submit_message(
    template: Option<&str>,
    title: Option<&str>,
    fields: &[(String, String, String)],
) -> String {
    if let Some(tmpl) = template {
        let has_placeholder = fields.iter().any(|(bind, _, _)| tmpl.contains(&format!("${bind}")));
        if has_placeholder {
            let mut out = tmpl.to_owned();
            // Replace longest variable names first so `$env_name` replaces before `$env`.
            let mut ordered: Vec<&(String, String, String)> = fields.iter().collect();
            ordered.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
            for (bind, _, val) in ordered {
                out = out.replace(&format!("${bind}"), val);
            }
            return out;
        }
    }
    let mut out = String::new();
    if let Some(head) = template.or(title)
        && !head.trim().is_empty()
    {
        out.push_str(head.trim());
    }
    for (_, label, val) in fields {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("- {label}: {val}"));
    }
    if out.is_empty() {
        "Submitted form".to_owned()
    } else {
        out
    }
}

// ---- bounded, zero-dependency pattern matcher (no ReDoS) ----------------------------------------

#[derive(Clone, Debug)]
enum Atom {
    Any,
    Lit(char),
    Digit,
    Word,
    Space,
    Class { negated: bool, ranges: Vec<(char, char)> },
}

#[derive(Clone, Copy, Debug)]
enum Quant {
    One,
    Opt,
    Star,
    Plus,
}

fn atom_matches(atom: &Atom, c: char) -> bool {
    match atom {
        Atom::Any => true,
        Atom::Lit(x) => *x == c,
        Atom::Digit => c.is_ascii_digit(),
        Atom::Word => c.is_ascii_alphanumeric() || c == '_',
        Atom::Space => c.is_whitespace(),
        Atom::Class { negated, ranges } => {
            let hit = ranges.iter().any(|&(a, b)| c >= a && c <= b);
            if *negated { !hit } else { hit }
        }
    }
}

fn parse_char_class(src: &[char], i: &mut usize) -> Atom {
    *i += 1;
    let negated = src.get(*i) == Some(&'^');
    if negated {
        *i += 1;
    }
    let mut ranges = Vec::new();
    while *i < src.len() && src[*i] != ']' {
        let start = src[*i];
        if *i + 2 < src.len() && src[*i + 1] == '-' && src[*i + 2] != ']' {
            ranges.push((start, src[*i + 2]));
            *i += 3;
        } else {
            ranges.push((start, start));
            *i += 1;
        }
    }
    if *i < src.len() && src[*i] == ']' {
        *i += 1;
    }
    Atom::Class { negated, ranges }
}

fn parse_branch(src: &[char]) -> Vec<(Atom, Quant)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < src.len() {
        let atom = match src[i] {
            '.' => {
                i += 1;
                Atom::Any
            }
            '\\' if i + 1 < src.len() => {
                let c = src[i + 1];
                i += 2;
                match c {
                    'd' => Atom::Digit,
                    'w' => Atom::Word,
                    's' => Atom::Space,
                    other => Atom::Lit(other),
                }
            }
            '[' => parse_char_class(src, &mut i),
            c => {
                i += 1;
                Atom::Lit(c)
            }
        };
        let quant = match src.get(i) {
            Some(&'?') => {
                i += 1;
                Quant::Opt
            }
            Some(&'*') => {
                i += 1;
                Quant::Star
            }
            Some(&'+') => {
                i += 1;
                Quant::Plus
            }
            _ => Quant::One,
        };
        out.push((atom, quant));
    }
    out
}

fn match_tokens(tokens: &[(Atom, Quant)], text: &[char], anchor_end: bool) -> bool {
    // Thompson-style NFA simulation over token positions: strictly O(|tokens| * |text|), zero ReDoS.
    let n = tokens.len();
    let add_eps = |mut states: Vec<bool>| -> Vec<bool> {
        let mut changed = true;
        while changed {
            changed = false;
            for i in 0..n {
                if states[i] && matches!(tokens[i].1, Quant::Opt | Quant::Star) && !states[i + 1] {
                    states[i + 1] = true;
                    changed = true;
                }
            }
        }
        states
    };
    let mut cur = vec![false; n + 1];
    cur[0] = true;
    cur = add_eps(cur);
    if !anchor_end && cur[n] {
        return true;
    }
    for &ch in text {
        let mut next = vec![false; n + 1];
        for i in 0..n {
            if cur[i] && atom_matches(&tokens[i].0, ch) {
                match tokens[i].1 {
                    Quant::One | Quant::Opt => next[i + 1] = true,
                    Quant::Star | Quant::Plus => {
                        next[i] = true;
                        next[i + 1] = true;
                    }
                }
            }
        }
        cur = add_eps(next);
        if !anchor_end && cur[n] {
            return true;
        }
    }
    cur[n]
}

/// Validate that a regex-subset `pattern` only uses constructs supported by [`pattern_matches`].
pub fn validate_pattern(pattern: &str) -> Result<(), String> {
    if pattern.is_empty() {
        return Err("pattern must not be empty".to_string());
    }
    if pattern.len() > 256 {
        return Err("pattern is over 256 bytes".to_string());
    }
    let mut in_class = false;
    let mut escaped = false;
    for c in pattern.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if in_class {
            if c == ']' {
                in_class = false;
            }
            continue;
        }
        match c {
            '[' => in_class = true,
            '(' | ')' | '{' | '}' => {
                return Err(format!(
                    "pattern uses unsupported construct `{c}` (supported: ^ $ | . * + ? [...] \\d \\w \\s)"
                ));
            }
            _ => {}
        }
    }
    if in_class {
        return Err("pattern has an unclosed `[` character class".to_string());
    }
    Ok(())
}

/// Safe linear-time regex-subset validation matcher supporting `^`, `$`, `|`, `.`, `*`, `+`, `?`,
/// `[a-z0-9_-]`, `[^...]`, `\d`, `\w`, `\s`.
pub fn pattern_matches(pattern: &str, text: &str) -> bool {
    if pattern.len() > 256 || text.chars().count() > crate::MAX_MESSAGE {
        return false;
    }
    let text_chars: Vec<char> = text.chars().collect();
    for alt in pattern.split('|') {
        let anchor_start = alt.starts_with('^');
        let anchor_end = alt.ends_with('$');
        let body = alt.strip_prefix('^').unwrap_or(alt);
        let body = body.strip_suffix('$').unwrap_or(body);
        let body_chars: Vec<char> = body.chars().collect();
        let tokens = parse_branch(&body_chars);
        if anchor_start {
            if match_tokens(&tokens, &text_chars, anchor_end) {
                return true;
            }
        } else {
            for start in 0..=text_chars.len() {
                if match_tokens(&tokens, &text_chars[start..], anchor_end) {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_matcher_handles_semver_slug_and_redos_shape_in_linear_time() {
        assert!(pattern_matches(r"^\d+\.\d+\.\d+$", "2.4.1"));
        assert!(!pattern_matches(r"^\d+\.\d+\.\d+$", "2.4"));
        assert!(pattern_matches(r"^[a-z0-9-]+$", "checkout-v2"));
        assert!(!pattern_matches(r"^[a-z0-9-]+$", "Checkout V2"));
        assert!(pattern_matches(r"^dev|staging|prod$", "staging"));
        // Evil backtracking pattern runs in microseconds with Thompson NFA.
        assert!(!pattern_matches(r"^a+a+a+a+b$", &"a".repeat(80)));
    }

    #[test]
    fn validation_and_submit_template_interpolation() {
        let rule = FieldRule { required: true, min_len: Some(3), pattern: Some(r"^[a-z-]+$".into()), ..FieldRule::default() };
        assert_eq!(validate_field(&FieldValue::Text("  ".into()), &rule, Some(InputKind::Text)), Some("Required".into()));
        assert_eq!(validate_field(&FieldValue::Text("ab".into()), &rule, Some(InputKind::Text)), Some("At least 3 characters".into()));
        assert!(validate_field(&FieldValue::Text("123".into()), &rule, Some(InputKind::Text)).is_some());
        assert_eq!(validate_field(&FieldValue::Text("canary".into()), &rule, Some(InputKind::Text)), None);

        let email_rule = FieldRule { required: true, ..FieldRule::default() };
        assert!(validate_field(&FieldValue::Text("not-an-email".into()), &email_rule, Some(InputKind::Email)).is_some());
        assert_eq!(validate_field(&FieldValue::Text("ana@example.com".into()), &email_rule, Some(InputKind::Email)), None);

        let msg = format_submit_message(
            Some("Deploy $env with $replicas replicas (dry=$dry_run)"),
            None,
            &[
                ("env".into(), "Env".into(), "prod".into()),
                ("replicas".into(), "Replicas".into(), "4".into()),
                ("dry_run".into(), "Dry run".into(), "no".into()),
            ],
        );
        assert_eq!(msg, "Deploy prod with 4 replicas (dry=no)");
    }

    #[test]
    fn validate_pattern_accepts_supported_and_rejects_unsupported() {
        assert_eq!(validate_pattern(r"^\d+\.\d+\.\d+$"), Ok(()));
        assert_eq!(validate_pattern(r"^[a-z0-9-]+$"), Ok(()));
        assert_eq!(validate_pattern(r"^dev|staging|prod$"), Ok(()));

        assert!(validate_pattern(r"^\d{3}-\d{4}$").unwrap_err().contains("unsupported construct `{`"));
        assert!(validate_pattern(r"^(a|b)+$").unwrap_err().contains("unsupported construct `(`"));
        assert!(validate_pattern(r"^[a-z").unwrap_err().contains("unclosed `[`"));
        assert!(validate_pattern("").unwrap_err().contains("empty"));
        assert!(validate_pattern(&"a".repeat(257)).unwrap_err().contains("256 bytes"));
    }
}
