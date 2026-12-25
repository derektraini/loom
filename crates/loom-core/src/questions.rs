//! A worker's `AskUserQuestion` input, read for the question card. The CLI sends
//! `{"questions":[{"question","header","options":[{"label","description"}],"multiSelect"}]}`
//! (captured from 2.1.326 in spike S7); anything missing reads as empty rather than failing.

use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Question {
    pub question: String,
    pub header: String,
    pub options: Vec<QOption>,
    pub multi: bool,
}

/// One answer: a short label and what picking it means. Also the shape of a loom-report's
/// decision-card options, where a worker may call the description "consequence".
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QOption {
    #[serde(default)]
    pub label: String,
    #[serde(default, alias = "consequence")]
    pub description: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive: bool,
}

/// The questions in an `AskUserQuestion` input's `questions` array. Questions with no text are dropped.
pub fn parse(questions: &Value) -> Vec<Question> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim().to_owned();
    questions
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .map(|q| Question {
            question: s(q, "question"),
            header: s(q, "header"),
            options: q
                .get("options")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .map(|o| QOption {
                    label: s(o, "label"),
                    description: s(o, "description"),
                    destructive: o.get("destructive").and_then(Value::as_bool).unwrap_or(false),
                })
                .filter(|o| !o.label.is_empty())
                .collect(),
            multi: q.get("multiSelect").and_then(Value::as_bool).unwrap_or(false),
        })
        .filter(|q| !q.question.is_empty())
        .collect()
}

/// The answer as the card shows it once answered: one line per question.
pub fn summary(answers: &[(String, String)]) -> String {
    match answers {
        [(_, a)] => a.clone(),
        many => many.iter().map(|(q, a)| if q.is_empty() { a.clone() } else { format!("{q} {a}") }).collect::<Vec<_>>().join("\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_captured_shape() {
        let q = parse(&json!([{"question": "Which colour do you prefer, red or blue?", "header": "Colour", "options": [{"label": "Red", "description": "Choose red"}, {"label": "Blue", "description": "Choose blue"}], "multiSelect": false}]));
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].header, "Colour");
        assert_eq!(q[0].options[1], QOption { label: "Blue".into(), description: "Choose blue".into(), destructive: false });
        assert!(!q[0].multi);
        let dq = parse(&json!([{"question": "Reset?", "options": [{"label": "Drop DB", "description": "Deletes all rows", "destructive": true}]}]));
        assert!(dq[0].options[0].destructive);
    }

    #[test]
    fn tolerates_missing_fields() {
        assert!(parse(&json!(null)).is_empty());
        let q = parse(&json!([{"question": " Why? ", "options": [{"label": ""}, {"description": "no label"}]}, {"header": "no text"}]));
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].question, "Why?");
        assert!(q[0].options.is_empty());
    }

    #[test]
    fn summaries() {
        assert_eq!(summary(&[("Q?".into(), "Blue".into())]), "Blue");
        assert_eq!(summary(&[("A?".into(), "1".into()), ("B?".into(), "2".into())]), "A? 1\nB? 2");
    }
}
