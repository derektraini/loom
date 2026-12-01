//! Scripted app-server peer for the hub's Codex worktree and resume regression test.
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const THREAD: &str = "01928210-0000-7000-8000-000000000001";
const APPROVAL: i64 = 784;

fn emit(message: Value) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{message}").unwrap();
    stdout.flush().unwrap();
}

fn notify(method: &str, params: Value) {
    emit(json!({"method": method, "params": params}));
}

fn turn(id: &str, status: &str) -> Value {
    json!({"id": id, "status": status, "items": [], "error": null})
}

fn finish(id: &str, summary: &str) {
    let report = json!({"status": "done", "summary": summary});
    let text = format!("```loom-report\n{report}\n```");
    let item = json!({"type": "agentMessage", "id": "message-1", "text": text});
    let scope = json!({"threadId": THREAD, "turnId": id, "item": item});
    notify(
        "item/started",
        json!({"threadId": THREAD, "turnId": id, "item": {"type":"agentMessage","id":"message-1","text":""}}),
    );
    notify(
        "item/agentMessage/delta",
        json!({"threadId": THREAD, "turnId": id, "itemId":"message-1", "delta": text}),
    );
    notify("item/completed", scope);
    notify("turn/completed", json!({"threadId": THREAD, "turn": turn(id, "completed")}));
}

pub fn run() {
    let mut cwd = PathBuf::new();
    let mut resumed = false;
    let mut approval_pending = false;
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let request: Value = serde_json::from_str(&line).unwrap();
        let params = &request["params"];
        let id = &request["id"];
        let reply = |result: Value| emit(json!({"id": id, "result": result}));
        match request["method"].as_str() {
            Some("initialize") => reply(json!({"userAgent":"codex-cli/fake"})),
            Some("initialized") => {}
            Some("account/read") => reply(
                json!({"account":{"type":"chatgpt","email":"test@example.invalid","planType":"plus"},"requiresOpenaiAuth":true}),
            ),
            Some("thread/start" | "thread/resume") => {
                resumed = request["method"] == "thread/resume";
                if resumed {
                    assert_eq!(params["threadId"], THREAD, "resume requires the native ID");
                }
                cwd = params["cwd"]
                    .as_str()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| std::env::current_dir().unwrap());
                assert_eq!(params["sandbox"], "workspace-write");
                assert_eq!(params["approvalPolicy"], "untrusted");
                let thread = json!({"id": THREAD,"cwd": cwd,"turns": []});
                reply(json!({"thread": thread,"model":"gpt-test"}));
                notify("thread/started", json!({"thread":thread}));
            }
            Some("turn/start") => {
                assert_eq!(params["threadId"], THREAD);
                let policy = &params["sandboxPolicy"];
                assert_eq!(policy["type"], "workspaceWrite");
                assert_eq!(policy["networkAccess"], false);
                let roots = policy["writableRoots"].as_array().unwrap();
                assert!(roots.iter().any(|p| p.as_str() == cwd.to_str()));
                let turn_id = if resumed { "turn-2" } else { "turn-1" };
                reply(json!({"turn":turn(turn_id, "inProgress")}));
                notify("turn/started", json!({"threadId":THREAD,"turn":turn(turn_id, "inProgress")}));
                if resumed {
                    finish(turn_id, "Resumed the same Codex session");
                } else {
                    approval_pending = true;
                    emit(
                        json!({"method":"item/commandExecution/requestApproval","id":APPROVAL,"params":{
                        "threadId": THREAD,"turnId":turn_id,"itemId":"command-1","reason":"Write the test file",
                        "command":"touch codex-work.txt","cwd":cwd,"commandActions":[]}}),
                    );
                }
            }
            None if *id == APPROVAL && approval_pending => {
                approval_pending = false;
                match request["result"]["decision"].as_str() {
                    Some("accept" | "acceptForSession") => {
                        std::fs::write(cwd.join("codex-work.txt"), "from Codex\n").unwrap();
                        finish("turn-1", "Created the Codex worktree file");
                    }
                    Some("decline") => finish("turn-1", "Left the worktree untouched"),
                    answer => panic!("unexpected approval reply: {answer:?}"),
                }
            }
            Some("turn/steer") if approval_pending => {
                assert_eq!(params["expectedTurnId"], "turn-1");
                reply(json!({"turnId":"turn-1"}));
            }
            Some("turn/interrupt") => {
                assert_eq!(params["turnId"], "turn-1");
                approval_pending = false;
                reply(json!({}));
                notify(
                    "turn/completed",
                    json!({"threadId":THREAD, "turn":turn("turn-1", "interrupted") }),
                );
            }
            Some(method) if !id.is_null() => {
                emit(json!({"id":id,"error":{"code":-32601,"message":format!("fakeagent: unsupported method {method}")}}))
            }
            _ => {}
        }
    }
}
