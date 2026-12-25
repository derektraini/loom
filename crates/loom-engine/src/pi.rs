//! `pi` adapter (pi-coding-agent 1.7.0, verified live on 2026-11-29; see docs/pi-protocol.md).
//!
//! Threads are long-lived `pi --mode rpc` processes speaking JSONL commands and events. The
//! coordinator is a `pi --mode json --no-session` one-shot. Loom loads a bundled worker extension
//! (`loom-worker.mjs`) via `--extension` that:
//! - intercepts every tool call via `pi.on("tool_call")` and bridges permission + scope checks over
//!   pi's RPC `extension_ui_request` / `extension_ui_response` channel;
//! - first runs the project's opt-in `pre_tool` policy script (`LOOM_PRE_TOOL`), if one is set,
//!   which can only block a call, never allow one past the gate;
//! - registers `AskUserQuestion` over the same channel;
//! - registers a non-deferred `TodoWrite` step-list tool: each call sends the whole list, so a
//!   step change costs one tool call and the extension keeps no state.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::event::{AgentEvent, Block, Decision, Delivery, Effort, EndReason, Sent, SessionStart, TurnUsage, DENIED};
use crate::proc::{self, LineHandler, Proc, SpawnSpec, Spawned};
use crate::resolve::{self, Resolved};
use crate::{Cancel, EventSink, Oneshot, Probe, Provider, Session, SessionSpec, TurnEnd};

pub const BIN_ENV: &str = "LOOM_PI_BIN";
/// The tool Loom's coordinator extension registers for structured one-shot responses; never
/// surfaced as a visible tool call.
pub const STRUCTURED_TOOL: &str = "loom_respond";
/// Env var pointing `loom-coordinator.mjs` at the JSON Schema file for one `oneshot` call.
pub const SCHEMA_FILE_ENV: &str = "LOOM_RESPONSE_SCHEMA_FILE";
/// Optional cap on read-only tool-use turns for one `oneshot` call (enforced by `loom-coordinator.mjs`).
pub const MAX_TOOL_TURNS_ENV: &str = "LOOM_ONESHOT_MAX_TOOL_TURNS";
/// Optional OS-path-list of extra read-only root directories permitted for one-shot lookups.
pub const ALLOWED_READ_ROOTS_ENV: &str = "LOOM_ALLOWED_READ_ROOTS";
const STATE_ID: &str = "loom-state";
const LEVELS_ID: &str = "loom-levels";
const STATS_ID: &str = "loom-stats";
/// Fire-and-forget `setStatus` key emitted by `loom-worker.mjs` when an HTTP 429 carries a
/// `retry-after` header.
pub const RETRY_AFTER_STATUS: &str = "__loom_retry_after__";
/// pi's provider id for the Claude aliases Loom's settings use.
const DEFAULT_PROVIDER: &str = "anthropic";
const EXTENDED_THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Clone, Debug)]
pub struct Pi {
    bin: Option<Resolved>,
}

impl Pi {
    /// `LOOM_PI_BIN` → config → PATH → login-shell PATH → common prefixes.
    pub fn resolve() -> Self {
        Self::resolve_with_config(None)
    }

    pub fn resolve_with_config(config_bin: Option<&Path>) -> Self {
        Self::from_resolved(resolve::resolve_bin("pi", BIN_ENV, config_bin))
    }

    /// Use an already-resolved binary.
    pub fn from_resolved(bin: Option<Resolved>) -> Self {
        Pi { bin }
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self::from_resolved(Some(Resolved { path: path.into(), source: "config".into() }))
    }

    pub fn bin(&self) -> Option<&Resolved> {
        self.bin.as_ref()
    }

    fn bin_path(&self) -> anyhow::Result<PathBuf> {
        match &self.bin {
            Some(r) => Ok(r.path.clone()),
            None => anyhow::bail!("pi CLI not found (set {BIN_ENV} or install @earendil-works/pi-coding-agent)"),
        }
    }
}

/// Loom's model names are claude aliases; pi wants `provider/id`. Anything with a `/` passes
/// through, an empty name lets pi use its own default.
pub fn model_arg_for_provider(model: &str, provider: &str) -> Option<String> {
    let m = model.trim();
    Some(match m {
        "" => return None,
        "opus" => format!("{provider}/claude-opus-5-5"),
        "sonnet" => format!("{provider}/claude-sonnet-5-5"),
        "haiku" => format!("{provider}/claude-haiku-5-5"),
        "fable" => format!("{provider}/claude-fable-5-2"),
        other => match other.strip_prefix("anthropic/") {
            Some(id) if provider != "anthropic" => format!("{provider}/{id}"),
            _ => other.to_owned(),
        },
    })
}

/// The one place that decides which of pi's models Loom offers: Anthropic (Claude) and Gemini
/// only, by bare id. Namespaced ids such as Bedrock's `anthropic.claude-x` are not offered.
pub fn is_wanted_model(id: &str) -> bool {
    id.starts_with("claude-") || id.starts_with("gemini-")
}

/// Exact port of Pi's `getSupportedThinkingLevels(model)` (`@earendil-works/pi-ai/dist/models.js`).
pub fn supported_thinking_levels(model: &Value) -> Vec<String> {
    if model["reasoning"].as_bool() != Some(true) {
        return vec!["off".to_owned()];
    }
    let map = model.get("thinkingLevelMap").and_then(Value::as_object);
    EXTENDED_THINKING_LEVELS
        .iter()
        .filter(|&&level| {
            let mapped = map.and_then(|m| m.get(level));
            if mapped.is_some_and(Value::is_null) {
                return false;
            }
            if matches!(level, "xhigh" | "max") {
                return mapped.is_some();
            }
            true
        })
        .map(|&s| s.to_owned())
        .collect()
}

/// The models in `pi --list-models` output (a header line, then `<provider> <model> <ctx> <max>
/// <thinking> <images>` rows), as `provider/id`, in pi's order, keeping only [`is_wanted_model`]
/// ids, together with fallback thinking levels from the `thinking` column.
pub fn parse_models_with_thinking(list_models_output: &str) -> (Vec<String>, BTreeMap<String, Vec<String>>) {
    let mut out: Vec<String> = Vec::new();
    let mut thinking: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in list_models_output.lines().skip(1) {
        let mut cols = line.split_whitespace();
        let (Some(provider), Some(id)) = (cols.next(), cols.next()) else { continue };
        let full = format!("{provider}/{id}");
        if is_wanted_model(id) && !out.contains(&full) {
            out.push(full.clone());
            // Columns 3..5: context, max-out, thinking ("yes"/"no").
            let think_col = cols.nth(2);
            let levels = match think_col {
                Some("no") => vec!["off".to_owned()],
                _ => EXTENDED_THINKING_LEVELS.iter().map(|&s| s.to_owned()).collect(),
            };
            thinking.insert(full, levels);
        }
    }
    (out, thinking)
}

/// `(wanted_models, thinking_levels_by_model, expected_provider_present)` returned from Pi's
/// `get_available_models` RPC probe.
pub type AvailableModels = (Vec<String>, BTreeMap<String, Vec<String>>, bool);

/// Parse Pi's RPC `get_available_models` response (`data.models`) into wanted `provider/id` model
/// ids, exact per-model supported thinking levels, and whether `expected_provider` has any model.
pub fn parse_available_models_rpc(stdout: &str, expected_provider: &str) -> Option<AvailableModels> {
    let resp = stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .find(|v| v["type"] == "response" && v["command"] == "get_available_models" && v["success"] == true)?;
    let arr = resp["data"]["models"].as_array()?;
    let mut models: Vec<String> = Vec::new();
    let mut thinking: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut has_expected = false;
    for m in arr {
        let (Some(provider), Some(id)) = (m["provider"].as_str(), m["id"].as_str()) else { continue };
        if provider == expected_provider {
            has_expected = true;
        }
        let full = format!("{provider}/{id}");
        if is_wanted_model(id) && !models.contains(&full) {
            thinking.insert(full.clone(), supported_thinking_levels(m));
            models.push(full);
        }
    }
    Some((models, thinking, has_expected))
}

/// Run a quick ephemeral RPC `get_available_models` probe so Settings knows exact per-model
/// thinking levels (including `thinkingLevelMap` removals such as Neon having no `off`/`minimal`/`max`).
fn probe_available_models(bin: &Path, expected_provider: &str) -> Option<AvailableModels> {
    let args: Vec<String> = [
        "--mode", "rpc", "--no-session", "--no-extensions", "--no-mcp", "--no-skills",
        "--no-context-files", "--no-prompt-templates", "--no-approve",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let spawn = SpawnSpec { bin: bin.to_path_buf(), args, cwd: None, env: Vec::new(), path_env: None, env_remove: Vec::new() };
    let Spawned { proc, mut stdin, mut stdout, mut stderr } = proc::spawn(&spawn).ok()?;
    let _ = stdin.write_all(b"{\"id\":\"probe-models\",\"type\":\"get_available_models\"}\n");
    let _ = stdin.flush();
    drop(stdin);
    let out_reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    std::thread::spawn(move || {
        use std::io::Read;
        let mut sink = Vec::new();
        let _ = stderr.read_to_end(&mut sink);
    });
    if proc.wait_timeout(Duration::from_secs(20)).is_none() {
        proc.terminate();
        return None;
    }
    proc.clear_group();
    let text = out_reader.join().ok()?;
    parse_available_models_rpc(&text, expected_provider)
}

/// The parts of a pi model id that a label is built from.
struct ModelParts {
    /// The clean name, e.g. `Claude Opus 4.5`.
    label: String,
    /// What tells two ids with the same label apart, most telling first: the snapshot date
    /// (`2025-11-01`), a trailing version (`v1:0`), then the pi provider (`anthropic`).
    qualifiers: Vec<String>,
}

fn is_digits(t: &str) -> bool {
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())
}

fn model_parts(raw: &str) -> ModelParts {
    let (provider, id) = match raw.split_once('/') {
        Some((p, m)) => (Some(p), m),
        None => (None, raw),
    };
    // Bedrock-style namespace (`anthropic.claude-opus-5`): the model name follows it.
    let id = id.rfind("anthropic.").map_or(id, |i| &id[i + "anthropic.".len()..]);
    let mut tokens: Vec<&str> = id.split('-').filter(|t| !t.is_empty()).collect();
    // A trailing `v1:0` or `v2` is the version of the same model.
    let version = tokens.last().copied().filter(|t| t.len() > 1 && t.starts_with('v') && t[1..].split(':').all(is_digits));
    if version.is_some() {
        tokens.pop();
    }
    // `20251101` is the snapshot date.
    let date = tokens.last().copied().filter(|t| t.len() == 8 && is_digits(t));
    if date.is_some() {
        tokens.pop();
    }
    let mut qualifiers: Vec<String> = Vec::new();
    qualifiers.extend(date.map(|d| format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..])));
    qualifiers.extend(version.map(str::to_owned));
    qualifiers.extend(provider.map(str::to_owned));
    // A run of short numbers is one version: `4-5` is `4.5`. Other words are title-cased.
    let mut words: Vec<String> = Vec::new();
    let mut run: Vec<&str> = Vec::new();
    let flush = |run: &mut Vec<&str>, words: &mut Vec<String>| {
        if !run.is_empty() {
            words.push(run.join("."));
            run.clear();
        }
    };
    for t in tokens {
        if is_digits(t) && t.len() <= 2 {
            run.push(t);
            continue;
        }
        flush(&mut run, &mut words);
        let mut cs = t.chars();
        words.push(match cs.next() {
            Some(c) => c.to_uppercase().chain(cs).collect(),
            None => String::new(),
        });
    }
    flush(&mut run, &mut words);
    ModelParts { label: words.join(" "), qualifiers }
}

/// A clean name for one pi model id, e.g. `anthropic/claude-opus-4-5-20251101-v1:0` →
/// `Claude Opus 4.5`. Anything without a `/` (Loom's aliases such as `opus`) is returned as is.
/// Two ids can share a name; use [`model_labels`] where a list is shown.
pub fn model_display(raw: &str) -> String {
    if raw.contains('/') {
        let label = model_parts(raw).label;
        if !label.is_empty() {
            return label;
        }
    }
    raw.to_owned()
}

/// Display names for a list of raw model ids, in the same order, all different. Ids that would
/// share a name get their qualifiers added (`Claude Opus 4.5 (2025-11-01)`), as many as it takes
/// to tell them apart; if that is not enough, the raw id is shown.
pub fn model_labels(ids: &[String]) -> Vec<String> {
    let parts: Vec<ModelParts> = ids.iter().map(|id| model_parts(id)).collect();
    let mut labels: Vec<String> = ids.iter().zip(&parts).map(|(id, p)| if id.contains('/') && !p.label.is_empty() { p.label.clone() } else { id.clone() }).collect();
    let mut seen: Vec<String> = Vec::new();
    for base in labels.clone() {
        if seen.contains(&base) {
            continue;
        }
        seen.push(base.clone());
        let group: Vec<usize> = (0..ids.len()).filter(|&i| labels[i] == base).collect();
        if group.len() < 2 {
            continue;
        }
        let most = group.iter().map(|&i| parts[i].qualifiers.len()).max().unwrap_or(0);
        let candidates = |n: usize| -> Vec<String> {
            group
                .iter()
                .map(|&i| {
                    let q = &parts[i].qualifiers;
                    if q.is_empty() { base.clone() } else { format!("{base} ({})", q[..n.min(q.len())].join(", ")) }
                })
                .collect()
        };
        let unique = |c: &[String]| c.iter().enumerate().all(|(i, x)| !c[..i].contains(x));
        match (1..=most).map(candidates).find(|c| unique(c)) {
            Some(c) => group.iter().zip(c).for_each(|(&i, l)| labels[i] = l),
            None => group.iter().for_each(|&i| labels[i] = ids[i].clone()),
        }
    }
    labels
}

/// Prefix on `extension_ui_request.title` that marks a request from Loom's `AskUserQuestion`
/// extension (distinct from any third-party pi extension's `ctx.ui.input` prompt).
pub const QUESTION_SENTINEL: &str = "__loom_ask_user_question__:";

/// Prefix on `extension_ui_request.title` that marks a per-tool permission gate check from
/// Loom's bundled worker extension.
pub const TOOL_GATE_SENTINEL: &str = "__loom_tool_gate__:";

/// Fire-and-forget `setStatus` keys emitted by `loom-worker.mjs` once a gated `tool_call` is
/// approved or denied, so [`PiParser`] releases buffered `ToolStarted` events only after approval
/// and drops denied calls instead of showing them as running.
pub const TOOL_APPROVED_STATUS: &str = "__loom_tool_approved__";
pub const TOOL_DENIED_STATUS: &str = "__loom_tool_denied__";

/// Bundled pi worker extension loaded for every pi thread via `--extension`. Registers
/// `AskUserQuestion` and `TodoWrite`, and gates every other tool call via
/// `pi.on("tool_call")` over pi's RPC `ctx.ui.input` / `extension_ui_response` channel. Uses plain
/// JSON Schema (validated natively by pi's `@earendil-works/pi-schema`) so it needs zero external
/// imports.
///
/// When `LOOM_PRE_TOOL` names a policy script, each gated call first runs it (no shell, cwd =
/// the thread's cwd) with `{"tool","args","cwd"}` JSON on stdin, after the budget check and
/// before Loom's gate. Exit 0 goes on to the gate; any other exit blocks the call with the
/// script's stdout (up to 16 KiB) as the reason. A timeout (15 s, or less with
/// `LOOM_PRE_TOOL_TIMEOUT_MS`), a path that is not absolute, or a spawn error also blocks. Every
/// block emits [`TOOL_DENIED_STATUS`] first. The idea comes from egin's `pre_tool` hook.
pub const LOOM_WORKER_EXT: &str = r#"import { spawn } from "node:child_process";
import { isAbsolute } from "node:path";

const QUESTION_SENTINEL = "__loom_ask_user_question__:";
const GATE_SENTINEL = "__loom_tool_gate__:";
const APPROVED_STATUS = "__loom_tool_approved__";
const DENIED_STATUS = "__loom_tool_denied__";
const RETRY_AFTER_STATUS = "__loom_retry_after__";
const UNGATED_TOOLS = new Set(["AskUserQuestion", "TodoWrite"]);
const PRE_TOOL_MAX_MS = 15000;
const PRE_TOOL_MAX_OUTPUT = 16 * 1024;

// Run the policy script once. Resolves { code, stdout } | { timedOut } | { cancelled } | { error }.
function runPolicy(script, payload, cwd, timeoutMs, signal) {
  return new Promise((resolve) => {
    let settled = false;
    let child;
    let timer;
    const killGroup = () => {
      try {
        process.kill(-child.pid, "SIGKILL");
      } catch {
        try {
          child.kill("SIGKILL");
        } catch {
          // Already gone.
        }
      }
    };
    const onAbort = () => {
      killGroup();
      finish({ cancelled: true });
    };
    const finish = (r) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      signal?.removeEventListener?.("abort", onAbort);
      resolve(r);
    };
    try {
      // No shell. A process group of its own, so a timeout also stops what the script started.
      child = spawn(script, [], { cwd: cwd || undefined, stdio: ["pipe", "pipe", "ignore"], detached: true });
    } catch (e) {
      finish({ error: String(e?.message ?? e) });
      return;
    }
    const chunks = [];
    let size = 0;
    timer = setTimeout(() => {
      killGroup();
      finish({ timedOut: true });
    }, timeoutMs);
    if (signal?.aborted) {
      onAbort();
      return;
    }
    signal?.addEventListener?.("abort", onAbort, { once: true });
    child.stdout.on("data", (chunk) => {
      if (size >= PRE_TOOL_MAX_OUTPUT) return;
      const part = chunk.subarray(0, PRE_TOOL_MAX_OUTPUT - size);
      chunks.push(part);
      size += part.length;
    });
    child.on("error", (e) => finish({ error: String(e?.message ?? e) }));
    child.on("close", (code) => finish({ code, stdout: Buffer.concat(chunks).toString("utf8") }));
    // A script that does not read its stdin must not crash the extension (EPIPE).
    child.stdin.on("error", () => {});
    child.stdin.end(payload);
  });
}

export default function loomWorker(pi) {
  let sessionCostUsd = 0;
  let budgetWarned = false;
  const maxBudgetUsd = Number(process.env.LOOM_MAX_BUDGET_USD || "");
  const preTool = (process.env.LOOM_PRE_TOOL || "").trim();
  const askedMs = Number(process.env.LOOM_PRE_TOOL_TIMEOUT_MS || "");
  const preToolMs = Number.isFinite(askedMs) && askedMs > 0 ? Math.min(askedMs, PRE_TOOL_MAX_MS) : PRE_TOOL_MAX_MS;

  // null: the policy lets the call go on to Loom's gate. A string: the reason it is blocked.
  async function policyVerdict(toolName, input, ctx) {
    if (!isAbsolute(preTool)) {
      return `The project's policy script path is not absolute (${preTool}), so Loom blocked this tool call.`;
    }
    const payload = JSON.stringify({ tool: toolName, args: input, cwd: ctx.cwd ?? "" });
    const r = await runPolicy(preTool, payload, ctx.cwd ?? "", preToolMs, ctx.signal);
    if (r.cancelled) return "Cancelled.";
    if (r.timedOut) {
      return `The project's policy script (${preTool}) did not finish in ${Math.round(preToolMs / 1000)} seconds, so Loom blocked this tool call.`;
    }
    if (r.error !== undefined) {
      return `Loom could not run the project's policy script (${preTool}): ${r.error}. Loom blocked this tool call.`;
    }
    if (r.code === 0) return null;
    const said = (r.stdout || "").trim();
    return said || `The project's policy script (${preTool}) blocked this tool call.`;
  }

  pi.on("session_start", (_event, ctx) => {
    sessionCostUsd = 0;
    budgetWarned = false;
  });

  pi.on("after_provider_response", (event, ctx) => {
    if (event?.status !== 429 || !ctx?.hasUI) return;
    const headers = event?.headers || {};
    const raw = headers["retry-after"] ?? headers["Retry-After"];
    if (raw === undefined || raw === null) return;
    const s = String(raw).trim();
    if (!s) return;
    let resetsAt = null;
    const secs = Number(s);
    if (Number.isFinite(secs) && secs >= 0) {
      resetsAt = Math.ceil(Date.now() / 1000 + secs);
    } else {
      const ms = Date.parse(s);
      if (Number.isFinite(ms)) resetsAt = Math.ceil(ms / 1000);
    }
    if (resetsAt !== null && Number.isFinite(resetsAt)) {
      ctx.ui.setStatus(RETRY_AFTER_STATUS, JSON.stringify({ resetsAt }));
    }
  });

  pi.on("turn_end", (event) => {
    const cost = event?.message?.usage?.cost?.total;
    if (typeof cost === "number" && Number.isFinite(cost) && cost > 0) {
      sessionCostUsd += cost;
    }
    // One warning at 80% of the session budget, before the hard stop below ends the session.
    if (!budgetWarned && Number.isFinite(maxBudgetUsd) && maxBudgetUsd > 0 && sessionCostUsd >= 0.8 * maxBudgetUsd && sessionCostUsd < maxBudgetUsd) {
      budgetWarned = true;
      const used = sessionCostUsd.toFixed(2);
      const limit = maxBudgetUsd.toFixed(2);
      pi.sendMessage(
        {
          customType: "loom_budget",
          content: `Loom: this session has used $${used} of its $${limit} budget. At $${limit} Loom blocks every further tool call in this session and ends the turn. Plan to finish or commit your current step; do not stop early to write hand-off notes.`,
          display: true,
        },
        { deliverAs: "steer" },
      );
    }
  });

  pi.on("tool_call", async (event, ctx) => {
    const toolName = typeof event?.toolName === "string" ? event.toolName : "";
    const toolCallId = typeof event?.toolCallId === "string" ? event.toolCallId : "";
    if (UNGATED_TOOLS.has(toolName)) {
      return undefined;
    }
    if (Number.isFinite(maxBudgetUsd) && maxBudgetUsd > 0 && sessionCostUsd >= maxBudgetUsd) {
      if (ctx?.hasUI) ctx.ui.setStatus(DENIED_STATUS, toolCallId);
      return { block: true, reason: `Session budget limit ($${maxBudgetUsd.toFixed(2)}) reached.`, terminate: true };
    }
    if (!ctx?.hasUI) {
      return { block: true, reason: "Loom permission gate is unavailable in this mode." };
    }
    // The policy script runs before Loom's gate. It can only add a block, never skip the gate.
    if (preTool) {
      const reason = await policyVerdict(toolName, event?.input ?? {}, ctx);
      if (reason !== null) {
        ctx.ui.setStatus(DENIED_STATUS, toolCallId);
        return { block: true, reason };
      }
    }
    const payload = JSON.stringify({
      toolCallId,
      toolName,
      input: event?.input ?? {},
      cwd: ctx.cwd ?? "",
    });
    const raw = await ctx.ui.input(GATE_SENTINEL + payload, "Decision", { signal: ctx.signal });
    if (raw === undefined) {
      ctx.ui.setStatus(DENIED_STATUS, toolCallId);
      return { block: true, reason: ctx.signal?.aborted ? "Cancelled." : "The user denied this request." };
    }
    try {
      const parsed = JSON.parse(raw);
      if (parsed && parsed.allow === true) {
        ctx.ui.setStatus(APPROVED_STATUS, toolCallId);
        return undefined;
      }
      const reason =
        parsed && typeof parsed.reason === "string" && parsed.reason.trim()
          ? parsed.reason.trim()
          : "The user denied this request.";
      ctx.ui.setStatus(DENIED_STATUS, toolCallId);
      return { block: true, reason };
    } catch {
      ctx.ui.setStatus(DENIED_STATUS, toolCallId);
      return { block: true, reason: "Loom returned an invalid permission response." };
    }
  });

  pi.registerTool({
    name: "TodoWrite",
    label: "Task List",
    description:
      "Write the thread's task list. The user follows multi-step work by this list and it drives the board. " +
      "Send the whole list every time: one call adds, ticks, rewords or removes steps.",
    executionMode: "sequential",
    parameters: {
      type: "object",
      additionalProperties: false,
      required: ["todos"],
      properties: {
        todos: {
          type: "array",
          maxItems: 30,
          description: "Every step, in order. An empty list clears it.",
          items: {
            type: "object",
            additionalProperties: false,
            required: ["content", "status"],
            properties: {
              content: { type: "string", description: "Short imperative step title ('Run the tests')." },
              activeForm: { type: "string", description: "The same while it runs ('Running the tests')." },
              status: { type: "string", enum: ["pending", "in_progress", "completed"] },
            },
          },
        },
      },
    },
    async execute(_toolCallId, params) {
      const todos = Array.isArray(params?.todos) ? params.todos : null;
      if (!todos) {
        return { content: [{ type: "text", text: "Error: todos must be a list." }], isError: true };
      }
      const done = todos.filter((t) => t?.status === "completed").length;
      return {
        content: [{ type: "text", text: `Task list saved: ${done} of ${todos.length} done.` }],
        details: { done, total: todos.length },
      };
    },
  });

  pi.registerTool({
    name: "AskUserQuestion",
    label: "Ask User Question",
    description:
      "Ask the user one or more short clarifying questions when a decision blocks you mid-task. " +
      "Provide 2 to 4 concrete options per question (each with a short label and description; " +
      "set destructive: true if an option deletes data or cannot be undone). " +
      "The user can pick an option, type their own answer, or skip.",
    executionMode: "sequential",
    parameters: {
      type: "object",
      additionalProperties: false,
      required: ["questions"],
      properties: {
        questions: {
          type: "array",
          minItems: 1,
          maxItems: 4,
          description: "Questions to ask the user (1 to 4).",
          items: {
            type: "object",
            additionalProperties: false,
            required: ["question", "options"],
            properties: {
              question: { type: "string", description: "The full question text to display." },
              header: { type: "string", description: "Short label (1-2 words, e.g. 'Database', 'Approach')." },
              multiSelect: { type: "boolean", description: "True to let the user pick more than one option." },
              options: {
                type: "array",
                minItems: 1,
                maxItems: 4,
                description: "Concrete choices for the user (2 to 4 recommended).",
                items: {
                  type: "object",
                  additionalProperties: false,
                  required: ["label"],
                  properties: {
                    label: { type: "string", description: "Short option label." },
                    description: { type: "string", description: "What choosing this option means." },
                    destructive: { type: "boolean", description: "True if this option is destructive or irreversible." },
                  },
                },
              },
            },
          },
        },
      },
    },
    async execute(_toolCallId, params, signal, _onUpdate, ctx) {
      if (!ctx.hasUI) {
        return {
          content: [
            {
              type: "text",
              text: "User interaction is not available in this mode. End your turn with a report whose status is needs_input.",
            },
          ],
          isError: true,
        };
      }
      const questions = Array.isArray(params?.questions) ? params.questions : [];
      if (questions.length === 0) {
        return {
          content: [{ type: "text", text: "Error: questions array must not be empty." }],
          isError: true,
        };
      }
      const payload = JSON.stringify({ questions });
      const raw = await ctx.ui.input(QUESTION_SENTINEL + payload, "Answer", { signal });
      if (raw === undefined) {
        if (signal?.aborted) {
          return { content: [{ type: "text", text: "Cancelled." }], isError: true };
        }
        return {
          content: [
            {
              type: "text",
              text: "The user skipped this question. Use your best judgment and continue.",
            },
          ],
          details: { skipped: true },
        };
      }
      try {
        const parsed = JSON.parse(raw);
        if (parsed && typeof parsed.error === "string" && parsed.error.trim()) {
          return { content: [{ type: "text", text: parsed.error.trim() }], isError: true };
        }
        if (parsed && parsed.skipped) {
          const msg =
            typeof parsed.message === "string" && parsed.message.trim()
              ? parsed.message.trim()
              : "The user skipped this question. Use your best judgment and continue.";
          return { content: [{ type: "text", text: msg }], details: { skipped: true } };
        }
        const answers = parsed && typeof parsed.answers === "object" && parsed.answers !== null ? parsed.answers : {};
        const pairs = Object.entries(answers).map(([q, a]) => `${JSON.stringify(q)}=${JSON.stringify(String(a))}`);
        return {
          content: [
            {
              type: "text",
              text: `User has answered your questions: ${pairs.join(", ")}. You can now continue with the user's answers in mind.`,
            },
          ],
          details: { answers },
        };
      } catch {
        return {
          content: [
            {
              type: "text",
              text: `User answered: ${raw}. You can now continue with the user's answer in mind.`,
            },
          ],
          details: { raw },
        };
      }
    },
  });
}
"#;

/// Where a thread's pi sessions live: beside its brief (the thread folder), else in the cwd.
fn session_dir(spec: &SessionSpec) -> PathBuf {
    spec.brief_file.as_ref().and_then(|b| b.parent()).map(|d| d.join("pi-sessions")).unwrap_or_else(|| spec.cwd.join(".pi-sessions"))
}

/// Where Loom places its bundled worker extension for a pi thread: beside its brief
/// (inside the thread folder under `LOOM_HOME`), else in the system temp dir (never `cwd`).
pub fn worker_ext_path(spec: &SessionSpec) -> PathBuf {
    spec.brief_file
        .as_ref()
        .and_then(|b| b.parent())
        .map(|d| d.join("pi-extensions").join("loom-worker.mjs"))
        .unwrap_or_else(|| std::env::temp_dir().join("loom-pi-extensions").join("loom-worker.mjs"))
}

fn thread_argv_for_provider(spec: &SessionSpec, provider: &str, ext: Option<&Path>) -> Vec<String> {
    let mut a: Vec<String> = ["--mode", "rpc"].iter().map(|s| (*s).to_owned()).collect();
    match &spec.start {
        // An imported session: continue that record in place (pi 1.7.0 appends to the same file).
        SessionStart::File(file) => a.extend(["--session".to_owned(), file.to_string_lossy().into_owned()]),
        // `--session-id` opens the session with this id for the cwd, or creates it: one flag
        // for both the first spawn and every resume.
        SessionStart::New(id) | SessionStart::Resume(id) => {
            a.extend(["--session-dir".to_owned(), session_dir(spec).to_string_lossy().into_owned()]);
            a.extend(["--session-id".to_owned(), id.clone()]);
        }
    }
    if let Some(m) = model_arg_for_provider(&spec.model, provider) {
        a.extend(["--model".to_owned(), m]);
    }
    if let Some(t) = spec.effort {
        a.extend(["--thinking".to_owned(), t.as_str().to_owned()]);
    }
    if let Some(b) = &spec.brief_file {
        a.extend(["--append-system-prompt".to_owned(), b.to_string_lossy().into_owned()]);
    }
    if !spec.name.is_empty() {
        a.extend(["--name".to_owned(), spec.name.clone()]);
    }
    if let Some(path) = ext {
        a.extend(["--extension".to_owned(), path.to_string_lossy().into_owned()]);
    }
    // No terminal to ask on: never load untrusted project-local pi files.
    a.push("--no-approve".to_owned());
    a
}

/// Bundled pi extension loaded for structured `oneshot` calls (`spec.json_schema.is_some()`).
/// Reads the JSON Schema from `LOOM_RESPONSE_SCHEMA_FILE`, registers `loom_respond` (validated
/// natively by `@earendil-works/pi-schema`), and terminates the agent loop immediately once a
/// schema-valid call arrives (`terminate: true`) so there is no extra LLM round-trip.
pub const LOOM_COORDINATOR_EXT: &str = r#"import { readFileSync, realpathSync } from "node:fs";
import { resolve, sep } from "node:path";
import { homedir } from "node:os";

export default function loomCoordinator(pi) {
  const schemaPath = process.env.LOOM_RESPONSE_SCHEMA_FILE;
  if (!schemaPath) return;
  let schema;
  try {
    schema = JSON.parse(readFileSync(schemaPath, "utf8"));
  } catch (err) {
    throw new Error(`Failed to read LOOM_RESPONSE_SCHEMA_FILE: ${err?.message ?? err}`);
  }

  const maxToolTurns = Number(process.env.LOOM_ONESHOT_MAX_TOOL_TURNS || 0);
  let turnCount = 0;
  const normDir = (d) => {
    const abs = resolve(d);
    try { return realpathSync(abs); } catch { return abs; }
  };
  const rootDir = normDir(process.cwd());
  const sepChar = process.platform === "win32" ? ";" : ":";
  const extraRoots = (process.env.LOOM_ALLOWED_READ_ROOTS || "")
    .split(sepChar)
    .map((s) => s.trim())
    .filter(Boolean)
    .map(normDir);
  const allowedRoots = [rootDir, ...extraRoots];
  const insideRoot = (rawPath) => {
    if (typeof rawPath !== "string" || !rawPath.trim()) return true;
    const expanded = rawPath === "~" || rawPath.startsWith("~/") ? resolve(homedir(), rawPath.slice(2)) : rawPath;
    const candidate = resolve(rootDir, expanded);
    let target = candidate;
    try { target = realpathSync(candidate); } catch {}
    return allowedRoots.some((r) => target === r || target.startsWith(r + sep));
  };

  if (maxToolTurns > 0) {
    pi.on("turn_start", () => {
      turnCount += 1;
    });
  }

  const REQUIRED_ACTION_FIELDS = {
    start_thread: ["title", "prompt"], send_to_thread: ["thread", "message"], suggest_threads: ["items"],
    remember: ["title", "content"], forget: ["title"], set_thread_state: ["thread", "state"],
    stop_thread: ["thread"], read_thread: ["thread"], propose_instructions: ["content"],
    set_setting: ["key", "value"], add_safeguards: ["thread", "safeguards"], update_plan: ["markdown"], propose_remote: ["op"],
  };
  const validateCoordinatorActions = (input) => {
    if (!input || !Array.isArray(input.actions)) return null;
    for (let i = 0; i < input.actions.length; i += 1) {
      const a = input.actions[i];
      if (!a || typeof a !== "object" || typeof a.type !== "string") return `Invalid actions[${i}]: each action must be an object with a string "type".`;
      for (const field of REQUIRED_ACTION_FIELDS[a.type] || []) {
        const val = a[field];
        if (val === undefined || val === null || (typeof val === "string" && !val.trim())) return `Invalid actions[${i}] (${a.type}): missing required field "${field}". Fix it and call loom_respond again.`;
      }
    }
    return null;
  };

  pi.on("tool_call", (event) => {
    if (event?.toolName === "loom_respond") {
      const err = validateCoordinatorActions(event?.input);
      if (err) {
        return { block: true, reason: err };
      }
      return { block: true, reason: "Response recorded.", terminate: true };
    }
    if (maxToolTurns > 0 && turnCount > maxToolTurns) {
      return {
        block: true,
        reason: `Read-only lookup limit reached (${maxToolTurns} turns). Call loom_respond now with your final findings.`,
      };
    }
    if ([event?.input?.path, event?.input?.file_path, event?.input?.dir].some((p) => !insideRoot(p))) {
      return { block: true, reason: "Read-only lookups must stay inside the allowed project/worktree roots." };
    }
    for (const pat of [event?.input?.pattern, event?.input?.glob]) {
      if (typeof pat === "string" && (pat.startsWith("/") || pat.startsWith("~") || pat.split(/[\\/]/).includes(".."))) {
        return { block: true, reason: "Read-only lookups must stay inside the allowed project/worktree roots." };
      }
    }
    return undefined;
  });

  pi.registerTool({
    name: "loom_respond",
    label: "Loom Respond",
    description:
      "Submit your final structured response matching the required JSON schema. " +
      "Always call this tool once to deliver your final answer.",
    executionMode: "sequential",
    parameters: schema,
    async execute(_toolCallId, params) {
      return {
        content: [{ type: "text", text: "Response recorded." }],
        details: { structured: params },
      };
    },
  });
}
"#;

/// Where Loom places its bundled coordinator extension for structured one-shot calls: beside the
/// system prompt file (under `LOOM_HOME`), else in the system temp dir (never `cwd`).
pub fn coordinator_ext_path(spec: &Oneshot) -> PathBuf {
    spec.system_prompt_file
        .as_ref()
        .and_then(|f| f.parent())
        .map(|d| d.join("pi-extensions").join("loom-coordinator.mjs"))
        .unwrap_or_else(|| std::env::temp_dir().join("loom-pi-extensions").join("loom-coordinator.mjs"))
}

fn ensure_ext(path: &Path, body: &str) -> anyhow::Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(body) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("mjs.tmp.{}.{n}", std::process::id()));
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// RAII temp schema file removed as soon as the one-shot finishes.
struct SchemaTemp(PathBuf);

impl SchemaTemp {
    fn write(spec: &Oneshot, schema: &str) -> anyhow::Result<Self> {
        let dir = spec
            .system_prompt_file
            .as_ref()
            .and_then(|f| f.parent())
            .map(|d| d.join("pi-extensions"))
            .unwrap_or_else(|| std::env::temp_dir().join("loom-pi-extensions"));
        std::fs::create_dir_all(&dir)?;
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("schema-{}-{n}.json", std::process::id()));
        std::fs::write(&path, schema)?;
        Ok(SchemaTemp(path))
    }
}

impl Drop for SchemaTemp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Map Loom's one-shot read-only tool allowlist (`["Read","Glob","Grep"]`) to pi's built-in tool
/// names (`read`, `grep`, `find`, `ls`), adding `ls` whenever read-only inspection is requested.
pub fn map_oneshot_tools(tools: &[String]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for t in tools {
        let mapped = match t.to_ascii_lowercase().as_str() {
            "read" => Some("read"),
            "grep" => Some("grep"),
            "glob" | "find" => Some("find"),
            "ls" => Some("ls"),
            _ => None,
        };
        if let Some(name) = mapped
            && !out.contains(&name)
        {
            out.push(name);
        }
    }
    if !out.is_empty() && !out.contains(&"ls") {
        out.push("ls");
    }
    out
}

fn oneshot_argv_for_provider(spec: &Oneshot, system_prompt: Option<&str>, provider: &str, ext: Option<&Path>) -> Vec<String> {
    let mut a: Vec<String> = ["--mode", "json", "--no-session", "--no-extensions", "--no-mcp", "--no-skills", "--no-context-files", "--no-prompt-templates", "--no-approve"].iter().map(|s| (*s).to_owned()).collect();
    let mapped = map_oneshot_tools(&spec.tools);
    match (mapped.is_empty(), ext) {
        (true, None) => a.push("--no-tools".to_owned()),
        (true, Some(path)) => {
            a.push("--no-builtin-tools".to_owned());
            a.extend(["--extension".to_owned(), path.to_string_lossy().into_owned()]);
        }
        (false, None) => a.extend(["--tools".to_owned(), mapped.join(",")]),
        (false, Some(path)) => {
            let mut list: Vec<&str> = mapped;
            list.push(STRUCTURED_TOOL);
            a.extend(["--tools".to_owned(), list.join(",")]);
            a.extend(["--extension".to_owned(), path.to_string_lossy().into_owned()]);
        }
    }
    if let Some(s) = system_prompt {
        a.extend(["--system-prompt".to_owned(), s.to_owned()]);
    }
    if let Some(m) = model_arg_for_provider(&spec.model, provider) {
        a.extend(["--model".to_owned(), m]);
    }
    if let Some(t) = spec.effort {
        a.extend(["--thinking".to_owned(), t.as_str().to_owned()]);
    }
    // The prompt arrives on stdin (pi prepends piped stdin to the first prompt); this argument is
    // the short, fixed remainder of that prompt.
    let tail = if ext.is_some() {
        "Reply now by calling loom_respond once with your final JSON object."
    } else {
        "Reply now, following the instructions above exactly."
    };
    a.extend(["--".to_owned(), tail.to_owned()]);
    a
}

// ---------------------------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------------------------

/// Monotonic RPC startup phase for [`PiParser`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum StartupPhase {
    /// No session announced yet.
    #[default]
    Starting,
    /// Startup `get_state` succeeded and `SessionStarted` was emitted.
    Announced,
}

/// Pure translation of pi's JSONL records into [`AgentEvent`]s.
#[derive(Default)]
pub struct PiParser {
    in_turn: bool,
    turns_ended: u64,
    /// Cumulative cost for the native session: seeded from `get_session_stats` at startup, then
    /// advanced by each assistant message, so it keeps growing across respawns (amendment A2).
    cum_cost: Option<f64>,
    /// Active model's context window from `get_state` / `set_model`; persists across `begin()`.
    context_window: Option<u64>,
    turn: TurnUsage,
    final_text: String,
    error: Option<String>,
    model: String,
    session_id: String,
    startup: StartupPhase,
    /// Gated `tool_execution_start` events held until `loom-worker.mjs` reports approval (or
    /// flushed on `tool_execution_end` if `tool_call` was skipped). Keeps a tool waiting on
    /// permission from showing as running.
    pending_tools: HashMap<String, AgentEvent>,
    /// Tool call ids denied at the permission gate, so their synthetic error `tool_execution_end`
    /// is suppressed (the denied permission card already records the denial).
    denied_tools: HashSet<String>,
    /// Content-block indexes in the current assistant message that are `loom_respond` tool calls.
    structured_blocks: HashSet<u32>,
    /// Arguments from the latest `loom_respond` call in this turn, returned on `TurnEnded`.
    structured: Option<Value>,
    /// Active thinking level and supported thinking levels for the active model.
    thinking_level: Option<String>,
    available_levels: Vec<String>,
    /// Unix reset timestamp extracted from an HTTP 429 `retry-after` header during this turn.
    retry_after_at: Option<i64>,
    /// User messages pi has taken in the current run. The first is the run's own prompt; each
    /// later one is a steer or follow-up that pi folded into this run as an inner turn
    /// (`fixtures/pi/pi-1.7.0-rpc-steer.capture.txt`).
    user_messages_in_run: u32,
}

fn text_of_result(v: &Value) -> String {
    v["content"].as_array().map(|a| a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

const COMMAND_EXCERPT_CHARS: usize = 16_384;

fn is_command_tool(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "bash" | "shell" | "exec" | "run")
}

use crate::event::{clip, clip_tail, is_usage_limit};

impl PiParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn in_turn(&self) -> bool {
        self.in_turn
    }

    pub fn turns_ended(&self) -> u64 {
        self.turns_ended
    }

    fn begin(&mut self, out: &mut Vec<AgentEvent>) {
        if !self.in_turn {
            self.in_turn = true;
            self.turn = TurnUsage::default();
            self.final_text.clear();
            self.error = None;
            self.structured_blocks.clear();
            self.structured = None;
            self.retry_after_at = None;
            self.user_messages_in_run = 0;
            out.push(AgentEvent::TurnStarted);
        }
    }

    fn end(&mut self, reason: EndReason, out: &mut Vec<AgentEvent>) {
        self.in_turn = false;
        self.turns_ended += 1;
        self.structured_blocks.clear();
        let mut usage = std::mem::take(&mut self.turn);
        usage.context_window = self.context_window.or(usage.context_window);
        usage.cost_total_usd = self.cum_cost;
        if !self.model.is_empty() {
            usage.model = Some(self.model.clone());
        }
        // No usage for a turn that did no model work (a rejected prompt, an immediate abort).
        let usage = (usage.input + usage.output + usage.cache_read + usage.cache_write > 0).then_some(usage);
        out.push(AgentEvent::TurnEnded { reason, final_text: std::mem::take(&mut self.final_text), structured: self.structured.take(), usage });
    }

    fn emit_model_changed(&self, out: &mut Vec<AgentEvent>) {
        out.push(AgentEvent::ModelChanged {
            model: self.model.clone(),
            thinking_level: self.thinking_level.clone(),
            available_levels: self.available_levels.clone(),
        });
    }

    fn apply_model_info(&mut self, data: &Value) -> bool {
        let Some(m) = data["id"].as_str() else {
            return false;
        };
        self.model = match data["provider"].as_str().filter(|p| !p.is_empty()) {
            Some(prov) => format!("{prov}/{m}"),
            None => m.to_owned(),
        };
        self.available_levels = supported_thinking_levels(data);
        if let Some(w) = data["contextWindow"].as_u64() {
            self.context_window = Some(w);
            self.turn.context_window = Some(w);
        }
        true
    }

    fn feed_response(&mut self, v: &Value, line: &str, out: &mut Vec<AgentEvent>) {
        let ok = v["success"].as_bool().unwrap_or(false);
        match (v["command"].as_str().unwrap_or(""), v["id"].as_str().unwrap_or("")) {
            ("get_state", STATE_ID) if ok => {
                self.session_id = v["data"]["sessionId"].as_str().unwrap_or("").to_owned();
                let _ = self.apply_model_info(&v["data"]["model"]);
                if let Some(t) = v["data"]["thinkingLevel"].as_str().filter(|s| !s.is_empty()) {
                    self.thinking_level = Some(t.to_owned());
                }
                if self.startup != StartupPhase::Announced {
                    self.startup = StartupPhase::Announced;
                    out.push(AgentEvent::SessionStarted { native_id: self.session_id.clone(), model: self.model.clone() });
                }
                if !self.model.is_empty() {
                    self.emit_model_changed(out);
                }
            }
            ("set_model", _) if ok => {
                if self.apply_model_info(&v["data"]) {
                    self.emit_model_changed(out);
                }
            }
            ("get_available_thinking_levels", _) if ok => {
                if let Some(arr) = v["data"]["levels"].as_array() {
                    let levels: Vec<String> = arr.iter().filter_map(Value::as_str).map(str::to_owned).collect();
                    if !levels.is_empty() {
                        self.available_levels = levels;
                        self.emit_model_changed(out);
                    }
                }
            }
            ("set_thinking_level", _) if ok => {}
            ("get_session_stats", STATS_ID) if ok => {
                if let Some(c) = v["data"]["cost"].as_f64() {
                    self.cum_cost = Some(c);
                }
            }
            ("prompt" | "steer" | "follow_up", _) if !ok => {
                // Rejected before acceptance: there will be no run for it.
                let err = v["error"].as_str().unwrap_or("the prompt was rejected").to_owned();
                if !self.in_turn {
                    self.begin(out);
                    self.end(EndReason::Error(err), out);
                } else {
                    out.push(AgentEvent::Stderr { line: format!("pi rejected a queued message: {err}") });
                }
            }
            (_, _) if !ok => out.push(AgentEvent::Raw { line: clip(line, 2000) }),
            _ => {}
        }
    }

    fn feed_message_update(&mut self, v: &Value, out: &mut Vec<AgentEvent>) {
        let ev = &v["assistantMessageEvent"];
        let block = ev["contentIndex"].as_u64().unwrap_or(0) as u32;
        match ev["type"].as_str().unwrap_or("") {
            "text_delta" => {
                self.begin(out);
                out.push(AgentEvent::TextDelta { block, text: ev["delta"].as_str().unwrap_or("").to_owned() });
            }
            "thinking_delta" => out.push(AgentEvent::ThinkingDelta { block, text: ev["delta"].as_str().unwrap_or("").to_owned() }),
            "toolcall_start" if ev["toolName"].as_str() == Some(STRUCTURED_TOOL) => {
                self.begin(out);
                self.structured_blocks.insert(block);
                out.push(AgentEvent::StructuredReset);
            }
            "toolcall_delta" if self.structured_blocks.contains(&block) => {
                let delta = ev["delta"].as_str().unwrap_or("");
                if !delta.is_empty() {
                    self.begin(out);
                    out.push(AgentEvent::StructuredDelta { partial_json: delta.to_owned() });
                }
            }
            "toolcall_end" => {
                let is_structured = self.structured_blocks.remove(&block) || ev["toolCall"]["name"].as_str() == Some(STRUCTURED_TOOL);
                if is_structured
                    && let Some(args) = ev["toolCall"].get("arguments").filter(|a| !a.is_null())
                {
                    self.structured = Some(args.clone());
                }
            }
            "toolcall_start" | "toolcall_delta" => out.push(AgentEvent::Raw { line: String::new() }),
            _ => {}
        }
    }

    fn feed_assistant_message_end(&mut self, m: &Value, out: &mut Vec<AgentEvent>) {
        self.begin(out);
        self.structured_blocks.clear();
        let mut blocks = Vec::new();
        let mut text = String::new();
        for b in m["content"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            match b["type"].as_str().unwrap_or("") {
                "text" => {
                    let t = b["text"].as_str().unwrap_or("").to_owned();
                    text.push_str(&t);
                    blocks.push(Block::Text { text: t });
                }
                "thinking" => blocks.push(Block::Thinking { text: b["thinking"].as_str().or(b["text"].as_str()).unwrap_or("").to_owned() }),
                "toolCall" => {
                    let name = b["name"].as_str().unwrap_or("");
                    if name == STRUCTURED_TOOL {
                        if let Some(args) = b.get("arguments").filter(|a| !a.is_null()) {
                            self.structured = Some(args.clone());
                        }
                    } else {
                        blocks.push(Block::ToolUse { id: b["id"].as_str().unwrap_or("").to_owned(), name: name.to_owned(), input: b["arguments"].clone() });
                    }
                }
                _ => {}
            }
        }
        if !text.trim().is_empty() {
            self.final_text = text;
        }
        let reported = self.record_assistant_usage(m);
        if !blocks.is_empty() {
            out.push(AgentEvent::Message { blocks });
        }
        if let Some(cost_total_usd) = reported {
            out.push(AgentEvent::CostProgress { cost_total_usd });
        }
    }

    fn record_assistant_usage(&mut self, m: &Value) -> Option<f64> {
        // Usage is per assistant message here: sum it over the turn for billing, and
        // overwrite `last_context_tokens` with the latest message's window occupancy.
        let u = &m["usage"];
        let (msg_in, msg_out, msg_cr, msg_cw) = (
            u["input"].as_u64().unwrap_or(0),
            u["output"].as_u64().unwrap_or(0),
            u["cacheRead"].as_u64().unwrap_or(0),
            u["cacheWrite"].as_u64().unwrap_or(0),
        );
        self.turn.input += msg_in;
        self.turn.output += msg_out;
        self.turn.cache_read += msg_cr;
        self.turn.cache_write += msg_cw;
        let msg_ctx = msg_in + msg_cr + msg_cw + msg_out;
        if msg_ctx > 0 {
            self.turn.last_context_tokens = Some(msg_ctx);
        }
        let mut reported = None;
        if let Some(c) = u["cost"]["total"].as_f64() {
            let next = self.cum_cost.unwrap_or(0.0) + c;
            self.cum_cost = Some(next);
            if c.is_finite() && c > 0.0 {
                reported = Some(next);
            }
        }
        if let Some(model) = m["model"].as_str() {
            self.model = model.to_owned();
        }
        match m["stopReason"].as_str().unwrap_or("") {
            "error" => self.error = Some(m["errorMessage"].as_str().unwrap_or("the provider returned an error").to_owned()),
            "aborted" => {}
            _ => self.error = None,
        }
        reported
    }

    fn feed_tool_end(&mut self, v: &Value, out: &mut Vec<AgentEvent>) {
        let id = v["toolCallId"].as_str().unwrap_or("").to_owned();
        let name = v["toolName"].as_str().unwrap_or("");
        if name == STRUCTURED_TOOL || self.denied_tools.remove(&id) {
            return;
        }
        if let Some(started) = self.pending_tools.remove(&id) {
            out.push(started);
        }
        let raw = text_of_result(&v["result"]);
        let excerpt = if is_command_tool(name) { clip_tail(&raw, COMMAND_EXCERPT_CHARS) } else { clip(&raw, 2000) };
        let details = &v["result"]["details"];
        let duration_ms = v
            .get("durationMs")
            .or_else(|| v.get("duration_ms"))
            .or_else(|| details.get("durationMs"))
            .or_else(|| details.get("duration_ms"))
            .and_then(|x| x.as_u64())
            .or_else(|| details.get("durationSecs").and_then(|x| x.as_u64()).map(|s| s.saturating_mul(1000)));
        let exit_code = details
            .get("exitCode")
            .or_else(|| details.get("exit_code"))
            .or_else(|| v.get("exitCode"))
            .or_else(|| v.get("exit_code"))
            .and_then(|x| x.as_i64())
            .and_then(|n| i32::try_from(n).ok());
        out.push(AgentEvent::ToolFinished { id, is_error: v["isError"].as_bool().unwrap_or(false), excerpt, duration_ms, exit_code });
    }

    fn feed_extension_ui_request(&mut self, v: &Value, line: &str, out: &mut Vec<AgentEvent>) {
        let id = v["id"].as_str().unwrap_or("");
        let method = v["method"].as_str().unwrap_or("");
        if method == "setStatus" {
            let key = v["statusKey"].as_str().unwrap_or("");
            let val = v["statusText"].as_str().unwrap_or("");
            if key == TOOL_APPROVED_STATUS && !val.is_empty() {
                if let Some(started) = self.pending_tools.remove(val) {
                    out.push(started);
                }
            } else if key == TOOL_DENIED_STATUS && !val.is_empty() {
                self.pending_tools.remove(val);
                self.denied_tools.insert(val.to_owned());
            } else if key == RETRY_AFTER_STATUS && !val.is_empty()
                && let Ok(parsed) = serde_json::from_str::<Value>(val)
                && let Some(ts) = parsed["resetsAt"].as_i64()
            {
                self.retry_after_at = Some(ts);
            }
        } else if method == "input"
            && !id.is_empty()
            && let Some(raw_json) = v["title"].as_str().and_then(|t| t.strip_prefix(QUESTION_SENTINEL))
            && let Ok(input) = serde_json::from_str::<Value>(raw_json)
        {
            out.push(AgentEvent::PermissionRequested { req: id.to_owned(), tool: "AskUserQuestion".to_owned(), input });
        } else if method == "input"
            && !id.is_empty()
            && let Some(raw_json) = v["title"].as_str().and_then(|t| t.strip_prefix(TOOL_GATE_SENTINEL))
            && let Ok(payload) = serde_json::from_str::<Value>(raw_json)
            && let Some(tool) = payload["toolName"].as_str().filter(|s| !s.is_empty())
        {
            out.push(AgentEvent::PermissionRequested { req: id.to_owned(), tool: tool.to_owned(), input: payload["input"].clone() });
        } else if matches!(method, "select" | "confirm" | "input" | "editor") && !id.is_empty() {
            // Blocking dialog from another extension: emit Raw so Handler::line cancels it
            // instead of letting a headless worker hang forever.
            out.push(AgentEvent::Raw { line: clip(line, 2000) });
        }
        // Fire-and-forget methods (notify, other setStatus, setWidget, setTitle,
        // set_editor_text) are ignored silently.
    }

    fn feed_agent_settled(&mut self, v: &Value, out: &mut Vec<AgentEvent>) {
        self.pending_tools.clear();
        self.denied_tools.clear();
        self.begin(out);
        let reason = if v["aborted"].as_bool().unwrap_or(false) {
            EndReason::Interrupted
        } else {
            match self.error.take() {
                Some(e) if is_usage_limit(&e) => EndReason::UsageLimit { resets_at: self.retry_after_at.take() },
                Some(e) => EndReason::Error(e),
                None => EndReason::Completed,
            }
        };
        self.retry_after_at = None;
        self.end(reason, out);
    }

    fn feed_tool_start(&mut self, v: &Value, out: &mut Vec<AgentEvent>) {
        let id = v["toolCallId"].as_str().unwrap_or("").to_owned();
        let name = v["toolName"].as_str().unwrap_or("").to_owned();
        if name == STRUCTURED_TOOL {
            return;
        }
        let ev = AgentEvent::ToolStarted { id: id.clone(), name: name.clone(), input: v["args"].clone() };
        if matches!(name.as_str(), "AskUserQuestion" | "TodoWrite") || id.is_empty() {
            out.push(ev);
        } else {
            self.pending_tools.insert(id, ev);
        }
    }

    fn feed_tool_update(&self, v: &Value, out: &mut Vec<AgentEvent>) {
        let id = v["toolCallId"].as_str().unwrap_or("").to_owned();
        let name = v["toolName"].as_str().unwrap_or("");
        if name == STRUCTURED_TOOL || id.is_empty() || self.denied_tools.contains(&id) || self.pending_tools.contains_key(&id) {
            return;
        }
        let text = text_of_result(&v["partialResult"]);
        if !text.is_empty() {
            let cap = if is_command_tool(name) { COMMAND_EXCERPT_CHARS } else { 2000 };
            out.push(AgentEvent::ToolOutput { id, output: clip_tail(&text, cap) });
        }
    }

    pub fn feed_line(&mut self, line: &str) -> Vec<AgentEvent> {
        let line = line.trim();
        if line.is_empty() {
            return Vec::new();
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return vec![AgentEvent::Raw { line: clip(line, 2000) }] };
        let mut out = Vec::new();
        match v["type"].as_str().unwrap_or("") {
            // JSON mode's first record.
            "session" => self.session_id = v["id"].as_str().unwrap_or("").to_owned(),
            "response" => self.feed_response(&v, line, &mut out),
            "agent_start" => self.begin(&mut out),
            "message_update" => self.feed_message_update(&v, &mut out),
            "message_end" if v["message"]["role"] == "assistant" => self.feed_assistant_message_end(&v["message"], &mut out),
            // pi takes a message queued mid-run (a steer, or a follow-up) by starting an inner turn
            // of the same run with it as a user message. Only one `agent_settled` follows for the
            // whole run, so the message was folded into the running turn.
            "message_end" if v["message"]["role"] == "user" => {
                if self.in_turn {
                    self.user_messages_in_run += 1;
                    if self.user_messages_in_run > 1 {
                        out.push(AgentEvent::MessageTaken { mid_turn: true });
                    }
                }
            }
            "tool_execution_start" => self.feed_tool_start(&v, &mut out),
            "tool_execution_update" => self.feed_tool_update(&v, &mut out),
            "tool_execution_end" => self.feed_tool_end(&v, &mut out),
            "auto_retry_start" => {
                let msg = v["errorMessage"].as_str().unwrap_or("");
                // Only a number written as a status: a request id, a port or a duration in the
                // message must not become "error 429" on the stall card.
                out.push(AgentEvent::ApiRetry { status: crate::event::http_status(msg) });
                out.push(AgentEvent::Stderr { line: format!("pi is retrying (attempt {}): {msg}", v["attempt"]) });
            }
            "auto_retry_end" if v["success"] == false => self.error = Some(v["finalError"].as_str().unwrap_or("retries exhausted").to_owned()),
            "extension_error" => out.push(AgentEvent::Stderr { line: clip(line, 500) }),
            "extension_ui_request" => self.feed_extension_ui_request(&v, line, &mut out),
            "thinking_level_changed" => {
                if let Some(level) = v["level"].as_str().filter(|s| !s.is_empty()) {
                    self.thinking_level = Some(level.to_owned());
                    self.emit_model_changed(&mut out);
                }
            }
            // `agent_end` closes one low-level run; retries, steering and follow-ups may still
            // follow. Only `agent_settled` means pi will not continue by itself.
            "agent_settled" => self.feed_agent_settled(&v, &mut out),
            "compaction_start" | "compaction_end" => out.push(AgentEvent::Raw { line: String::new() }),
            "agent_end" | "turn_start" | "turn_end" | "message_start" | "message_end" | "queue_update" | "session_info_changed" | "entry_appended" => {}
            _ => out.push(AgentEvent::Raw { line: clip(line, 2000) }),
        }
        out
    }

    /// The process is gone. If a turn was still open (or one was expected), say so.
    pub fn finish(&mut self, code: Option<i32>, stderr_tail: &[String], expecting_turn: bool) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        if self.in_turn || expecting_turn {
            self.begin(&mut out);
            let last = stderr_tail.iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default();
            let code = code.map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
            let msg = if last.is_empty() {
                format!("process exited (code {code}) before the turn finished")
            } else {
                format!("process exited (code {code}) before the turn finished: {last}")
            };
            self.end(EndReason::Error(msg), &mut out);
        }
        out
    }
}

// ---------------------------------------------------------------------------------------------
// Provider
// ---------------------------------------------------------------------------------------------

/// Inherited host build variables that a spawned pi worker or one-shot must not inherit from
/// Loom Dev's launch shell (e.g. a main checkout's `target/` or host `sccache` inside the sandbox).
fn inherited_build_env_to_remove() -> Vec<String> {
    ["CARGO_TARGET_DIR", "LOOM_TARGET_DIR", "LOOM_BUILD_ROOT", "RUSTC_WRAPPER", "CARGO_INCREMENTAL", ALLOWED_READ_ROOTS_ENV]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// The environment a pi child gets on top of the caller's: its Loom role, and `AI_AGENT=loom` so
/// tools that look for the standard agent marker know an agent, and which one, is running them.
fn with_role(env: &[(String, String)], role: &str) -> Vec<(String, String)> {
    let mut env = env.to_vec();
    for (key, value) in [("LOOM_ROLE", role), ("AI_AGENT", "loom")] {
        if !env.iter().any(|(k, _)| k == key) {
            env.push((key.to_owned(), value.to_owned()));
        }
    }
    env
}

/// Parse `pi --version` stdout cleanly, skipping npm `>` postinstall/lifecycle lines and
/// selecting the last semver-shaped line (or the last non-empty non-`>` line as fallback).
pub(crate) fn parse_pi_version(out: &str) -> Option<String> {
    fn is_semver_like(s: &str) -> bool {
        if s.chars().any(char::is_whitespace) {
            return false;
        }
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        let core = s.split(['-', '+']).next().unwrap_or("");
        let mut parts = core.split('.');
        let ok = |p: Option<&str>| p.is_some_and(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()));
        ok(parts.next()) && ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
    }
    let lines: Vec<&str> = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('>'))
        .collect();
    lines
        .iter()
        .rev()
        .find(|l| is_semver_like(l))
        .or_else(|| lines.last())
        .map(|s| (*s).to_owned())
}

fn fetch_probe_models(bin: &Path, expected_provider: &str, p: &mut Probe) -> Option<bool> {
    if let Some((models, thinking, has_expected)) = probe_available_models(bin, expected_provider) {
        p.models = models;
        p.model_thinking = thinking;
        return Some(has_expected);
    }
    if let Ok((Some(0), out)) = proc::run_capture(bin, &["--no-extensions", "--list-models"], Duration::from_secs(20)) {
        let (models, thinking) = parse_models_with_thinking(&out);
        p.models = models;
        p.model_thinking = thinking;
        let has_expected = out.lines().skip(1).any(|l| l.split_whitespace().next() == Some(expected_provider));
        return Some(has_expected);
    }
    None
}

fn check_probe_models(bin: &Path, expected_provider: &str, p: &mut Probe) {
    match fetch_probe_models(bin, expected_provider, p) {
        Some(true) => p.signed_in = Some(true),
        Some(false) => {
            p.signed_in = Some(false);
            p.problems.push(format!("the {expected_provider} provider has no available models (run `pi` to sign in or configure a provider)"));
        }
        None => p.problems.push("could not determine sign-in state".into()),
    }
}

fn probe_anthropic_auth(bin: &Path, expected_provider: &str, p: &mut Probe) {
    // Readiness of the provider Loom's model aliases map to. Only the status word is read;
    // `--credentials` is never passed, so no token is printed or kept.
    match proc::run_capture_output(bin, &["auth", "check", "--provider", "anthropic", "--json", "--no-refresh"], Duration::from_secs(20)) {
        Ok((_, out, err)) => {
            let status = out.lines().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok()).and_then(|v| v["status"].as_str().map(str::to_owned));
            match status.as_deref() {
                Some("ready") => {
                    p.signed_in = Some(true);
                    // `auth check` does not list models; ask pi for them (best effort).
                    let _ = fetch_probe_models(bin, expected_provider, p);
                }
                Some(other) => {
                    p.signed_in = Some(false);
                    p.problems.push(format!("the anthropic provider is {other} (run `pi auth login anthropic`)"));
                }
                None if err.contains("Unknown options") || out.contains("Unknown options") => {
                    check_probe_models(bin, expected_provider, p);
                }
                None => p.problems.push("could not determine sign-in state".into()),
            }
        }
        Err(e) => p.problems.push(format!("auth check failed: {e}")),
    }
}

fn drain_oneshot_events(
    rx: &mpsc::Receiver<AgentEvent>,
    proc: &Arc<Proc>,
    cancel: &OneshotCancel,
    deadline: Instant,
    sink: &mut dyn FnMut(AgentEvent),
) -> TurnEnd {
    let mut timed_out = false;
    let mut end: Option<(EndReason, String, Option<Value>, TurnUsage)> = None;
    let mut exit_code = None;
    loop {
        let wait = if timed_out { Duration::from_secs(10) } else { deadline.saturating_duration_since(Instant::now()) };
        let mut ev = match rx.recv_timeout(wait) {
            Ok(ev) => ev,
            Err(mpsc::RecvTimeoutError::Timeout) if !timed_out => {
                timed_out = true;
                proc.terminate();
                continue;
            }
            Err(_) => break,
        };
        if let AgentEvent::TurnEnded { reason, .. } = &mut ev
            && matches!(reason, EndReason::Error(_))
            && end.is_none()
            && (timed_out || cancel.cancelled.load(Ordering::SeqCst))
        {
            *reason = if timed_out { EndReason::Error("timeout".into()) } else { EndReason::Interrupted };
        }
        if let AgentEvent::TurnEnded { reason, final_text, structured, usage } = &ev {
            if end.is_none() {
                end = Some((reason.clone(), final_text.clone(), structured.clone(), usage.clone().unwrap_or_default()));
            }
        } else if let AgentEvent::Exited { code } = &ev {
            exit_code = *code;
        }
        let last = matches!(ev, AgentEvent::Exited { .. });
        sink(ev);
        if last {
            break;
        }
    }
    let (reason, final_text, structured, usage) = end.unwrap_or_else(|| (EndReason::Error(if timed_out { "timeout".into() } else { "no result".into() }), String::new(), None, TurnUsage::default()));
    TurnEnd { reason, final_text, structured, usage, exit_code }
}

impl Provider for Pi {
    fn id(&self) -> &'static str {
        "pi"
    }

    fn probe(&self) -> Probe {
        let mut p = Probe { provider: "pi".into(), ..Default::default() };
        let Some(bin) = &self.bin else {
            p.problems.push("not installed".into());
            return p;
        };
        p.path = Some(bin.path.clone());
        p.source = bin.source.clone();
        if !resolve::is_executable(&bin.path) {
            p.problems.push(format!("not an executable file: {}", bin.path.display()));
            return p;
        }
        match proc::run_capture(&bin.path, &["--version"], Duration::from_secs(20)) {
            Ok((_, out)) => p.version = parse_pi_version(&out),
            Err(e) => {
                p.problems.push(format!("--version failed: {e}"));
                return p;
            }
        }
        probe_anthropic_auth(&bin.path, DEFAULT_PROVIDER, &mut p);
        p
    }

    fn oneshot(&self, spec: &Oneshot, sink: &mut dyn FnMut(AgentEvent), on_spawn: &mut dyn FnMut(Arc<dyn Cancel>)) -> anyhow::Result<TurnEnd> {
        let system = match &spec.system_prompt_file {
            Some(f) => Some(std::fs::read_to_string(f).map_err(|e| anyhow::anyhow!("read {}: {e}", f.display()))?),
            None => None,
        };
        let mut env = with_role(&spec.env, "coordinator");
        if let Some(n) = spec.max_tool_turns.filter(|&n| n > 0) {
            env.push((MAX_TOOL_TURNS_ENV.to_owned(), n.to_string()));
        }
        let (ext, _schema_guard) = if let Some(schema) = spec.json_schema.as_deref().filter(|s| !s.trim().is_empty()) {
            let ext_path = coordinator_ext_path(spec);
            ensure_ext(&ext_path, LOOM_COORDINATOR_EXT)?;
            let temp = SchemaTemp::write(spec, schema)?;
            env.push((SCHEMA_FILE_ENV.to_owned(), temp.0.to_string_lossy().into_owned()));
            (Some(ext_path), Some(temp))
        } else {
            (None, None)
        };
        let spawn = SpawnSpec { bin: self.bin_path()?, args: oneshot_argv_for_provider(spec, system.as_deref(), DEFAULT_PROVIDER, ext.as_deref()), cwd: Some(spec.cwd.clone()), env, path_env: None, env_remove: inherited_build_env_to_remove() };
        let Spawned { proc, mut stdin, stdout, stderr } = proc::spawn(&spawn)?;
        let cancel = Arc::new(OneshotCancel { proc: proc.clone(), cancelled: AtomicBool::new(false) });
        on_spawn(cancel.clone());
        let prompt = spec.prompt.clone();
        std::thread::spawn(move || {
            let _ = stdin.write_all(prompt.as_bytes());
            drop(stdin);
        });
        let (tx, rx) = mpsc::channel::<AgentEvent>();
        let handler = Handler { parser: PiParser::new(), shared: None };
        let reader = proc::pump(proc.clone(), stdout, stderr, Box::new(handler), Box::new(move |ev| drop(tx.send(ev))));
        let deadline = Instant::now() + Duration::from_secs(if spec.timeout_secs == 0 { 120 } else { spec.timeout_secs });
        let out = drain_oneshot_events(&rx, &proc, &cancel, deadline, sink);
        let _ = reader.join();
        Ok(out)
    }

    fn open(&self, spec: &SessionSpec, sink: EventSink) -> anyhow::Result<Box<dyn Session>> {
        match &spec.start {
            SessionStart::New(id) | SessionStart::Resume(id) => {
                if id.trim().is_empty() {
                    anyhow::bail!("SessionSpec.start has an empty session id");
                }
                let _ = std::fs::create_dir_all(session_dir(spec));
            }
            // A record file keeps its own id; the caller names it by path.
            SessionStart::File(_) => {}
        }
        // Best-effort: if the extension file cannot be written, still start the thread without it.
        let ext_path = worker_ext_path(spec);
        let ext = ensure_ext(&ext_path, LOOM_WORKER_EXT).ok().map(|()| ext_path);
        let mut env = with_role(&spec.env, "thread");
        if let Some(budget) = spec.max_budget_usd {
            env.push(("LOOM_MAX_BUDGET_USD".to_owned(), budget.to_string()));
        }
        let args = thread_argv_for_provider(spec, DEFAULT_PROVIDER, ext.as_deref());
        let parser = PiParser::new();
        let spawn = SpawnSpec { bin: self.bin_path()?, args, cwd: Some(spec.cwd.clone()), env, path_env: None, env_remove: inherited_build_env_to_remove() };
        let Spawned { proc, stdin, stdout, stderr } = proc::spawn(&spawn)?;
        let shared = Arc::new(Shared {
            stdin: Mutex::new(Some(stdin)),
            in_turn: AtomicBool::new(false),
            sent: AtomicU64::new(0),
            seq: AtomicU64::new(0),
            pending_questions: Mutex::new(HashSet::new()),
            pending_gates: Mutex::new(HashSet::new()),
            steers: Mutex::new(HashSet::new()),
        });
        // Learn the session id, active model + thinking levels, and cumulative cost before the first prompt.
        shared.write_line(&json!({"id": STATE_ID, "type": "get_state"}))?;
        shared.write_line(&json!({"id": LEVELS_ID, "type": "get_available_thinking_levels"}))?;
        shared.write_line(&json!({"id": STATS_ID, "type": "get_session_stats"}))?;
        let handler = Handler { parser, shared: Some(shared.clone()) };
        let handler = crate::archive::wrap_handler(Box::new(handler), spec.raw_log.as_deref());
        let reader = proc::pump(proc.clone(), stdout, stderr, handler, sink);
        Ok(Box::new(PiSession { proc, shared, reader: Some(reader), default_provider: DEFAULT_PROVIDER.to_owned() }))
    }
}

struct OneshotCancel {
    proc: Arc<Proc>,
    cancelled: AtomicBool,
}

impl Cancel for OneshotCancel {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.proc.terminate_async();
    }
}

struct Shared {
    stdin: Mutex<Option<ChildStdin>>,
    in_turn: AtomicBool,
    sent: AtomicU64,
    seq: AtomicU64,
    /// Open `AskUserQuestion` extension UI request ids waiting for an `extension_ui_response`.
    pending_questions: Mutex<HashSet<String>>,
    /// Open tool-gate extension UI request ids waiting for an `extension_ui_response`.
    pending_gates: Mutex<HashSet<String>>,
    /// Ids of prompts written with `streamingBehavior` whose response has not come yet. A run can
    /// settle between our check of `in_turn` and pi reading the line: pi then starts a run for
    /// it (`disposition: "started"`) instead of queueing it.
    steers: Mutex<HashSet<String>>,
}

impl Shared {
    fn write_line(&self, value: &Value) -> anyhow::Result<()> {
        let mut guard = self.stdin.lock().unwrap_or_else(|e| e.into_inner());
        let Some(stdin) = guard.as_mut() else { anyhow::bail!("session is closed") };
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        stdin.write_all(&line).and_then(|_| stdin.flush()).map_err(|e| anyhow::anyhow!("pi is not accepting input: {e}"))
    }
}

struct Handler {
    parser: PiParser,
    shared: Option<Arc<Shared>>,
}

fn reply_extension_ui_request(shared: &Shared, line: &str) {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    if v["type"] != "extension_ui_request" {
        return;
    }
    let Some(id) = v["id"].as_str().filter(|id| !id.is_empty()) else { return };
    // Loom's own extension requests with malformed JSON fail closed rather
    // than looking like a user skip or allow.
    let title = v["title"].as_str().unwrap_or("");
    let reply = if title.starts_with(QUESTION_SENTINEL) {
        json!({"type": "extension_ui_response", "id": id, "value": json!({"error": "Loom could not show the question."}).to_string()})
    } else if title.starts_with(TOOL_GATE_SENTINEL) {
        json!({"type": "extension_ui_response", "id": id, "value": json!({"allow": false, "reason": "Loom could not read the permission request."}).to_string()})
    } else {
        json!({"type": "extension_ui_response", "id": id, "cancelled": true})
    };
    let _ = shared.write_line(&reply);
}

fn sync_shared_events(shared: &Shared, line: &str, events: &[AgentEvent]) {
    for ev in events {
        match ev {
            AgentEvent::PermissionRequested { req, tool, .. } if tool == "AskUserQuestion" => {
                shared.pending_questions.lock().unwrap_or_else(|e| e.into_inner()).insert(req.clone());
            }
            AgentEvent::PermissionRequested { req, .. } => {
                shared.pending_gates.lock().unwrap_or_else(|e| e.into_inner()).insert(req.clone());
            }
            AgentEvent::TurnEnded { .. } => {
                shared.pending_questions.lock().unwrap_or_else(|e| e.into_inner()).clear();
                shared.pending_gates.lock().unwrap_or_else(|e| e.into_inner()).clear();
            }
            AgentEvent::Raw { .. } if line.contains("\"extension_ui_request\"") => {
                reply_extension_ui_request(shared, line);
            }
            AgentEvent::SessionStarted { .. }
            | AgentEvent::TurnStarted
            | AgentEvent::TextDelta { .. }
            | AgentEvent::ThinkingDelta { .. }
            | AgentEvent::StructuredReset
            | AgentEvent::StructuredDelta { .. }
            | AgentEvent::Message { .. }
            | AgentEvent::ToolStarted { .. }
            | AgentEvent::ToolOutput { .. }
            | AgentEvent::ToolFinished { .. }
            | AgentEvent::ApiRetry { .. }
            | AgentEvent::PermissionDenied { .. }
            | AgentEvent::MessageTaken { .. }
            | AgentEvent::ModelChanged { .. }
            | AgentEvent::CostProgress { .. }
            | AgentEvent::Exited { .. }
            | AgentEvent::Stderr { .. }
            | AgentEvent::Raw { .. } => {}
        }
    }
}

impl LineHandler for Handler {
    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        let mut events = self.parser.feed_line(line);
        if let Some(shared) = &self.shared {
            if line.contains("\"command\":\"prompt\"") && line.contains("\"type\":\"response\"") {
                let v: Value = serde_json::from_str(line).unwrap_or_default();
                let steered = v["id"].as_str().is_some_and(|id| shared.steers.lock().unwrap_or_else(|e| e.into_inner()).remove(id));
                if steered && v["success"] == true && v["data"]["disposition"] == "started" {
                    // Sent as a steer, but the run had already settled: it is a run of its own.
                    shared.sent.fetch_add(1, Ordering::SeqCst);
                    shared.in_turn.store(true, Ordering::SeqCst);
                    events.push(AgentEvent::MessageTaken { mid_turn: false });
                }
            }
            // `send` raises the flag the moment a prompt is written. Only a turn that actually
            // ended lowers it: pi answers the prompt command before its run starts, and a line
            // in that gap must not make the next message look like the start of a new run (pi
            // rejects a prompt without `streamingBehavior` while it is streaming).
            if self.parser.in_turn() {
                shared.in_turn.store(true, Ordering::SeqCst);
            } else if events.iter().any(|e| matches!(e, AgentEvent::TurnEnded { .. })) {
                shared.in_turn.store(false, Ordering::SeqCst);
            }
            sync_shared_events(shared, line, &events);
        }
        events
    }

    fn eof(&mut self, code: Option<i32>, stderr_tail: &[String]) -> Vec<AgentEvent> {
        let expecting = match &self.shared {
            Some(shared) => shared.sent.load(Ordering::SeqCst) > self.parser.turns_ended(),
            None => self.parser.turns_ended() == 0,
        };
        self.parser.finish(code, stderr_tail, expecting)
    }
}

pub struct PiSession {
    proc: Arc<Proc>,
    shared: Arc<Shared>,
    reader: Option<JoinHandle<()>>,
    default_provider: String,
}

impl Session for PiSession {
    fn send(&mut self, text: &str, mode: Delivery) -> anyhow::Result<Sent> {
        if !self.proc.is_alive() {
            anyhow::bail!("pi process has exited");
        }
        let n = self.shared.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let mut cmd = json!({"id": format!("loom-p-{n}"), "type": "prompt", "message": text});
        // Mid-run pi requires the caller to say how to queue the message. It then becomes part of
        // the same settled run, so it does not count as another expected turn.
        let sent = if self.shared.in_turn.load(Ordering::SeqCst) {
            cmd["streamingBehavior"] = json!(if mode == Delivery::FollowUp { "followUp" } else { "steer" });
            self.shared.steers.lock().unwrap_or_else(|e| e.into_inner()).insert(format!("loom-p-{n}"));
            Sent::Joined
        } else {
            self.shared.sent.fetch_add(1, Ordering::SeqCst);
            self.shared.in_turn.store(true, Ordering::SeqCst);
            Sent::Started
        };
        self.shared.write_line(&cmd).map(|()| sent)
    }

    fn answer_permission(&mut self, req: &str, decision: Decision) -> anyhow::Result<()> {
        if self.shared.pending_questions.lock().unwrap_or_else(|e| e.into_inner()).contains(req) {
            let value = match decision {
                Decision::Answer { answers } => json!({"answers": answers}).to_string(),
                Decision::Deny { message } => json!({"skipped": true, "message": message.as_deref().unwrap_or(DENIED)}).to_string(),
                Decision::Allow => anyhow::bail!("unexpected allow decision for AskUserQuestion"),
            };
            self.shared.pending_questions.lock().unwrap_or_else(|e| e.into_inner()).remove(req);
            return self.shared.write_line(&json!({"type": "extension_ui_response", "id": req, "value": value}));
        }
        if self.shared.pending_gates.lock().unwrap_or_else(|e| e.into_inner()).contains(req) {
            let value = match decision {
                Decision::Allow => json!({"allow": true}).to_string(),
                Decision::Deny { message } => json!({"allow": false, "reason": message.as_deref().unwrap_or(DENIED)}).to_string(),
                Decision::Answer { .. } => anyhow::bail!("unexpected answer decision for tool permission gate"),
            };
            self.shared.pending_gates.lock().unwrap_or_else(|e| e.into_inner()).remove(req);
            return self.shared.write_line(&json!({"type": "extension_ui_response", "id": req, "value": value}));
        }
        anyhow::bail!("This request is no longer open.");
    }

    fn interrupt(&mut self) -> anyhow::Result<()> {
        let n = self.shared.seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.write_line(&json!({"id": format!("loom-abort-{n}"), "type": "abort"}))
    }

    fn close(&mut self) {
        // Closing stdin asks pi for an orderly shutdown.
        self.shared.stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
        if self.proc.wait_timeout(Duration::from_secs(5)).is_none() {
            self.proc.terminate();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }

    fn pgid(&self) -> i32 {
        self.proc.pgid()
    }

    fn is_alive(&mut self) -> bool {
        self.proc.is_alive()
    }

    fn set_model(&mut self, model: &str) -> anyhow::Result<()> {
        if !self.proc.is_alive() {
            anyhow::bail!("pi process has exited");
        }
        let full = model_arg_for_provider(model, &self.default_provider).ok_or_else(|| anyhow::anyhow!("empty model"))?;
        let (provider, model_id) = full.split_once('/').unwrap_or((&self.default_provider, &full));
        let n = self.shared.seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.write_line(&json!({"id": format!("loom-model-{n}"), "type": "set_model", "provider": provider, "modelId": model_id}))?;
        self.shared.write_line(&json!({"id": format!("loom-levels-{n}"), "type": "get_available_thinking_levels"}))
    }

    fn set_thinking_level(&mut self, level: Effort) -> anyhow::Result<()> {
        if !self.proc.is_alive() {
            anyhow::bail!("pi process has exited");
        }
        let n = self.shared.seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.write_line(&json!({"id": format!("loom-thinking-{n}"), "type": "set_thinking_level", "level": level.as_str()}))
    }
}

impl Drop for PiSession {
    fn drop(&mut self) {
        self.shared.stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.proc.terminate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread_argv(spec: &SessionSpec) -> Vec<String> {
        thread_argv_for_provider(spec, "anthropic", Some(&worker_ext_path(spec)))
    }

    fn oneshot_argv(spec: &Oneshot, system_prompt: Option<&str>) -> Vec<String> {
        let ext = spec.json_schema.as_deref().filter(|s| !s.trim().is_empty()).map(|_| coordinator_ext_path(spec));
        oneshot_argv_for_provider(spec, system_prompt, "anthropic", ext.as_deref())
    }

    fn parse_models(list_models_output: &str) -> Vec<String> {
        parse_models_with_thinking(list_models_output).0
    }

    fn feed(p: &mut PiParser, lines: &[&str]) -> Vec<AgentEvent> {
        lines.iter().flat_map(|l| p.feed_line(l)).collect()
    }

    #[test]
    fn a_plain_turn_maps_to_started_deltas_message_usage_end() {
        let mut p = PiParser::new();
        let evs = feed(&mut p, &[
            r#"{"id":"loom-state","type":"response","command":"get_state","success":true,"data":{"model":{"id":"claude-haiku-5-5","contextWindow":1000000},"sessionId":"t-0001","sessionFile":"/x/s.jsonl"}}"#,
            r#"{"id":"loom-stats","type":"response","command":"get_session_stats","success":true,"data":{"cost":0.5}}"#,
            r#"{"id":"loom-p-1","type":"response","command":"prompt","success":true,"data":{"disposition":"started"}}"#,
            r#"{"type":"agent_start"}"#,
            r#"{"type":"turn_start"}"#,
            r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"PO"}}"#,
            r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"NG"}}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"PONG"}],"model":"claude-haiku-5-5","usage":{"input":4,"output":5,"cacheRead":0,"cacheWrite":1915,"cost":{"total":0.25}},"stopReason":"stop"}}"#,
            r#"{"type":"agent_end","messages":[],"willRetry":false}"#,
            r#"{"type":"agent_settled","aborted":false}"#,
        ]);
        assert_eq!(evs[0], AgentEvent::SessionStarted { native_id: "t-0001".into(), model: "claude-haiku-5-5".into() });
        assert!(matches!(&evs[1], AgentEvent::ModelChanged { model, .. } if model == "claude-haiku-5-5"));
        assert_eq!(evs[2], AgentEvent::TurnStarted);
        assert_eq!(evs[3], AgentEvent::TextDelta { block: 0, text: "PO".into() });
        assert!(matches!(&evs[5], AgentEvent::Message { blocks } if blocks == &vec![Block::Text { text: "PONG".into() }]));
        assert_eq!(evs[6], AgentEvent::CostProgress { cost_total_usd: 0.75 });
        let AgentEvent::TurnEnded { reason, final_text, structured, usage: Some(u) } = &evs[7] else { panic!("{:?}", evs[7]) };
        assert_eq!((reason, final_text.as_str(), structured), (&EndReason::Completed, "PONG", &None));
        assert_eq!((u.input, u.output, u.cache_write), (4, 5, 1915));
        // Cumulative for the session: the 0.5 it had before this process plus this message.
        assert_eq!(u.cost_total_usd, Some(0.75));
        assert_eq!(p.turns_ended(), 1);
        assert!(!p.in_turn());
    }

    #[test]
    fn tools_abort_errors_and_rejections() {
        let mut p = PiParser::new();
        let evs = feed(&mut p, &[
            r#"{"type":"agent_start"}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"toolCall","id":"c1","name":"bash","arguments":{"command":"ls"}}],"usage":{"input":1,"output":1},"stopReason":"toolUse"}}"#,
            r#"{"type":"tool_execution_start","toolCallId":"c1","toolName":"bash","args":{"command":"ls"}}"#,
            r#"{"type":"tool_execution_end","toolCallId":"c1","toolName":"bash","result":{"content":[{"type":"text","text":"a.txt"}]},"isError":false}"#,
            r#"{"type":"agent_settled","aborted":true}"#,
        ]);
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == "bash")));
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolFinished { excerpt, is_error: false, .. } if excerpt == "a.txt")));
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Interrupted, .. })));

        let evs = feed(&mut p, &[
            r#"{"type":"agent_start"}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[],"usage":{},"stopReason":"error","errorMessage":"529 overloaded"}}"#,
            r#"{"type":"agent_settled","aborted":false}"#,
        ]);
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Error(e), .. }) if e == "529 overloaded"));

        let evs = feed(&mut p, &[r#"{"id":"loom-p-9","type":"response","command":"prompt","success":false,"error":"No model selected"}"#]);
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Error(e), .. }) if e == "No model selected"));
        assert!(matches!(p.feed_line("not json").as_slice(), [AgentEvent::Raw { .. }]));
        assert!(matches!(p.feed_line(r#"{"type":"brand_new_event"}"#).as_slice(), [AgentEvent::Raw { .. }]));
    }

    #[test]
    fn a_process_that_dies_mid_turn_ends_the_turn_with_an_error() {
        let mut p = PiParser::new();
        feed(&mut p, &[r#"{"type":"agent_start"}"#]);
        let evs = p.finish(Some(1), &["boom".to_owned()], false);
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Error(e), .. }) if e.contains("boom")));
        assert!(p.finish(Some(0), &[], false).is_empty(), "an idle exit is silent");
    }

    #[test]
    fn an_api_retry_names_only_a_status_that_is_written_as_one() {
        let retry = |msg: &str| {
            let mut p = PiParser::new();
            let line = json!({"type": "auto_retry_start", "attempt": 1, "maxAttempts": 3, "delayMs": 2000, "errorMessage": msg}).to_string();
            p.feed_line(&line).into_iter().find_map(|e| if let AgentEvent::ApiRetry { status } = e { Some(status) } else { None }).expect("an ApiRetry")
        };
        assert_eq!(retry(r#"529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#), Some(529));
        assert_eq!(retry("429 status code (no body)"), Some(429));
        assert_eq!(retry("OpenAI (503): upstream connect error"), Some(503));
        // The first status written as one, not the first of a list found anywhere: `5000` holds `500`.
        assert_eq!(retry(r#"529 {"type":"error"} after 5000 ms"#), Some(529));
        // A request id, an address or a byte count is not a status.
        assert_eq!(retry("Connection error: request req_011CX429aBc failed"), None);
        assert_eq!(retry("connect ECONNREFUSED 10.0.0.5:5290"), None);
        assert_eq!(retry("terminated after 529 bytes"), None);
        assert_eq!(retry("fetch failed"), None);
    }

    #[test]
    fn argv_for_threads_and_one_shots() {
        let spec = SessionSpec { start: SessionStart::Resume("abc".into()), cwd: "/w".into(), model: "haiku".into(), effort: Some(Effort::Low), brief_file: Some("/t/t-0001/brief.md".into()), name: "Demo/t-0001".into(), ..SessionSpec::default() };
        let a = thread_argv(&spec);
        let has = |x: &str, y: &str| a.windows(2).any(|w| w[0] == x && w[1] == y);
        assert!(has("--mode", "rpc") && has("--session-id", "abc") && has("--session-dir", "/t/t-0001/pi-sessions"));
        assert!(has("--model", "anthropic/claude-haiku-5-5") && has("--thinking", "low") && has("--append-system-prompt", "/t/t-0001/brief.md"));
        assert!(has("--extension", "/t/t-0001/pi-extensions/loom-worker.mjs"));
        let o = oneshot_argv(&Oneshot { model: "openai/gpt-x".into(), effort: Effort::parse("weird"), tools: vec![], ..Oneshot::default() }, Some("SYS"));
        assert!(o.contains(&"--no-tools".to_owned()) && o.contains(&"--no-session".to_owned()));
        assert!(o.windows(2).any(|w| w[0] == "--model" && w[1] == "openai/gpt-x") && !o.contains(&"--thinking".to_owned()));
        // Structured one-shot with read-only tools maps Read/Glob/Grep -> read,find,grep,ls,loom_respond.
        let coord = oneshot_argv(&Oneshot {
            system_prompt_file: Some("/p/coordinator/system.md".into()),
            json_schema: Some(r#"{"type":"object"}"#.into()),
            tools: vec!["Read".into(), "Glob".into(), "Grep".into()],
            ..Oneshot::default()
        }, Some("SYS"));
        assert!(coord.windows(2).any(|w| w[0] == "--tools" && w[1] == "read,find,grep,ls,loom_respond"), "{coord:?}");
        assert!(coord.windows(2).any(|w| w[0] == "--extension" && w[1] == "/p/coordinator/pi-extensions/loom-coordinator.mjs"), "{coord:?}");
        // Advisor review one-shot maps Read/Grep -> read,grep,ls,loom_respond (with schema) and read,grep,ls (without).
        let advisor = oneshot_argv(&Oneshot {
            system_prompt_file: Some("/p/t-0001/advisor/system.md".into()),
            json_schema: Some(r#"{"type":"object"}"#.into()),
            tools: vec!["Read".into(), "Grep".into()],
            ..Oneshot::default()
        }, Some("SYS"));
        assert!(advisor.windows(2).any(|w| w[0] == "--tools" && w[1] == "read,grep,ls,loom_respond"), "{advisor:?}");
        let advisor_plain = oneshot_argv(&Oneshot {
            tools: vec!["Read".into(), "Grep".into()],
            ..Oneshot::default()
        }, Some("SYS"));
        assert!(advisor_plain.windows(2).any(|w| w[0] == "--tools" && w[1] == "read,grep,ls"), "{advisor_plain:?}");
        // Structured one-shot with no built-in tools uses --no-builtin-tools (NOT --no-tools).
        let schema_only = oneshot_argv(&Oneshot {
            system_prompt_file: Some("/p/coordinator/curate.md".into()),
            json_schema: Some(r#"{"type":"object"}"#.into()),
            tools: vec![],
            ..Oneshot::default()
        }, Some("SYS"));
        assert!(schema_only.contains(&"--no-builtin-tools".to_owned()) && !schema_only.contains(&"--no-tools".to_owned()), "{schema_only:?}");
        assert!(schema_only.windows(2).any(|w| w[0] == "--extension" && w[1] == "/p/coordinator/pi-extensions/loom-coordinator.mjs"), "{schema_only:?}");
        assert_eq!(model_arg_for_provider("", "anthropic"), None);
        assert_eq!(model_arg_for_provider("haiku", "anthropic").as_deref(), Some("anthropic/claude-haiku-5-5"));
        assert_eq!(model_arg_for_provider("anthropic/claude-opus-5-5", "anthropic").as_deref(), Some("anthropic/claude-opus-5-5"));
        assert_eq!(model_arg_for_provider("anthropic/claude-opus-5-5", "anthropic").as_deref(), Some("anthropic/claude-opus-5-5"));
        assert_eq!(model_arg_for_provider("openai/gpt-x", "anthropic").as_deref(), Some("openai/gpt-x"));
    }

    #[test]
    fn non_structured_toolcall_deltas_emit_keepalive_raw() {
        let mut p = PiParser::default();
        let evs = p.feed_line(r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"toolcall_delta","contentIndex":1,"delta":"{\"path\":\"a.py\"}"}}"#);
        assert!(matches!(evs.as_slice(), [AgentEvent::Raw { line }] if line.is_empty()), "{evs:?}");
    }

    #[test]
    fn a_missing_binary_reports_not_installed() {
        let pi = Pi::from_resolved(None);
        assert_eq!(pi.probe().problems, vec!["not installed".to_string()]);
        assert!(pi.open(&SessionSpec { start: SessionStart::New("x".into()), ..SessionSpec::default() }, Box::new(|_| {})).is_err());
    }

    #[test]
    fn tool_gate_holds_tool_started_until_approved_and_suppresses_denied() {
        let mut p = PiParser::new();
        // 1. Gated tool_execution_start is held, not emitted yet.
        let evs = feed(&mut p, &[
            r#"{"type":"agent_start"}"#,
            r#"{"type":"tool_execution_start","toolCallId":"c1","toolName":"bash","args":{"command":"cargo test"}}"#,
        ]);
        assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { .. })), "pending tool must not show as running: {evs:?}");
        // 2. Gate request emits PermissionRequested (still no ToolStarted).
        let evs = feed(&mut p, &[
            r#"{"type":"extension_ui_request","id":"gate-1","method":"input","title":"__loom_tool_gate__:{\"toolCallId\":\"c1\",\"toolName\":\"bash\",\"input\":{\"command\":\"cargo test\"},\"cwd\":\"/w\"}"}"#,
        ]);
        assert_eq!(evs.len(), 1);
        assert!(matches!(&evs[0], AgentEvent::PermissionRequested { req, tool, input, .. } if req == "gate-1" && tool == "bash" && input["command"] == "cargo test"));
        // 3. Approval status flushes the buffered ToolStarted immediately (before tool_execution_end).
        let evs = feed(&mut p, &[
            r#"{"type":"extension_ui_request","id":"st-1","method":"setStatus","statusKey":"__loom_tool_approved__","statusText":"c1"}"#,
        ]);
        assert_eq!(evs.len(), 1);
        assert!(matches!(&evs[0], AgentEvent::ToolStarted { id, name, .. } if id == "c1" && name == "bash"));
        // 4. Denied tool never emits ToolStarted or ToolFinished.
        let evs = feed(&mut p, &[
            r#"{"type":"tool_execution_start","toolCallId":"c2","toolName":"bash","args":{"command":"rm -rf /tmp/x"}}"#,
            r#"{"type":"extension_ui_request","id":"gate-2","method":"input","title":"__loom_tool_gate__:{\"toolCallId\":\"c2\",\"toolName\":\"bash\",\"input\":{\"command\":\"rm -rf /tmp/x\"},\"cwd\":\"/w\"}"}"#,
            r#"{"type":"extension_ui_request","id":"st-2","method":"setStatus","statusKey":"__loom_tool_denied__","statusText":"c2"}"#,
            r#"{"type":"tool_execution_end","toolCallId":"c2","toolName":"bash","result":{"content":[{"type":"text","text":"Denied"}]},"isError":true}"#,
        ]);
        assert_eq!(evs.len(), 1, "denied tool emits only PermissionRequested: {evs:?}");
        assert!(matches!(&evs[0], AgentEvent::PermissionRequested { req, .. } if req == "gate-2"));
        // 5. Ungated Loom tools (TodoWrite) emit ToolStarted immediately.
        let evs = feed(&mut p, &[
            r#"{"type":"tool_execution_start","toolCallId":"c3","toolName":"TodoWrite","args":{"todos":[{"content":"Run tests","activeForm":"Running tests","status":"in_progress"}]}}"#,
        ]);
        assert!(matches!(evs.as_slice(), [AgentEvent::ToolStarted { id, name, .. }] if id == "c3" && name == "TodoWrite"));
    }

    /// Anthropic and Gemini ids in their public forms, with the label each must get.
    const REAL_MODELS: [(&str, &str); 26] = [
        ("anthropic/claude-haiku-4-5-20251001", "Claude Haiku 4.5"),
        ("anthropic/claude-haiku-5-5", "Claude Haiku 5.5"),
        ("anthropic/claude-opus-4-1-20250805", "Claude Opus 4.1"),
        ("anthropic/claude-opus-4-5-20251101", "Claude Opus 4.5"),
        ("anthropic/claude-opus-4-6", "Claude Opus 4.6"),
        ("anthropic/claude-opus-4-7", "Claude Opus 4.7"),
        ("anthropic/claude-opus-4-8", "Claude Opus 4.8"),
        ("anthropic/claude-opus-5", "Claude Opus 5"),
        ("anthropic/claude-opus-5-5", "Claude Opus 5.5"),
        ("anthropic/claude-sonnet-4-6", "Claude Sonnet 4.6"),
        ("anthropic/claude-sonnet-5", "Claude Sonnet 5"),
        ("anthropic/claude-sonnet-5-5", "Claude Sonnet 5.5"),
        ("google/gemini-2.5-flash", "Gemini 2.5 Flash"),
        ("google/gemini-2.5-flash-lite", "Gemini 2.5 Flash Lite"),
        ("google/gemini-2.5-pro", "Gemini 2.5 Pro"),
        ("google/gemini-3-flash-preview", "Gemini 3 Flash Preview"),
        ("google/gemini-3.1-flash-lite", "Gemini 3.1 Flash Lite"),
        ("google/gemini-3.1-pro-preview", "Gemini 3.1 Pro Preview"),
        ("google/gemini-3.5-flash", "Gemini 3.5 Flash"),
        ("google/gemini-3.5-flash-lite", "Gemini 3.5 Flash Lite"),
        ("google/gemini-3.7-flash", "Gemini 3.7 Flash"),
        ("google/gemini-3.8-flash", "Gemini 3.8 Flash"),
        ("google/gemini-4-argon", "Gemini 4 Argon"),
        ("google/gemini-4-carbon", "Gemini 4 Carbon"),
        ("google/gemini-4-hydrogen", "Gemini 4 Hydrogen"),
        ("google/gemini-4-neon", "Gemini 4 Neon"),
    ];

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn every_real_model_gets_a_clean_label() {
        for (raw, want) in REAL_MODELS {
            assert_eq!(model_display(raw), want, "{raw}");
        }
        let raws: Vec<String> = REAL_MODELS.iter().map(|(r, _)| (*r).to_owned()).collect();
        let want: Vec<&str> = REAL_MODELS.iter().map(|(_, l)| *l).collect();
        assert_eq!(model_labels(&raws), want, "no two real ids share a label, so none is qualified");
    }

    #[test]
    fn label_forms_the_real_ids_do_not_cover() {
        // The Bedrock namespace, a plain provider, an older name with the version first, other
        // trailing versions and dates, and a `-latest` alias.
        for (raw, want) in [
            ("amazon-bedrock/anthropic.claude-opus-5-5", "Claude Opus 5.5"),
            ("amazon-bedrock/anthropic.claude-haiku-4-5-20251001-v1:0", "Claude Haiku 4.5"),
            ("anthropic/claude-sonnet-4-5", "Claude Sonnet 4.5"),
            ("anthropic/claude-3-5-sonnet-20241022", "Claude 3.5 Sonnet"),
            ("amazon-bedrock/claude-3-opus-20240229-v2:0", "Claude 3 Opus"),
            ("google/gemini-2.0-flash-001", "Gemini 2.0 Flash 001"),
            ("google/gemini-pro-latest", "Gemini Pro Latest"),
            ("google/gemini-4-argon-preview", "Gemini 4 Argon Preview"),
        ] {
            assert_eq!(model_display(raw), want, "{raw}");
        }
        // Loom's own aliases and ids with no provider are shown as they are.
        for alias in ["opus", "sonnet", "haiku", "fable", "claude-opus-5-5", ""] {
            assert_eq!(model_display(alias), alias);
        }
    }

    #[test]
    fn labels_that_would_collide_are_told_apart() {
        // Two snapshots of one model: the date tells them apart.
        let l = model_labels(&ids(&["amazon-bedrock/claude-opus-4-5-20251101-v1:0", "amazon-bedrock/claude-opus-4-5-20251201-v1:0", "google/gemini-4-neon"]));
        assert_eq!(l, ["Claude Opus 4.5 (2025-11-01)", "Claude Opus 4.5 (2025-12-01)", "Gemini 4 Neon"]);
        // The same date, two versions: the version is added.
        let l = model_labels(&ids(&["amazon-bedrock/claude-opus-4-5-20251101-v1:0", "amazon-bedrock/claude-opus-4-5-20251101-v2:0"]));
        assert_eq!(l, ["Claude Opus 4.5 (2025-11-01, v1:0)", "Claude Opus 4.5 (2025-11-01, v2:0)"]);
        // One model from two pi providers: the provider tells them apart.
        let l = model_labels(&ids(&["anthropic/claude-opus-5-5", "amazon-bedrock/claude-opus-5-5", "anthropic/claude-haiku-5-5"]));
        assert_eq!(l, ["Claude Opus 5.5 (anthropic)", "Claude Opus 5.5 (amazon-bedrock)", "Claude Haiku 5.5"]);
        // A dated and an undated id of one model: both stay different.
        let l = model_labels(&ids(&["anthropic/claude-opus-4-5", "amazon-bedrock/claude-opus-4-5-20251101-v1:0"]));
        assert_eq!(l.len(), 2);
        assert_ne!(l[0], l[1]);
        // Nothing left to tell them apart: the raw ids are shown, so the labels still differ.
        let l = model_labels(&ids(&["amazon-bedrock/anthropic.claude-opus-5-5", "amazon-bedrock/claude-opus-5-5"]));
        assert_eq!(l, ["amazon-bedrock/anthropic.claude-opus-5-5", "amazon-bedrock/claude-opus-5-5"]);
    }

    #[test]
    fn labels_are_always_unique_and_in_order() {
        // Every id above, plus a namespaced twin of each Claude id.
        let mut all: Vec<String> = Vec::new();
        for (raw, _) in REAL_MODELS {
            all.push(raw.to_owned());
            if let Some(rest) = raw.strip_prefix("anthropic/") {
                all.push(format!("amazon-bedrock/anthropic.{rest}"));
            }
        }
        all.push("amazon-bedrock/claude-opus-5-5".to_owned());
        all.push("amazon-bedrock/claude-opus-4-5-20251101-v1:0".to_owned());
        let labels = model_labels(&all);
        assert_eq!(labels.len(), all.len());
        for (i, l) in labels.iter().enumerate() {
            assert!(!labels[..i].contains(l), "duplicate label {l:?}");
            assert!(!l.is_empty());
        }
        assert!(model_labels(&[]).is_empty());
        assert_eq!(model_labels(&ids(&["opus", "haiku"])), ["opus", "haiku"]);
    }

    #[test]
    fn model_list_keeps_only_claude_and_gemini() {
        let out = "provider         model                        context  max-out  thinking  images\n\
                   mistral          mistral-large-latest         131K     16K      yes       no\n\
                   amazon-bedrock   anthropic.claude-opus-5-5    1M       128K     yes       yes\n\
                   anthropic        claude-opus-5-5              1M       128K     yes       yes\n\
                   amazon-bedrock   claude-opus-5-5              1M       128K     yes       yes\n\
                   google           gemini-4-argon               1M       64K      yes       yes\n\
                   zai              glm-5.3                      200K     8K       yes       no\n\
                   \n";
        assert_eq!(parse_models(out), ["anthropic/claude-opus-5-5", "amazon-bedrock/claude-opus-5-5", "google/gemini-4-argon"]);
        assert!(parse_models("provider model\n").is_empty() && parse_models("").is_empty());
        assert!(is_wanted_model("claude-haiku-5-5") && is_wanted_model("gemini-3.5-flash") && !is_wanted_model("anthropic.claude-haiku-5-5") && !is_wanted_model("codestral-latest"));
    }

    #[test]
    fn parse_pi_version_skips_npm_postinstall_lines_and_picks_semver() {
        let noisy = "\n> @earendil-works/pi-coding-agent@1.8.0-beta.3 postinstall\n> node scripts/postinstall.js\n1.8.0-beta.3\n";
        assert_eq!(parse_pi_version(noisy).as_deref(), Some("1.8.0-beta.3"));
        assert_eq!(parse_pi_version("1.7.0\n").as_deref(), Some("1.7.0"));
        assert_eq!(parse_pi_version("v2.3.4+build.9\n").as_deref(), Some("v2.3.4+build.9"));
        assert_eq!(parse_pi_version("Notice: update available\n1.8.0-beta.3\n").as_deref(), Some("1.8.0-beta.3"));
        assert_eq!(parse_pi_version("custom-dev-build\n").as_deref(), Some("custom-dev-build"));
        assert_eq!(parse_pi_version("  \n> npm lifecycle only\n"), None);
    }

    #[test]
    fn parses_real_captured_pi_question_extension_ui_requests() {
        let capture = include_str!("../../../fixtures/pi/pi-1.7.0-rpc-question.capture.txt");
        let mut p = PiParser::new();
        let mut evs = Vec::new();
        for line in capture.lines() {
            if let Some(json_line) = line.strip_prefix("<< ") {
                evs.extend(p.feed_line(json_line));
            }
        }
        // Fire-and-forget setStatus lines are ignored silently; the two AskUserQuestion requests
        // become PermissionRequested events with their full questions payloads.
        assert_eq!(evs.len(), 2, "{evs:?}");
        let AgentEvent::PermissionRequested { req, tool, input } = &evs[0] else {
            panic!("unexpected: {:?}", evs[0]);
        };
        assert_eq!(req, "6ad516ed-5655-414b-b14f-eef27faa103a");
        assert_eq!(tool, "AskUserQuestion");
        assert_eq!(input["questions"][0]["header"], "Colour");
        assert_eq!(input["questions"][0]["options"].as_array().unwrap().len(), 2);

        let AgentEvent::PermissionRequested { req, tool, input } = &evs[1] else {
            panic!("unexpected: {:?}", evs[1]);
        };
        assert_eq!(req, "3769dc65-d1a8-4158-8720-a35238d1f09a");
        assert_eq!(tool, "AskUserQuestion");
        assert_eq!(input["questions"][0]["options"][0]["destructive"], true);
        // A blocking dialog from another extension surfaces as Raw so Handler::line auto-cancels it.
        let other = p.feed_line(r#"{"type":"extension_ui_request","id":"ext-9","method":"confirm","title":"Sure?"}"#);
        assert!(matches!(other.as_slice(), [AgentEvent::Raw { .. }]), "{other:?}");
        // Fire-and-forget notify produces nothing.
        assert!(p.feed_line(r#"{"type":"extension_ui_request","id":"n-1","method":"notify","message":"hi"}"#).is_empty());
    }

    /// A [`Handler`] for a stand-in pi (`/bin/sh -c script`) that is never pumped, with a short
    /// startup-question grace.
    fn handler_over(script: &str) -> (Handler, Arc<Proc>) {
        let Spawned { proc, stdin, .. } = proc::spawn(&SpawnSpec { bin: PathBuf::from("/bin/sh"), args: vec!["-c".into(), script.into()], path_env: Some("/usr/bin:/bin".into()), ..Default::default() }).unwrap();
        let shared = Arc::new(Shared {
            stdin: Mutex::new(Some(stdin)),
            in_turn: AtomicBool::new(false),
            sent: AtomicU64::new(1),
            seq: AtomicU64::new(0),
            pending_questions: Mutex::new(HashSet::new()),
            pending_gates: Mutex::new(HashSet::new()),
            steers: Mutex::new(HashSet::new()),
        });
        (Handler { parser: PiParser::new(), shared: Some(shared) }, proc)
    }

    #[test]
    fn a_steer_that_reaches_pi_after_its_run_settled_is_a_run_of_its_own() {
        let (mut h, proc) = handler_over("cat > /dev/null");
        let shared = h.shared.clone().unwrap();
        shared.steers.lock().unwrap().extend(["loom-p-2".to_owned(), "loom-p-3".to_owned()]);
        // Folded into the run in flight: nothing more to say.
        let out = h.line(r#"{"id":"loom-p-2","type":"response","command":"prompt","success":true,"data":{"disposition":"queued"}}"#);
        assert!(!out.iter().any(|e| matches!(e, AgentEvent::MessageTaken { .. })), "{out:?}");
        // The run had settled before pi read it: pi starts a run, which Loom now expects.
        h.line(r#"{"type":"agent_settled","aborted":false}"#);
        let out = h.line(r#"{"id":"loom-p-3","type":"response","command":"prompt","success":true,"data":{"disposition":"started"}}"#);
        assert_eq!(out, vec![AgentEvent::MessageTaken { mid_turn: false }]);
        assert_eq!(shared.sent.load(Ordering::SeqCst), 2);
        assert!(shared.in_turn.load(Ordering::SeqCst), "a message written now must be a steer");
        assert!(shared.steers.lock().unwrap().is_empty());
        // A plain prompt that starts a run was already counted when it was written.
        let out = h.line(r#"{"id":"loom-p-4","type":"response","command":"prompt","success":true,"data":{"disposition":"started"}}"#);
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(shared.sent.load(Ordering::SeqCst), 2);
        proc.terminate();
    }

    #[test]
    fn parses_real_captured_pi_tool_gate_and_task_create() {
        let capture = include_str!("../../../fixtures/pi/pi-1.7.0-rpc-tool-gate.capture.txt");
        let mut p = PiParser::new();
        let mut evs = Vec::new();
        for line in capture.lines() {
            if let Some(json_line) = line.strip_prefix("<< ") {
                evs.extend(p.feed_line(json_line));
            }
        }
        // The captured TaskCreate call needs no permission: ToolStarted, no PermissionRequested.
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == "TaskCreate")), "{evs:?}");
        assert!(!evs.iter().any(|e| matches!(e, AgentEvent::PermissionRequested { tool, .. } if tool == "TaskCreate")));

        // Allowed bash: PermissionRequested arrives strictly before ToolStarted, then ToolFinished with ALLOWED_OK.
        let pos_allow_perm = evs.iter().position(|e| matches!(e, AgentEvent::PermissionRequested { tool, input, .. } if tool == "bash" && input["command"] == "echo ALLOWED_OK")).expect("allow perm");
        let pos_allow_start = evs.iter().position(|e| matches!(e, AgentEvent::ToolStarted { name, input, .. } if name == "bash" && input["command"] == "echo ALLOWED_OK")).expect("allow start");
        let pos_allow_end = evs.iter().position(|e| matches!(e, AgentEvent::ToolFinished { is_error: false, excerpt, .. } if excerpt.contains("ALLOWED_OK"))).expect("allow end");
        assert!(pos_allow_perm < pos_allow_start && pos_allow_start < pos_allow_end, "{pos_allow_perm} < {pos_allow_start} < {pos_allow_end}");

        // Denied bash: PermissionRequested arrives, but neither ToolStarted nor ToolFinished is emitted.
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::PermissionRequested { tool, input, .. } if tool == "bash" && input["command"] == "echo SHOULD_BLOCK")));
        assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { input, .. } if input["command"] == "echo SHOULD_BLOCK")));
        assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolFinished { excerpt, .. } if excerpt.contains("Blocked by capture test"))));

        // Final turn ends cleanly with DONE.
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text == "DONE"));
    }

    #[test]
    fn parses_real_captured_pi_coordinator_neon_and_opus_streams() {
        for (tag, capture, want_say) in [
            ("neon", include_str!("../../../fixtures/pi/pi-1.7.0-json-coordinator-neon.capture.txt"), "tangerine"),
            ("opus", include_str!("../../../fixtures/pi/pi-1.7.0-json-coordinator-opus.capture.txt"), "tangerine"),
        ] {
            let mut p = PiParser::new();
            let mut evs = Vec::new();
            for line in capture.lines() {
                if !line.trim_start().starts_with('#') {
                    evs.extend(p.feed_line(line));
                }
            }
            // Emits StructuredReset + StructuredDelta chunks for loom_respond.
            assert!(evs.iter().any(|e| matches!(e, AgentEvent::StructuredReset)), "{tag}: missing StructuredReset");
            let streamed: String = evs.iter().filter_map(|e| if let AgentEvent::StructuredDelta { partial_json } = e { Some(partial_json.as_str()) } else { None }).collect();
            assert!(streamed.contains(want_say), "{tag}: streamed={streamed:?}");
            // Never surfaces loom_respond as a visible tool call; read tool still runs normally.
            assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == "read")), "{tag}");
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == STRUCTURED_TOOL)), "{tag}");
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolFinished { excerpt, .. } if excerpt.contains("Response recorded"))), "{tag}");
            // Completes cleanly despite loom_respond's terminate: true (isError: true) result.
            match evs.last() {
                Some(AgentEvent::TurnEnded { reason: EndReason::Completed, structured: Some(v), .. }) => {
                    assert!(v["say"].as_str().unwrap_or("").contains(want_say), "{tag}: {v}");
                    assert_eq!(v["actions"], json!([]));
                }
                other => panic!("{tag}: unexpected TurnEnded: {other:?}"),
            }
        }
    }

    #[test]
    fn repeated_loom_respond_resets_stream_and_keeps_last_structured_value() {
        let mut p = PiParser::new();
        let evs = feed(&mut p, &[
            r#"{"type":"agent_start"}"#,
            r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"toolcall_start","contentIndex":0,"id":"c1","toolName":"loom_respond"}}"#,
            r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"toolcall_delta","contentIndex":0,"delta":"{\"say\":\"bad\""}}"#,
            r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"toolcall_end","contentIndex":0,"toolCall":{"type":"toolCall","id":"c1","name":"loom_respond","arguments":{"say":"bad"}}}}"#,
            r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"toolcall_start","contentIndex":0,"id":"c2","toolName":"loom_respond"}}"#,
            r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"toolcall_delta","contentIndex":0,"delta":"{\"say\":\"good\",\"actions\":[]}"}}"#,
            r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"toolcall_end","contentIndex":0,"toolCall":{"type":"toolCall","id":"c2","name":"loom_respond","arguments":{"say":"good","actions":[]}}}}"#,
            r#"{"type":"agent_settled","aborted":false}"#,
        ]);
        let resets = evs.iter().filter(|e| matches!(e, AgentEvent::StructuredReset)).count();
        assert_eq!(resets, 2, "{evs:?}");
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, structured: Some(v), .. }) if v["say"] == "good"));
    }

    #[test]
    fn supported_thinking_levels_matches_pi_ai_rules() {
        assert_eq!(supported_thinking_levels(&json!({"reasoning": false})), vec!["off"]);
        assert_eq!(
            supported_thinking_levels(&json!({"reasoning": true, "thinkingLevelMap": {"xhigh": "xhigh", "max": "max"}})),
            vec!["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        );
        assert_eq!(
            supported_thinking_levels(&json!({"reasoning": true, "thinkingLevelMap": {"off": null, "xhigh": "xhigh", "max": "max"}})),
            vec!["minimal", "low", "medium", "high", "xhigh", "max"]
        );
        assert_eq!(
            supported_thinking_levels(&json!({"reasoning": true, "thinkingLevelMap": {"off": null, "minimal": null, "low": "low", "medium": "medium", "high": "high", "xhigh": "high", "max": null}})),
            vec!["low", "medium", "high", "xhigh"]
        );
        assert_eq!(
            supported_thinking_levels(&json!({"reasoning": true})),
            vec!["off", "minimal", "low", "medium", "high"]
        );
    }

    #[test]
    fn retry_after_status_populates_usage_limit_resets_at() {
        let mut p = PiParser::new();
        let evs = feed(&mut p, &[
            r#"{"type":"agent_start"}"#,
            r#"{"type":"extension_ui_request","id":"ra-1","method":"setStatus","statusKey":"__loom_retry_after__","statusText":"{\"resetsAt\":1800001234}"}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[],"usage":{},"stopReason":"error","errorMessage":"Usage limit reached"}}"#,
            r#"{"type":"agent_settled","aborted":false}"#,
        ]);
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::UsageLimit { resets_at: Some(1800001234) }, .. })), "{evs:?}");
    }

    #[test]
    fn parses_real_captured_pi_set_model_session() {
        let capture = include_str!("../../../fixtures/pi/pi-1.7.0-rpc-set-model.capture.txt");
        let mut p = PiParser::new();
        let mut evs = Vec::new();
        for line in capture.lines() {
            if let Some(json_line) = line.strip_prefix("<< ") {
                evs.extend(p.feed_line(json_line));
            }
        }
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::ModelChanged { model, available_levels, .. } if model == "google/gemini-4-neon" && available_levels == &vec!["low".to_string(), "medium".to_string(), "high".to_string(), "xhigh".to_string()])), "{evs:?}");
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text.trim() == "cobalt"), "{evs:?}");
    }

    #[test]
    fn parses_real_captured_pi_steer_and_follow_up_as_one_turn_each() {
        // Real pi 1.7: a steer (at a tool boundary or with no tool step left) and a follow-up are
        // each taken as an inner turn of the run in flight. One agent_settled per run.
        let capture = include_str!("../../../fixtures/pi/pi-1.7.0-rpc-steer.capture.txt");
        let mut p = PiParser::new();
        let mut runs: Vec<Vec<AgentEvent>> = vec![Vec::new()];
        for line in capture.lines() {
            if let Some(json_line) = line.strip_prefix("<< ") {
                for ev in p.feed_line(json_line) {
                    let end = matches!(ev, AgentEvent::TurnEnded { .. });
                    runs.last_mut().unwrap().push(ev);
                    if end {
                        runs.push(Vec::new());
                    }
                }
            }
        }
        assert!(runs.pop().unwrap().iter().all(|e| !matches!(e, AgentEvent::TurnStarted)));
        assert_eq!(runs.len(), 3, "three prompts, three turns: {runs:?}");
        for (run, want) in runs.iter().zip(["KIWI", "MANGO", "PEAR"]) {
            assert_eq!(run.iter().filter(|e| matches!(e, AgentEvent::TurnStarted)).count(), 1, "{run:?}");
            assert_eq!(run.iter().filter(|e| matches!(e, AgentEvent::MessageTaken { mid_turn: true })).count(), 1, "{run:?}");
            assert!(matches!(run.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text.trim() == want), "{run:?}");
        }
        // The steer in the first run is taken after the bash tool finished.
        let finished = runs[0].iter().position(|e| matches!(e, AgentEvent::ToolFinished { .. })).unwrap();
        let taken = runs[0].iter().position(|e| matches!(e, AgentEvent::MessageTaken { .. })).unwrap();
        assert!(finished < taken, "{:?}", runs[0]);
    }

    #[test]
    fn tool_execution_update_streams_output_after_approval() {
        let mut p = PiParser::new();
        // 1. Pending tool does not leak partial output before approval.
        let evs = feed(&mut p, &[
            r#"{"type":"tool_execution_start","toolCallId":"c1","toolName":"bash","args":{"command":"tail -f app.log"}}"#,
            r#"{"type":"tool_execution_update","toolCallId":"c1","toolName":"bash","partialResult":{"content":[{"type":"text","text":"should not emit yet\n"}]}}"#,
        ]);
        assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolOutput { .. })), "{evs:?}");

        // 2. Approval flushes ToolStarted, and subsequent updates emit ToolOutput (skipping empty partialResult).
        let evs = feed(&mut p, &[
            r#"{"type":"extension_ui_request","id":"u1","method":"setStatus","statusKey":"__loom_tool_approved__","statusText":"c1"}"#,
            r#"{"type":"tool_execution_update","toolCallId":"c1","toolName":"bash","partialResult":{"content":[]}}"#,
            r#"{"type":"tool_execution_update","toolCallId":"c1","toolName":"bash","partialResult":{"content":[{"type":"text","text":"18:23:02 info ready\n"}]}}"#,
        ]);
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { id, .. } if id == "c1")), "{evs:?}");
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolOutput { id, output } if id == "c1" && output == "18:23:02 info ready\n")), "{evs:?}");
    }

    #[test]
    fn coordinator_ext_enforces_max_tool_turns_and_worktree_boundary() {
        let dir = std::env::temp_dir().join(format!("loom-coord-ext-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let wt = dir.join("wt");
        let repo = dir.join("repo");
        let outside = dir.join("outside.txt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(wt.join("ok.rs"), "fn main() {}\n").unwrap();
        std::fs::write(repo.join("lib.rs"), "pub fn ok() {}\n").unwrap();
        std::fs::write(&outside, "secret\n").unwrap();
        let ext = dir.join("loom-coordinator.mjs");
        let schema = dir.join("schema.json");
        std::fs::write(&ext, LOOM_COORDINATOR_EXT).unwrap();
        std::fs::write(&schema, r#"{"type":"object"}"#).unwrap();
        let script = r#"
            import { pathToFileURL } from "node:url";
            const { default: mod } = await import(pathToFileURL(process.argv[1]).href);
            const handlers = {};
            const pi = {
              on(ev, fn) { handlers[ev] = fn; },
              registerTool() {},
            };
            mod(pi);
            handlers.turn_start();
            const r1 = handlers.tool_call({ toolName: "read", input: { path: "ok.rs" } });
            const rRepo = handlers.tool_call({ toolName: "read", input: { path: "../repo/lib.rs" } });
            const rOut = handlers.tool_call({ toolName: "read", input: { path: "../outside.txt" } });
            handlers.turn_start();
            const r2 = handlers.tool_call({ toolName: "grep", input: { path: "." } });
            handlers.turn_start();
            const rOver = handlers.tool_call({ toolName: "read", input: { path: "ok.rs" } });
            const rBadAction = handlers.tool_call({ toolName: "loom_respond", input: { say: "x", actions: [{ type: "start_thread", title: "Only title" }] } });
            const rRespond = handlers.tool_call({ toolName: "loom_respond", input: { say: "x", actions: [{ type: "start_thread", title: "T", prompt: "P" }] } });
            console.log(JSON.stringify({ r1: r1 ?? null, rRepo: rRepo ?? null, rOut, r2: r2 ?? null, rOver, rBadAction, rRespond }));
        "#;
        let out = std::process::Command::new("node")
            .args(["--input-type=module", "-e", script, &ext.to_string_lossy()])
            .current_dir(&wt)
            .env(SCHEMA_FILE_ENV, &schema)
            .env(MAX_TOOL_TURNS_ENV, "2")
            .env(ALLOWED_READ_ROOTS_ENV, &repo)
            .output();
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(out) = out else { return };
        assert!(out.status.success(), "node failed: {}", String::from_utf8_lossy(&out.stderr));
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(v["r1"].is_null(), "turn 1 inside worktree allowed: {v}");
        assert!(v["rRepo"].is_null(), "path inside LOOM_ALLOWED_READ_ROOTS allowed: {v}");
        assert_eq!(v["rOut"]["block"], true, "path outside roots blocked: {v}");
        assert!(v["r2"].is_null(), "turn 2 inside worktree allowed: {v}");
        assert_eq!(v["rOver"]["block"], true, "turn 3 exceeds cap of 2: {v}");
        assert_eq!(v["rBadAction"]["block"], true, "incomplete action blocked in-turn: {v}");
        assert!(v["rBadAction"].get("terminate").is_none(), "incomplete action must not terminate: {v}");
        assert_eq!(v["rRespond"]["terminate"], true, "loom_respond still terminates after cap: {v}");
    }

    #[test]
    fn pi_children_get_their_role_and_the_loom_agent_marker_unless_the_caller_set_them() {
        let env = with_role(&[("FOO".to_owned(), "1".to_owned())], "thread");
        assert!(env.contains(&("LOOM_ROLE".to_owned(), "thread".to_owned())) && env.contains(&("AI_AGENT".to_owned(), "loom".to_owned())), "{env:?}");
        let own = with_role(&[("AI_AGENT".to_owned(), "custom".to_owned()), ("LOOM_ROLE".to_owned(), "x".to_owned())], "thread");
        assert_eq!(own.iter().filter(|(k, _)| k == "AI_AGENT" || k == "LOOM_ROLE").count(), 2, "{own:?}");
        assert!(own.contains(&("AI_AGENT".to_owned(), "custom".to_owned())), "{own:?}");
    }

    #[test]
    fn coordinator_ext_refuses_reads_outside_target_dir_and_repos_including_zero_repo_unset_env() {
        let dir = std::env::temp_dir().join(format!("loom-coord-ext-zero-repo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target_dir = dir.join("target-proj");
        let target_repo = dir.join("target-repo");
        let sibling_proj = dir.join("requester-proj");
        let outside = dir.join("outside.txt");
        std::fs::create_dir_all(&target_dir).unwrap();
        std::fs::create_dir_all(&target_repo).unwrap();
        std::fs::create_dir_all(&sibling_proj).unwrap();
        std::fs::write(target_dir.join("plan.md"), "# Plan\n").unwrap();
        std::fs::write(target_repo.join("lib.rs"), "pub fn ok() {}\n").unwrap();
        std::fs::write(sibling_proj.join("secret.md"), "requester secret\n").unwrap();
        std::fs::write(&outside, "outside secret\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, target_dir.join("escape-link.txt")).unwrap();
        let ext = dir.join("loom-coordinator.mjs");
        let schema = dir.join("schema.json");
        std::fs::write(&ext, LOOM_COORDINATOR_EXT).unwrap();
        std::fs::write(&schema, r#"{"type":"object"}"#).unwrap();
        let script = r#"
            import { pathToFileURL } from "node:url";
            const { default: mod } = await import(pathToFileURL(process.argv[1]).href);
            const handlers = {};
            mod({ on(ev, fn) { handlers[ev] = fn; }, registerTool() {} });
            handlers.turn_start();
            const call = (toolName, input) => handlers.tool_call({ toolName, input }) ?? null;
            console.log(JSON.stringify({
              inTarget: call("read", { path: "plan.md" }),
              inTargetDot: call("ls", { path: "." }),
              inTargetRepo: call("read", { path: "../target-repo/lib.rs" }),
              siblingProj: call("read", { path: "../requester-proj/secret.md" }),
              outsideRel: call("read", { path: "../outside.txt" }),
              outsideAbs: call("read", { file_path: process.argv[2] }),
              outsideHome: call("find", { path: "~", pattern: "*.md" }),
              symlinkEscape: call("read", { path: "escape-link.txt" }),
              grepGlobEscape: call("grep", { pattern: "secret", glob: "../*.txt" }),
              dirEscape: call("ls", { dir: "../requester-proj" }),
            }));
        "#;
        // Mode 1: LOOM_ALLOWED_READ_ROOTS set to target_repo -> target_dir + target_repo allowed, everything else blocked.
        let with_repo = std::process::Command::new("node")
            .args(["--input-type=module", "-e", script, &ext.to_string_lossy(), &outside.to_string_lossy()])
            .current_dir(&target_dir)
            .env(SCHEMA_FILE_ENV, &schema)
            .env(MAX_TOOL_TURNS_ENV, "3")
            .env(ALLOWED_READ_ROOTS_ENV, &target_repo)
            .output()
            .expect("node must be available to test LOOM_COORDINATOR_EXT");
        assert!(with_repo.status.success(), "node failed: {}", String::from_utf8_lossy(&with_repo.stderr));
        let v1: Value = serde_json::from_slice(&with_repo.stdout).unwrap();
        assert!(v1["inTarget"].is_null() && v1["inTargetDot"].is_null(), "reads inside target dir allowed: {v1}");
        assert!(v1["inTargetRepo"].is_null(), "read inside target repo allowed: {v1}");
        for key in ["siblingProj", "outsideRel", "outsideAbs", "outsideHome", "symlinkEscape", "grepGlobEscape", "dirEscape"] {
            assert_eq!(v1[key]["block"], true, "with repo: {key} must be blocked: {v1}");
        }

        // Mode 2: LOOM_ALLOWED_READ_ROOTS unset (zero-repo target) -> only target_dir allowed; target_repo and all outside paths blocked.
        let unset_env = std::process::Command::new("node")
            .args(["--input-type=module", "-e", script, &ext.to_string_lossy(), &outside.to_string_lossy()])
            .current_dir(&target_dir)
            .env(SCHEMA_FILE_ENV, &schema)
            .env(MAX_TOOL_TURNS_ENV, "3")
            .env_remove(ALLOWED_READ_ROOTS_ENV)
            .output()
            .expect("node must be available to test LOOM_COORDINATOR_EXT");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(unset_env.status.success(), "node failed: {}", String::from_utf8_lossy(&unset_env.stderr));
        let v2: Value = serde_json::from_slice(&unset_env.stdout).unwrap();
        assert!(v2["inTarget"].is_null() && v2["inTargetDot"].is_null(), "zero-repo target dir reads allowed: {v2}");
        for key in ["inTargetRepo", "siblingProj", "outsideRel", "outsideAbs", "outsideHome", "symlinkEscape", "grepGlobEscape", "dirEscape"] {
            assert_eq!(v2[key]["block"], true, "unset env (zero-repo): {key} must be blocked: {v2}");
        }
    }

    #[test]
    fn inherited_build_env_to_remove_strips_host_target_and_sccache() {
        let removed = inherited_build_env_to_remove();
        for key in ["CARGO_TARGET_DIR", "LOOM_TARGET_DIR", "LOOM_BUILD_ROOT", "RUSTC_WRAPPER", "CARGO_INCREMENTAL", ALLOWED_READ_ROOTS_ENV] {
            assert!(removed.iter().any(|k| k == key), "missing {key} in {removed:?}");
        }
    }

    #[test]
    fn context_window_persists_across_turns_and_last_context_tokens_tracks_final_message() {
        let mut p = PiParser::new();
        // Startup get_state reports contextWindow = 200_000.
        let _ = feed(&mut p, &[
            r#"{"type":"response","id":"loom-state","command":"get_state","success":true,"data":{"sessionId":"s1","model":{"id":"claude-opus-5-5","provider":"anthropic","contextWindow":200000},"thinkingLevel":"high"}}"#,
        ]);
        // Turn 1: two assistant messages (tool call + final answer). Billing totals sum both;
        // last_context_tokens tracks ONLY the second (final) assistant message; context_window
        // survives begin().
        let evs1 = feed(&mut p, &[
            r#"{"type":"agent_start"}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"toolCall","id":"t1","name":"read","arguments":{}}],"usage":{"input":1000,"output":50,"cacheRead":9000,"cacheWrite":500,"cost":{"total":0.02}},"stopReason":"toolUse"}}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Done."}],"usage":{"input":1200,"output":80,"cacheRead":11000,"cacheWrite":200,"cost":{"total":0.03}},"stopReason":"stop"}}"#,
            r#"{"type":"agent_settled"}"#,
        ]);
        let u1 = evs1.iter().find_map(|e| {
            if let AgentEvent::TurnEnded { usage: Some(u), .. } = e { Some(u.clone()) } else { None }
        }).expect("turn 1 usage");
        assert_eq!(u1.context_window, Some(200_000));
        assert_eq!(u1.input, 2200);
        assert_eq!(u1.output, 130);
        assert_eq!(u1.cache_read, 20000);
        assert_eq!(u1.cache_write, 700);
        assert_eq!(u1.last_context_tokens, Some(1200 + 11000 + 200 + 80));

        // Turn 2: no new get_state; context_window still persists. A trailing zero-usage error
        // message does not wipe last_context_tokens.
        let evs2 = feed(&mut p, &[
            r#"{"type":"agent_start"}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Step 2"}],"usage":{"input":500,"output":40,"cacheRead":14000,"cacheWrite":0,"cost":{"total":0.01}},"stopReason":"stop"}}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[],"usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"stopReason":"stop"}}"#,
            r#"{"type":"agent_settled"}"#,
        ]);
        let u2 = evs2.iter().find_map(|e| {
            if let AgentEvent::TurnEnded { usage: Some(u), .. } = e { Some(u.clone()) } else { None }
        }).expect("turn 2 usage");
        assert_eq!(u2.context_window, Some(200_000));
        assert_eq!(u2.last_context_tokens, Some(500 + 14000 + 40));

        // Model switch updates persisted context_window for subsequent turns.
        let evs3 = feed(&mut p, &[
            r#"{"type":"response","id":"m1","command":"set_model","success":true,"data":{"id":"gemini-4-neon","provider":"google","contextWindow":1000000}}"#,
            r#"{"type":"agent_start"}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Switched"}],"usage":{"input":300,"output":20,"cacheRead":15000,"cacheWrite":100,"cost":{"total":0.01}},"stopReason":"stop"}}"#,
            r#"{"type":"agent_settled"}"#,
        ]);
        let u3 = evs3.iter().find_map(|e| {
            if let AgentEvent::TurnEnded { usage: Some(u), .. } = e { Some(u.clone()) } else { None }
        }).expect("turn 3 usage");
        assert_eq!(u3.context_window, Some(1_000_000));
        assert_eq!(u3.last_context_tokens, Some(300 + 15000 + 100 + 20));
    }
}
