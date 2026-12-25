//! A thread's own task list, read from the agent's task tools, for "3 of 6 · Running the tests".
//!
//! Loom's bundled pi worker extension registers `TodoWrite {todos: [{content, activeForm,
//! status}]}`, the whole list each time, so one call changes any step.
//! Pure: the hub folds tool calls in and saves the result on the thread.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
}

impl StepStatus {
    fn parse(s: &str) -> Option<StepStatus> {
        match s {
            "pending" => Some(StepStatus::Pending),
            "in_progress" => Some(StepStatus::InProgress),
            "completed" => Some(StepStatus::Completed),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    /// What the step gets done ("Run the tests").
    pub content: String,
    /// The same, as it reads while it runs ("Running the tests").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active: String,
    #[serde(default)]
    pub status: StepStatus,
}

impl Step {
    /// The words for the step: its running form while it runs, else what it gets done.
    pub fn label(&self) -> &str {
        if self.status == StepStatus::InProgress && !self.active.trim().is_empty() { &self.active } else { &self.content }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskList {
    pub steps: Vec<Step>,
    /// Unix seconds the list last changed.
    #[serde(default)]
    pub written_at: i64,
}

/// What a row shows: "3 of 6", and the running step when the list was written in this turn.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Glance {
    pub done: usize,
    pub total: usize,
    /// The running step's words, only when the list was written in the turn now running (a step
    /// an earlier turn left open says what the thread did hours ago).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
}

impl Glance {
    /// "3 of 6".
    pub fn count(&self) -> String {
        format!("{} of {}", self.done, self.total)
    }
}

/// Whether a tool call is one of the task-list tools (it changes the list, never the action line).
pub fn is_list_tool(name: &str) -> bool {
    name == "TodoWrite"
}

/// The lines in a pi thread's brief that ask for a task list (Loom's bundled worker extension
/// registers TodoWrite directly, so no ToolSearch is needed) and for checks that finish in the turn.
pub const PI_BRIEF: &str = "Task list: when the work has three or more steps, keep a task list with `TodoWrite` (it drives the board and the user follows your work by it). Each call sends the whole list: give every step a short `content` and `activeForm` (\"Running the tests\"), mark a step `in_progress` when you start it, and mark every step `completed` when done.\n\
Checks: nothing wakes you when a background command ends, so ending your turn abandons it. Stay in the turn until every check you started has finished. When a check outlasts the time limit of one command, run it in the background with its output in a file, then wait for it with repeated short commands. Commit and report only after you read its result. Do not pipe a check into `tail`, `head` or `grep`, because the pipe hides its exit code: write the output to a file, print `$?`, then read the file.\n";

impl TaskList {
    /// Fold one tool call in. True when the list changed.
    pub fn apply(&mut self, name: &str, input: &Value, now: i64) -> bool {
        let Some(todos) = input.get("todos").and_then(Value::as_array).filter(|_| name == "TodoWrite") else { return false };
        let before = self.steps.clone();
        self.steps = todos
            .iter()
            .filter_map(|t| {
                let content = t.get("content").and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty())?;
                let status = StepStatus::parse(t.get("status").and_then(Value::as_str).unwrap_or(""))?;
                Some((content, t.get("activeForm").and_then(Value::as_str).unwrap_or("").trim(), status))
            })
            .enumerate()
            .map(|(i, (content, active, status))| Step { id: (i + 1).to_string(), content: content.to_owned(), active: active.to_owned(), status })
            .collect();
        let changed = self.steps != before;
        if changed {
            self.written_at = now;
        }
        changed
    }

    /// (done, total).
    pub fn progress(&self) -> (usize, usize) {
        (self.steps.iter().filter(|s| s.status == StepStatus::Completed).count(), self.steps.len())
    }

    /// The row's glance, or None for an empty list ("0 of 0" reads as broken). `turn_started` is
    /// the running turn's start, or None between turns.
    pub fn glance(&self, turn_started: Option<i64>) -> Option<Glance> {
        let (done, total) = self.progress();
        if total == 0 {
            return None;
        }
        let step = turn_started.and_then(|t| self.running(t)).map(str::to_owned);
        Some(Glance { done, total, step })
    }

    /// The running step's words, when the list was written in the turn that started at
    /// `turn_started` (a step an earlier turn left open is not what the work is doing now).
    pub fn running(&self, turn_started: i64) -> Option<&str> {
        if self.written_at < turn_started {
            return None;
        }
        self.steps.iter().find(|s| s.status == StepStatus::InProgress).map(Step::label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(l: &mut TaskList, steps: &[(&str, &str, &str)], now: i64) -> bool {
        let todos: Vec<Value> = steps.iter().map(|(c, a, s)| json!({"content": c, "activeForm": a, "status": s})).collect();
        l.apply("TodoWrite", &json!({"todos": todos}), now)
    }

    #[test]
    fn a_step_shows_only_while_its_turn_runs() {
        let mut l = TaskList::default();
        assert!(write(&mut l, &[("Run the tests", "Running the tests", "in_progress")], 100));
        assert_eq!(l.glance(Some(90)).unwrap().step.as_deref(), Some("Running the tests"));
        assert_eq!(l.glance(Some(200)).unwrap().step, None, "a step an earlier turn left open is not news");
        assert_eq!(l.glance(None).unwrap().step, None);
        assert_eq!(l.glance(Some(200)).unwrap().count(), "0 of 1", "the count stays");
        // The activity rail's label reads the same step, by the same rule.
        assert_eq!((l.running(90), l.running(100), l.running(200)), (Some("Running the tests"), Some("Running the tests"), None));
        // Without an active form the step reads as written.
        assert!(write(&mut l, &[("Ship it", "", "in_progress"), ("Tell the user", "", "pending")], 300));
        assert_eq!(l.steps.iter().map(Step::label).collect::<Vec<_>>(), ["Ship it", "Tell the user"]);
        assert_eq!(l.running(300), Some("Ship it"));
        assert!(write(&mut l, &[("Ship it", "", "completed"), ("Tell the user", "", "pending")], 301));
        assert_eq!(l.running(300), None, "no step running, no step label");
        assert_eq!(TaskList::default().glance(Some(0)), None, "no list, no count");
    }

    #[test]
    fn todowrite_replaces_the_list() {
        let mut l = TaskList::default();
        write(&mut l, &[("old", "", "pending")], 1);
        write(&mut l, &[("Read the code", "Reading the code", "completed"), ("Fix it", "Fixing it", "in_progress"), ("", "", "pending"), ("Odd", "", "maybe"), ("Test it", "", "pending")], 2);
        let g = l.glance(Some(1)).unwrap();
        assert_eq!((g.done, g.total, g.step.as_deref()), (1, 3, Some("Fixing it")));
        assert!(!write(&mut l, &[("Read the code", "Reading the code", "completed"), ("Fix it", "Fixing it", "in_progress"), ("Test it", "", "pending")], 3), "the same list changes nothing");
        assert_eq!(l.written_at, 2);
        assert!(!l.apply("Bash", &json!({"todos": []}), 4), "another tool changes nothing");
        assert!(is_list_tool("TodoWrite") && !is_list_tool("Bash"));
    }

    #[test]
    fn an_old_saved_list_still_loads() {
        let l: TaskList = serde_json::from_value(json!({"steps": [{"id": "1", "content": "A"}], "next_id": 4})).unwrap();
        assert_eq!(l.steps[0].status, StepStatus::Pending);
    }
}
