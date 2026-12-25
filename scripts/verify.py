#!/usr/bin/env python3
"""Loom verification harness (amendment A4: verification honesty).

    scripts/verify.sh m3        # every check of milestones M0..M3
    scripts/verify.sh p2        # everything up to phase-2 milestone P2 (M0..M10, P1, P2)
    scripts/verify.sh q2        # everything up to phase-3 milestone Q2 (M0..M10, P1..P5, Q1, Q2)
    scripts/verify.sh r2        # everything up to phase-4 milestone R2 (all of the above, R1, R2)
    scripts/verify.sh all

Each check has a feature ID and ends in exactly one of:

    PASS       the check ran and held
    FAIL       the check ran and did not hold
    BLOCKED    a precondition outside the repo is missing; the cause is written down
    DEFERRED   deliberately not built or not run this pass; the cause is written down

A pane existing is never a pass: scene checks only prove a scene renders and carries its keys;
behaviour is proved by the `test` and `real` checks. A test filter that matches zero tests is a
FAIL, not a pass. Real-CLI checks run only with LOOM_REAL=1 (they spend plan usage); otherwise
they are DEFERRED with that cause. A fixture can never turn a blocked live check green.

Results land in evidence/<milestone>/: verify.json, scorecard.md, logs/, scenes/.
Test executables run 3 at a time (--jobs N or LOOM_JOBS). With --gate,
the scene batch runs parallel tree builds, and the scene_assert.py and other command checks run in parallel.
"""
import fcntl
import json
import os
import re
import struct
import subprocess
import sys
import time
import zlib
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
_OWN = ROOT / ".loom-target"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR") or (_OWN.read_text().strip() if _OWN.exists() else ROOT / "target"))
LOOM = TARGET / "debug" / "loom"
LOOMCTL = TARGET / "debug" / "loomctl"
REAL = os.environ.get("LOOM_REAL") == "1"

# Phase-2 milestones continue the ladder after M10.
P1, P2, P3, P4, P5 = 11, 12, 13, 14, 15
# Phase-3 milestones follow: Q1..Q5 are 16..20.
Q1, Q2, Q3, Q4, Q5 = 16, 17, 18, 19, 20
# Phase-4 milestones (the design critique fixes): R1..R6 are 21..26.
R1, R2, R3, R4, R5, R6 = 21, 22, 23, 24, 25, 26
# Tier 1 & Tier 2 (from Chief): T1..T2 are 27..28.
T1, T2 = 27, 28


def tag_of(ms):
    """The evidence folder / git tag of a milestone number."""
    return f"t{ms - 26}" if ms > 26 else f"r{ms - 20}" if ms > 20 else f"q{ms - 15}" if ms > 15 else f"p{ms - 10}" if ms > 10 else f"m{ms}"

# (id, milestone, feature, title, kind, arg)
#   kind "cmd":   shell command, PASS on exit 0
#   kind "test":  cargo test args; PASS on exit 0 with at least one test run
#   kind "scene": scene name; renders light + dark and checks the tree for required keys
#   kind "real":  scripts/smoke_real.sh check id (needs LOOM_REAL=1)
#   kind "alias": an earlier milestone's check that a later milestone closed: it takes the
#                 verdict of the named check in the same run (DEFERRED before that milestone)
CHECKS = [
    ("M0.build", 0, "infra", "Workspace builds on the private toolchain", "cmd", "cargo build --workspace"),
    ("M0.mbt-corpus", 0, "infra", "Shrunk tear-hub-host tpbt1_ regression tokens replay deterministically (--replay --twice)", "cmd", "python3 scripts/check_mbt_corpus.py --build --allow-missing-tear"),
    ("M0.snap", 0, "infra", "Headless snapshot renders and the tree carries the composer", "scene", "conversation"),

    ("M1.real.R1", 1, "A3", "REAL: doctor finds pi, signed in", "real", "r1"),

    ("M2.scene.empty", 2, "F1", "Scene: empty state", "scene", "empty"),
    ("M2.scene.new-project", 2, "F1", "Scene: New project dialog with the hosted-inference disclosure", "scene", "new-project"),
    ("M2.scene.toast", 2, "F1", "Scene: two toasts, short and wrapping, each with a 24 pt Dismiss button", "scene", "toast"),
    ("M2.scene.conversation", 2, "F2", "Scene: conversation with thread cards", "scene", "conversation"),
    ("M2.real.R2", 2, "F2", "REAL: 'What is 2+2?' answered in place, zero threads, usage > 0 tokens", "real", "r2"),

    ("M3.real.R3", 3, "F3", "REAL: 'create hello.txt and commit' -> one thread, commit on its branch, Ready for review", "real", "r3"),
    ("M3.real.R4", 3, "F2", "REAL: follow-up routed with send_to_thread to the same native session", "real", "r4"),
    ("M3.real.R6", 3, "F3", "REAL: manual mode permission request -> allow -> file exists", "real", "r6"),
    ("M3.real.R7", 3, "F3", "REAL: interrupt within 5 s; next message resumes the same session", "real", "r7"),

    ("M4.scene.overview-groups", 4, "F4", "Scene: Overview sheet (Plan | Files)", "scene", "overview-groups"),
    ("M4.scene.suggestions", 4, "F2", "Scene: suggestion and proposal cards", "scene", "suggestions"),
    ("M4.scene.thread-open", 4, "F3", "Scene: thread open in the centre under its toolbar path", "scene", "thread-open"),
    ("M4.scene.permission", 4, "F3", "Scene: permission card", "scene", "permission"),
    ("M4.real.R8", 4, "A1", "REAL: kill mid-turn, restart -> thread Idle, orphan reaped, resume works", "real", "r8"),
    ("M4.real.R9", 4, "F3", "REAL: two threads on one repository -> distinct worktrees and branches, no cross-talk", "real", "r9"),

    ("M5.scene.settings-general", 5, "F7", "Scene: Settings > General", "scene", "settings-general"),
    ("M5.scene.settings-agents", 5, "F7", "Scene: Settings > Workflow (agent pickers)", "scene", "settings-agents"),
    ("M5.scene.settings-workflow", 5, "F7", "Scene: Settings > Workflow", "scene", "settings-workflow"),
    ("M5.scene.settings-memory", 5, "F5", "Scene: Settings > General (memory)", "scene", "settings-memory"),
    ("M5.real.R5", 5, "F5", "REAL: 'remember the release moved to Friday' -> memory file + index; next thread's brief has it", "real", "r5"),

    ("M6.scene.context", 6, "F6", "Scene: Files tab", "scene", "context"),
    ("M6.scene.review", 6, "F4", "Scene: Review page with diff", "scene", "review"),

    ("M7.scene.settings-usage", 7, "F8", "Scene: Settings > Manage (usage)", "scene", "settings-usage"),
    ("M7.scene.settings-advanced", 7, "F9", "Scene: Settings > Manage", "scene", "settings-manage"),
    ("M7.scene.paused", 7, "F9", "Scene: paused banner", "scene", "paused"),
    ("M7.scene.cli-missing", 7, "A3", "Scene: CLI-missing banner", "scene", "cli-missing"),
    ("M7.scene.route-choice", 7, "A4", "Scene: manual routing chooser with the stuck banner", "scene", "route-choice"),
    ("M7.limit-real", 7, "F8", "REAL: the shape of a genuine usage-limit stop", "note", ""),

    ("M8.real.R10", 8, "F7", "REAL: a pi thread streams text, records usage, and resumes its session", "real", "r10"),

    ("M9.strip", 9, "infra", "Scripted interaction filmstrip (tap a thread card, back, close the Overview) renders from the fixture scene", "cmd", "mkdir -p evidence/strips && \"$CARGO_TARGET_DIR/debug/loom\" --scene conversation --script fixtures/scripts/open_thread.json --frames 156 --every 12 --cols 5 --size 1280x800 --scale 1 --strip evidence/strips/open_thread.png >/dev/null 2>&1 && test $(stat -f %z evidence/strips/open_thread.png) -gt 200000"),
    ("M9.notify-delivery", 9, "F10", "A desktop notification actually delivered from the bundle", "note", ""),

    ("M10.bundle", 10, "infra", "Loom.app exists on the external drive, is signed (scripts/sign.sh) and carries its icon and loomctl", "cmd", "test -x \"$LOOM_BUILD_ROOT/Loom.app/Contents/MacOS/loom\" -a -x \"$LOOM_BUILD_ROOT/Loom.app/Contents/MacOS/loomctl\" -a -s \"$LOOM_BUILD_ROOT/Loom.app/Contents/Resources/Loom.icns\" && codesign --verify \"$LOOM_BUILD_ROOT/Loom.app\""),
    ("M10.finder-path", 10, "A3", "From the bundle, with a Finder-like environment (PATH=/usr/bin:/bin:/usr/sbin:/sbin), pi is still found and usable", "cmd", "env -i HOME=\"$HOME\" USER=\"$USER\" SHELL=\"$SHELL\" PATH=/usr/bin:/bin:/usr/sbin:/sbin \"$LOOM_BUILD_ROOT/Loom.app/Contents/MacOS/loomctl\" doctor"),
    ("M10.notify-bundle", 10, "F10", "Launched from the bundle, desktop notifications are available", "cmd", "\"$LOOM_BUILD_ROOT/Loom.app/Contents/MacOS/loom\" --loom-notify-check | grep -q 'available: true'"),
    ("M10.release-headless", 10, "infra", "The release binary in the bundle renders a scene headlessly (tooling feature)", "cmd", "\"$LOOM_BUILD_ROOT/Loom.app/Contents/MacOS/loom\" --scene conversation --snap \"$LOOM_BUILD_ROOT/scratch/release-snap.png\" --size 1280x800 --scale 1 >/dev/null 2>&1 && test -s \"$LOOM_BUILD_ROOT/scratch/release-snap.png\""),
    ("M10.windowed", 10, "F1", "Recorded windowed run: Loom.app launched by LaunchServices, project created and a real reply received (evidence/windowed; not re-run here)", "cmd", "test -s evidence/windowed/window.png && grep -q '\"kind\":\"coordinator\"' evidence/windowed/conversation.jsonl"),

    # ---- Phase 2 (Tier 1) ----
    ("P1.scene.strip-quiet", P1, "T1", "Scene: strip, quiet", "scene", "strip-quiet"),
    ("P1.scene.strip-thinking", P1, "T1", "Scene: strip, coordinator thinking", "scene", "strip-thinking"),
    ("P1.scene.strip-tool", P1, "T1", "Scene: strip, tool running + queued", "scene", "strip-tool"),
    ("P1.scene.strip-waiting", P1, "T1", "Scene: strip, waiting on you, with the permission card in the queue", "scene", "strip-waiting"),
    ("P1.scene.strip-parked", P1, "T1", "Scene: strip, parked on a limit", "scene", "strip-parked"),
    ("P1.scene.strip-finished", P1, "T1", "Scene: strip, finished", "scene", "strip-finished"),
    ("P1.real.R11", P1, "T1", "REAL: a real thread's Bash call is named in the activity stream and the list empties when the turn ends", "real", "r11"),
    ("P2.scene.thread-parked", P2, "T2", "Scene: a parked thread with its park line and Resume now", "scene", "thread-parked"),
    ("P2.limit-real", P2, "T2", "REAL: a genuine usage-limit stop parks and resumes a thread", "note", ""),
    ("P3.scene.composer-queue", P3, "T3", "Scene: the coordinator composer with queued messages and its state-aware send control", "scene", "composer-queue"),
    ("P3.scene.composer-queue-thread", P3, "T3", "Scene: the thread composer with queued messages and its state-aware send control", "scene", "composer-queue-thread"),
    ("P3.real.R13", P3, "T3", "REAL: a message sent while a real turn runs is taken into that turn (acknowledged mid-turn, one turn) and shapes the reply", "real", "r13"),
    ("P3.real.R14", P3, "T3", "REAL: a real pi run accepts a mid-run steer on its steering channel (one settled run, reply shows it)", "real", "r14"),
    ("P4.scene.thread-checkpoints", P4, "T4", "Scene: checkpoint list with a stopped revert's explanation", "scene", "thread-checkpoints"),
    ("P4.real.R15", P4, "T4", "REAL: a real thread is checkpointed (hidden refs, untracked file in the snapshot); files revert and undo; a chat revert continues on a fresh real session", "real", "r15"),
    ("P5.scene.review-comments", P5, "T5", "Scene: Review with open, resolved, sent, moved, and adrift comments, plus a comment being written", "scene", "review-comments"),
    ("P5.scene.review-explain-first", P5, "T5", "Scene: Review with explain-first diff ordering (core and config open above collapsed test and lockfile)", "scene", "review-explain-first"),
    ("P5.scene.review-nit-edit", P5, "T5", "Scene: Review with 1-line inline nit editor open on src/cart/total.ts:15", "scene", "review-nit-edit"),
    ("P5.real.R16", P5, "T5", "REAL: a comment on a diff line, sent to a real thread as one batch, is addressed in its worktree; the comment stays, marked sent", "real", "r16"),

    # ---- Phase 3 (Tier 2) ----
    ("Q1.scene.handoff-packet", Q1, "U1", "Scene: a pi thread that started fresh, with its handoff packet open", "scene", "handoff-packet"),
    ("Q1.scene.handoff-preparing", Q1, "U1", "Scene: Start fresh being prepared (dither field and words)", "scene", "handoff-preparing"),
    ("Q1.scene.thread-legacy", Q1, "U1", "Scene: a legacy thread that ran on claude: read-only, its banner, Continue as new thread and the disabled composer", "scene", "thread-legacy"),
    ("Q3.scene.import-thread", Q3, "U3", "Scene: an imported thread with its imported transcript and Loom's first turn", "scene", "import-thread"),
    ("Q3.scene.import-readonly", Q3, "U3", "Scene: a read-only import with Continue as new thread", "scene", "import-readonly"),
    ("Q4.scene.review-checks", Q4, "U4", "Scene: Review with mixed safeguards (verified, stale, needs you, failed), Ask to verify primary, Merge held", "scene", "review-checks"),
    ("Q4.scene.review-checks-done", Q4, "U4", "Scene: Review with every safeguard verified at head, Merge live", "scene", "review-checks-done"),
    ("Q4.scene.review-checks-empty", Q4, "U4", "Scene: Review with no safeguards yet, empty hint and Merge live", "scene", "review-checks-empty"),
    ("Q4.scene.review-checks-menu", Q4, "U4", "Scene: Review with a safeguard row's overflow menu open (Confirm, Ask to re-check, Remove)", "scene", "review-checks-menu"),
    ("Q4.scene.review-advisor-findings", Q4, "U4", "Scene: Review with expanded Advisor receipt (1 escalated safeguard, 1 advisory finding) and Second opinion button", "scene", "review-advisor-findings"),
    ("Q4.scene.review-advisor-clean", Q4, "U4", "Scene: Review with collapsed clean Advisor receipt and Second opinion button", "scene", "review-advisor-clean"),
    ("Q4.scene.thread-advisor-receipt", Q4, "U4", "Scene: Thread view with calm collapsed Advisor receipt line under the strip", "scene", "thread-advisor-receipt"),
    ("Q4.scene.composer-model-deck", Q4, "U4", "Scene: Coordinator composer with Tactile Model Deck & Signal-Bar Effort popover open", "scene", "composer-model-deck"),
    ("Q4.scene.composer-advisor-popover", Q4, "U4", "Scene: Coordinator composer with Project-wide Pre-land Advisor popover open", "scene", "composer-advisor-popover"),
    ("Q4.scene.thread-advisor-same-model", Q4, "U4", "Scene: Thread composer showing Advisor Same model warning chip and skip guidance popover", "scene", "thread-advisor-same-model"),
    ("Q4.scene.thread-advisor-running", Q4, "U4", "Scene: Thread composer showing Reviewing… accent chip while Advisor runs", "scene", "thread-advisor-running"),
    ("Q4.scene.check-suggestions", Q4, "U4", "Scene: the coordinator's safeguards receipt with Undo for t-0001", "scene", "check-suggestions"),
    ("Q5.scene.settings-icon", Q5, "U5", "Scene: the icon picker in Settings > General with every built-in icon and one chosen", "scene", "settings-icon"),
    ("Q5.scene.sidebar-icons", Q5, "U5", "Scene: the sidebar with projects carrying different icons (the default included) beside the selected, working, waiting and unread row states", "scene", "sidebar-icons"),
    ("Q5.scene.settings-notify", Q5, "U5", "Scene: Loom Settings with the Send test notification button and what it says when notifications are unavailable", "scene", "settings-notify"),
    ("Q5.real.R25", Q5, "U5", "REAL: a real thread given three-step work keeps a task list from its brief alone", "real", "r25"),
    ("Q5.real.R25B", Q5, "U5", "REAL: standalone deterministic TodoWrite plumbing check on real pi", "real", "r25b"),
    ("Q5.real.R24", Q5, "U5", "REAL: a real coordinator asked to plan and start two pieces of work writes the plan with update_plan", "real", "r24"),
    ("Q5.real.R26", Q5, "U5", "REAL: a real coordinator answers the openui battery (views that parse, confirm, restraint)", "real", "r26"),
    ("Q5.real.R22", Q5, "U5", "REAL: a real thread asks with AskUserQuestion", "real", "r22"),
    ("Q5.real.R23", Q5, "U5", "REAL: a real thread that needs a decision ends its turn with a needs_input report", "real", "r23"),
    ("Q5.real.R31", Q5, "U5", "REAL: a real pi thread sends a loom-report message to a second live pi thread", "real", "r31"),

    # ---- Phase 4: scene assertions & polish scenes ----
    ("R1.perm-one-card", R1, "V1", "One live permission card in the thread: with the thread open, perm:req-1:allow once, no cperm: key, right-rail card collapsed to Viewing indicator (no duplicate Permission buttons)", "cmd", "python3 scripts/scene_assert.py permission count:perm:req-1:allow=1 'absent:cperm:*' 'absent:approval:*' 'absent:mirror:*' 'absent:needs-perm:req-1:allow' has:needs-ask:t-0002:viewing 'says:Allow once=1' 'text:needs-ask:t-0002~Viewing · waiting for your answer'"),
    ("R1.perm-two-requests", R1, "V1", "Two open requests, one thread open: open thread's rail card collapsed to Viewing indicator, closed thread's rail card keeps Permission buttons, one live card in the thread", "cmd", "python3 scripts/scene_assert.py permission-two 'absent:needs-perm:req-1:allow' has:needs-ask:t-0002:viewing has:needs-perm:req-2:allow count:perm:req-1:allow=1 'absent:perm:req-2:*' 'absent:cperm:*' 'says:Allow once=2' 'absent:mirror:*'"),
    ("R1.perm-live-look", R1, "V1", "The live card uses Mix 2: neutral lifted card with soft shadow and concentric 28 pt amber lock icon tile", "cmd", "python3 scripts/scene_assert.py permission has:perm:req-1:tile \"expr:bool(el('item:5').get('shadows'))\" \"expr:abs(rect('perm:req-1:tile')[2] - 28.0) < 0.5 and abs(rect('perm:req-1:tile')[3] - 28.0) < 0.5\""),
    ("R1.strip-1280", R1, "V1", "Option A crowded state at 1280: no global strip, no waiting banner (the queue has it), inline coordinator status, composer dot scope, no Coordinator board in conversation, and In progress unfolded directly in the right rail", "cmd", "python3 scripts/scene_assert.py strip-crowded absent:strip absent:banner-waiting has:needs-ask:t-0003 has:coordinator-status has:composer-scope absent:needs-progress-folded has:needs-line:t-0002 absent:board"),
    ("R1.strip-900", R1, "V1", "Option F crowded state at 900x600: no global strip, no waiting banner, the queue behind its badge, inline coordinator status and composer dot scope stay inside the window", "cmd", "python3 scripts/scene_assert.py strip-crowded --size 900x600 absent:strip absent:banner-waiting has:needs-badge absent:needs-you has:coordinator-status has:composer-scope"),
    ("R1.scene.permission-two", R1, "V1", "Scene: two open requests, one live card and two mirror lines", "scene", "permission-two"),
    ("R1.scene.strip-crowded", R1, "V1", "Scene: the strip with seven segments at once", "scene", "strip-crowded"),

    ("R2.header-meta", R2, "V2", "Thread identity: the composer's target pill says Thread, model and effort on composer triggers, branch middle-cut with tooltip, title whole", "cmd", "python3 scripts/scene_assert.py long-values 'text:thread-composer-target~Thread' \"expr:not any('t-0001' in t for t in texts('thread-composer-target'))\" \"expr:el('thread-title')['help'].endswith(' · t-0001')\" 'text:thread-composer-model~Claude Opus 5.5' 'text:thread-composer-effort~Med' 'text:thread-meta-place~loom/checkout-redesign/t-0001-fix-flaky-checkout-total-tests' help:thread-meta-place \"expr:not any('storefront' in t for t in texts('thread-meta*'))\" 'text:thread-title~Fix the flaky checkout total test that fails when a nightly CI run crosses midnight in UTC'"),
    ("R2.paths-thread", R2, "V2", "Tool rows: a path in the worktree reads relative to it, one outside reads from ~, no /Users/you path on screen", "cmd", "python3 scripts/scene_assert.py long-values 'text:item:9:detail~src/checkout/payments/providers/apple-pay' 'text:item:10:detail~~/Library/Application Support/' \"expr:not any('/Users/you' in (e.get('text') or '') for e in els if visible(e))\""),
    ("R2.chips-scene", R2, "V2", "New project dialog with long chips: every chip row spans the fields' width, each remove control inside its chip", "cmd", "python3 scripts/scene_assert.py long-values-dialog 'inside:np-repo:0-remove<np-repo:0' 'inside:np-file:0-remove<np-file:0' 'inside:np-file:1-remove<np-file:1' \"expr:all(abs(r['rect'][0] - rect('np-name')[0]) < 0.5 and abs(r['rect'][2] - rect('np-name')[2]) < 0.5 for r in keys('np-*:?') if r['key'].count(':') == 1)\" 'text:np-file:0:path~docs/architecture/decisions/' 'text:np-file:1:path~~/Library/Mobile Documents/'"),
    ("R2.system-line-900", R2, "V2", "At 900x600, the conversation's system line wraps inside the column", "cmd", "python3 scripts/scene_assert.py conversation --size 900x600 --name r2-system-line-900x600 \"expr:all(e['rect'][0]+e['rect'][2] <= rect('conv-list')[0]+rect('conv-list')[2]+0.5 for e in under('entry:7'))\""),
    ("R2.toolbar-title", R2, "V2", "At 900x600 the toolbar's project title is cut with the whole name as tooltip", "cmd", "python3 scripts/scene_assert.py long-values --size 900x600 --name long-values-900x600 help:title \"expr:el('title')['help'] == 'Northwind checkout redesign for the spring release, with the Apple Pay and Klarna rollout in every storefront locale'\""),
    ("R2.scene.long-values", R2, "V2", "Scene: long values on every surface that cuts text (each truncation mode)", "scene", "long-values"),
    ("R2.scene.long-values-dialog", R2, "V2", "Scene: the New project dialog with long context chips", "scene", "long-values-dialog"),

    ("R3.thinking-once", R3, "V3", "Thinking state: 'Thinking…' is on screen exactly once beside the Coordinator pill without repeating 'Coordinator is thinking'", "cmd", "python3 scripts/scene_assert.py say-once 'says:Thinking…=1' 'says:Coordinator is thinking=0' has:composer-scope has:coordinator-status absent:strip absent:conv-stream \"expr:[e['path'] for e in keys('dither-field') if '/thread/' not in e['path']] == []\""),
    ("R3.strip-thinking", R3, "V3", "The phase 2 thinking scene says it once too: inline above the composer, no conversation live row and no global strip", "cmd", "python3 scripts/scene_assert.py strip-thinking --name r3-strip-thinking 'says:Thinking…=1' 'says:Coordinator is thinking=0' 'text:coordinator-status~Thinking…' has:composer-scope absent:strip absent:conv-stream"),
    ("R3.sidebar-goal", R3, "V3", "Sidebar: Adaptive 2-Line Status-First rows show live status on `:status` (goal in tooltip), fall back to `:goal` when idle, keep Paused beside the name, and keep uniform 2-line height", "cmd", "python3 scripts/scene_assert.py say-once \"expr:(el('project:checkout-redesign').get('help') or '').startswith('Ship the new checkout flow')\" 'text:project:checkout-redesign:status~Ready for review' 'text:project:billing-audit:status~Done · 1 thread' 'text:project:design-system:paused~Paused' 'text:project:design-system:goal~Tokens, type scale' \"expr:not any(w in t for t in texts('project:*:goal') for w in ['thinking', 'working', 'Paused'])\" \"expr:len({round(e['rect'][3], 1) for e in keys('project:*') if e['key'].count(':') == 1}) == 1\" \"expr:not any('status-mark' in e['path'] for e in under('project:checkout-redesign'))\""),
    ("R3.dispatch-card", R3, "V3", "Conversation thread cards are dispatch records: no state label, title with id in tooltip, live state in right rail", "cmd", "python3 scripts/scene_assert.py dispatch-records \"expr:not any(w in t for t in texts('thread-card:t-0002') for w in ['Working', 'Ready for review', 'Waiting on you', 'Queued', 'Idle', 'Resolved', 'Landing', 'Parked', 'Merging', 'Done'])\" absent:board absent:needs-progress-folded has:needs-line:t-0002 'text:thread-card:t-0002:title~Add Apple Pay button to cart' \"expr:not any('t-0002' in t for t in texts('thread-card:t-0002*'))\" \"expr:el('thread-card:t-0002:title')['help'] == 'Add Apple Pay button to cart · t-0002'\" 'text:thread-card:t-0002:asked~Add the Apple Pay button' \"expr:not any('loom/' in t for t in texts('thread-card:*'))\""),
    ("R3.handoff-card", R3, "V3", "The handoff card is titled 'Started fresh' with the subline naming the summary author", "cmd", "python3 scripts/scene_assert.py handoff-packet --name r3-handoff-packet \"expr:texts('handoff:8:title') == ['Started fresh']\" 'text:handoff:8:subline~A new pi session · written by pi (claude-haiku-5-5), one call, no tools'"),
    ("R3.handoff-continued", R3, "V3", "The 'Continued as a new thread' variant keeps its own wording in the same two-line shape", "cmd", "python3 scripts/scene_assert.py handoff-continued \"expr:texts('handoff:8:title') == ['Continued as a new thread']\" 'text:handoff:8:subline~As Continue the flaky checkout fix, a new pi session · written by pi (claude-haiku-5-5), one call, no tools'"),
    ("R3.scene.say-once", R3, "V3", "Scene: the coordinator thinking said once, with the sidebar's goals", "scene", "say-once"),
    ("R3.scene.dispatch-records", R3, "V3", "Scene: thread cards as dispatch records beside the queue", "scene", "dispatch-records"),
    ("R3.scene.handoff-continued", R3, "V3", "Scene: the handoff card's 'Continued as a new thread' variant", "scene", "handoff-continued"),
    ("R3.scene.handoff-card", R3, "V3", "Scene: the handoff card with its packet closed", "scene", "handoff-card"),
    ("R3.handoff-card-shown", R3, "V3", "The handoff card in view: its title says 'Started fresh', its subline 'A new pi session'", "cmd", "python3 scripts/scene_assert.py handoff-card 'text:handoff:8:title~Started fresh' 'text:handoff:8:subline~A new pi session' \"expr:len([t for t in texts('thread') if t == 'Fix flaky checkout total test']) == 0 and texts('thread-title') == ['Fix flaky checkout total test']\""),

    ("R4.composers-idle", R4, "V4", "Each composer idle: 'Send' on the send control, tooltip the Enter rule, no hint paragraph, no Stop", "cmd", "python3 scripts/scene_assert.py composer-idle 'text:composer-send~Send' \"expr:el('composer-send')['help'] == 'Enter sends · Shift+Enter adds a line'\" absent:composer-hint absent:composer-stop 'says:Goes straight to this thread=0' 'says:Enter sends=0' && python3 scripts/scene_assert.py composer-idle-thread 'text:thread-composer-send~Send' \"expr:el('thread-composer-send')['help'] == 'Enter sends to this thread · Shift+Enter adds a line'\" absent:thread-composer-hint 'says:Goes straight to this thread=0'"),
    ("R4.composers-midturn", R4, "V4", "Each composer mid-turn: 'Queue' with Stop beside it on coordinator, 'Queue' with secondary 'Steer' on thread", "cmd", "python3 scripts/scene_assert.py composer-midturn 'text:composer-send~Queue' has:composer-stop help:composer-stop \"expr:el('composer-send')['help'].startswith('Enter queues this behind the coordinator') and 'Cmd+Enter stops the turn and sends' in el('composer-send')['help']\" \"expr:rect('composer-stop')[0] + rect('composer-stop')[2] <= rect('composer-send')[0] + 0.5\" absent:composer-hint && python3 scripts/scene_assert.py composer-midturn-thread 'text:thread-composer-send~Queue' 'text:thread-composer-steer~Steer' \"expr:el('thread-composer-send')['help'] == 'Enter queues for after this turn · Cmd+Shift+Enter steers now · Cmd+Enter stops and sends'\" \"expr:el('thread-composer-steer')['help'] == 'Steer the running turn (Cmd+Shift+Enter)'\" absent:thread-composer-hint"),
    ("R4.composer-fits-900", R4, "V4", "At 900x600, idle and mid-turn, nothing in either composer leaves its composer", "cmd", "python3 scripts/scene_assert.py composer-midturn --size 900x600 --name composer-midturn-900x600 has:composer-stop \"expr:[(c, e.get('key')) for c in ('composer',) for e in under(c) if e['rect'][2] > 0 and (e['rect'][0] < rect(c)[0] - 0.5 or e['rect'][0] + e['rect'][2] > rect(c)[0] + rect(c)[2] + 0.5 or e['rect'][1] < rect(c)[1] - 0.5 or e['rect'][1] + e['rect'][3] > rect(c)[1] + rect(c)[3] + 0.5)] == []\" && python3 scripts/scene_assert.py composer-midturn-thread --size 900x600 --name composer-midturn-thread-900x600 \"expr:[(c, e.get('key')) for c in ('thread-composer',) for e in under(c) if e['rect'][2] > 0 and (e['rect'][0] < rect(c)[0] - 0.5 or e['rect'][0] + e['rect'][2] > rect(c)[0] + rect(c)[2] + 0.5 or e['rect'][1] < rect(c)[1] - 0.5 or e['rect'][1] + e['rect'][3] > rect(c)[1] + rect(c)[3] + 0.5)] == []\" && python3 scripts/scene_assert.py composer-idle --size 900x600 --name composer-idle-900x600 \"expr:[(c, e.get('key')) for c in ('composer',) for e in under(c) if e['rect'][2] > 0 and (e['rect'][0] < rect(c)[0] - 0.5 or e['rect'][0] + e['rect'][2] > rect(c)[0] + rect(c)[2] + 0.5 or e['rect'][1] < rect(c)[1] - 0.5 or e['rect'][1] + e['rect'][3] > rect(c)[1] + rect(c)[3] + 0.5)] == []\" && python3 scripts/scene_assert.py composer-idle-thread --size 900x600 --name composer-idle-thread-900x600 \"expr:[(c, e.get('key')) for c in ('thread-composer',) for e in under(c) if e['rect'][2] > 0 and (e['rect'][0] < rect(c)[0] - 0.5 or e['rect'][0] + e['rect'][2] > rect(c)[0] + rect(c)[2] + 0.5 or e['rect'][1] < rect(c)[1] - 0.5 or e['rect'][1] + e['rect'][3] > rect(c)[1] + rect(c)[3] + 0.5)] == []\""),
    ("R4.readonly-card", R4, "V4", "A read-only import says why inside its composer card", "cmd", "python3 scripts/scene_assert.py import-readonly --name r4-import-readonly 'inside:thread-composer-readonly<thread-composer' 'text:thread-composer-readonly~cannot be resumed here' absent:thread-composer-hint absent:thread-composer-send"),
    ("R4.checkpoints-four", R4, "V4", "Checkpoints sheet with Start and four checkpoints: four Revert controls, none on Start", "cmd", "python3 scripts/scene_assert.py thread-checkpoints --name r4-thread-checkpoints 'count:checkpoint:*:revert=4' absent:checkpoint:1:revert 'absent:checkpoint:*:files' 'absent:checkpoint:*:both' 'text:checkpoints-blocked~Files changed outside this thread since its last turn. Commit or move them, then revert.' has:checkpoints-blocked-details absent:checkpoints-blocked-more 'says:Nothing was reverted=0'"),
    ("R4.checkpoints-menu", R4, "V4", "The open Revert menu: Revert files, Revert chat, Revert both under its trigger", "cmd", "python3 scripts/scene_assert.py checkpoints-menu has:checkpoint:3:files has:checkpoint:3:chat has:checkpoint:3:both 'text:checkpoint:3:both~Revert both' \"expr:rect('checkpoint-menu:3-menu')[1] >= rect('checkpoint:3:revert')[1] + rect('checkpoint:3:revert')[3] - 0.5\" \"expr:abs(rect('checkpoint-menu:3-menu')[0] + rect('checkpoint-menu:3-menu')[2] - rect('checkpoint:3:revert')[0] - rect('checkpoint:3:revert')[2]) < 1.0\""),
    ("R4.checkpoints-details", R4, "V4", "Details opens the hub's full explanation under the one sentence", "cmd", "python3 scripts/scene_assert.py checkpoints-details 'text:checkpoints-blocked-more~Nothing was reverted' 'text:checkpoints-blocked-more~src/cart/total.ts'"),
    ("R4.tooltips-main", R4, "V4", "Main screen: every icon-only control has a tooltip (toolbar settings, queue toggle, sidebar toggle)", "cmd", "python3 scripts/scene_assert.py conversation --name r4-conversation help:settings-open help:needs-toggle help:sidebar-toggle"),
    ("R4.tooltips-thread", R4, "V4", "Thread panel and composers: back, thread actions, Stop and queued messages' remove controls have tooltips", "cmd", "python3 scripts/scene_assert.py thread-open --name r4-thread-open help:thread-back help:thread-menu && python3 scripts/scene_assert.py composer-queue --name r4-composer-queue 'help:cqueue:*:remove' help:composer-stop && python3 scripts/scene_assert.py composer-queue-thread --name r4-composer-queue-thread 'help:tqueue:*:remove'"),
    ("R4.tooltips-cards", R4, "V4", "Cards and lists: suggestion Start, library reveal/remove, comment delete, safeguard menu, chip remove, icon tiles and sidebar dots have tooltips", "cmd", "python3 scripts/scene_assert.py suggestions --name r4-suggestions 'has:suggest:*:start:*' 'help:suggest:*:start:*' && python3 scripts/scene_assert.py context --name r4-context 'has:context-reveal:*' 'help:context-reveal:*' 'help:context-remove:*' && python3 scripts/scene_assert.py review-comments --name r4-review-comments 'has:comment:*:delete' 'help:comment:*:delete' && python3 scripts/scene_assert.py review-checks --name r4-review-checks 'has:check:*:menu' 'help:check:*:menu' && python3 scripts/scene_assert.py long-values-dialog --name r4-long-values-dialog has:np-repo:0-remove 'help:np-*-remove' && python3 scripts/scene_assert.py settings-icon --name r4-settings-icon has:customize-symbol:layers 'help:customize-symbol:*' 'help:customize-color:*' && python3 scripts/scene_assert.py say-once --name r4-say-once has:status help:status"),
    ("R4.scene.composer-idle", R4, "V4", "Scene: the coordinator composer idle, its send control labelled Send", "scene", "composer-idle"),
    ("R4.scene.composer-idle-thread", R4, "V4", "Scene: the thread composer idle, its send control labelled Send", "scene", "composer-idle-thread"),
    ("R4.scene.composer-midturn", R4, "V4", "Scene: the coordinator composer mid-turn: Stop beside Queue", "scene", "composer-midturn"),
    ("R4.scene.composer-midturn-thread", R4, "V4", "Scene: the thread composer mid-turn: Stop, secondary Steer, and primary Queue", "scene", "composer-midturn-thread"),
    ("R4.scene.checkpoints-menu", R4, "V4", "Scene: the Checkpoints sheet with one Revert menu open over it", "scene", "checkpoints-menu"),
    ("R4.scene.checkpoints-details", R4, "V4", "Scene: a stopped revert with its Details open", "scene", "checkpoints-details"),

    ("R5.settings-general", R5, "V5", "Settings General and Workflow: no Save or Discard control, copy in user terms", "cmd", "python3 scripts/scene_assert.py settings-general --name r5-settings-general \"expr:not any(('save' in e['key'] or 'discard' in e['key']) for e in keys('settings*'))\" && python3 scripts/scene_assert.py settings-agents --name r5-settings-agents \"expr:not any(('save' in e['key'] or 'discard' in e['key']) for e in keys('settings*'))\" 'says:Default model for new threads.=1' says:JSON=0 'says:structured reply=0'"),
    ("R5.sidebar-icons", R5, "V5", "Every built-in icon in the sidebar at its own 28 pt mark, light and dark", "cmd", "python3 scripts/scene_assert.py sidebar-icons-all --size 1280x1100 'count:project-icon:*=10' \"expr:all(abs(e['rect'][2] - 28) < 0.5 and abs(e['rect'][3] - 28) < 0.5 for e in keys('project-icon:*'))\" 'expr:all(r[1] + r[3] <= vh for r in (e[\"rect\"] for e in keys(\"project-icon:*\")))'"),
    ("R5.banner", R5, "V5", "The Review page's safeguards span the content width; every row action is at least 24 pt", "cmd", "python3 scripts/scene_assert.py review-checks --name r5-review-checks \"expr:rect('review-checks')[2] >= rect('review')[2] - 48\" \"expr:all(rect(e['key'])[2] >= 24 and rect(e['key'])[3] >= 24 for e in keys('check:*:menu'))\" 'count:check:*:ref=1' 'text:check:1:ref~src/cart/total.ts:15-16'"),
    ("R5.scene.overview-states", R5, "V5", "Scene: the Overview sheet", "scene", "overview-states"),
    ("R5.scene.sidebar-icons-all", R5, "V5", "Scene: every built-in icon in the sidebar", "scene", "sidebar-icons-all"),
    ("R5.banner-says-once", R5, "V5", "Each safeguard is named once, by its row, and the count says how many are verified", "cmd", "python3 scripts/scene_assert.py review-checks --name r5-review-checks 'says:Do the whole sum in integer cents=1' 'text:review-checks-count~1 of 4 verified'"),

    ("R6.code-whole-scene", R6, "V6", "code-wrap at 1280x800: the code span is one mark, one line tall, inside the thread", "cmd", "python3 scripts/scene_assert.py code-wrap 'count:item:2:code:0=1' \"expr:rect('item:2:code:0')[3] < 30\" 'inside:item:2:code:0<main-pane'"),
    ("R6.composer-900", R6, "V6", "At 900x560 both composers' actions lie inside the composer and the queue floats", "cmd", "python3 scripts/scene_assert.py conversation --size 900x560 --name r6-conversation-900x560 'inside:composer-send<composer' 'inside:composer-actions<composer' && python3 scripts/scene_assert.py thread-open --size 900x560 --name r6-thread-open-900x560 'inside:thread-composer-send<thread-composer' 'inside:thread-composer-actions<thread-composer' \"expr:rect('inspector-pane')[2] < 1 and rect('main-pane')[2] >= 460\""),
    ("R6.rail-empty", R6, "V6", "rail-empty: a fresh project with no threads has the rail hidden and the conversation using the width", "cmd", "python3 scripts/scene_assert.py rail-empty \"expr:rect('inspector-pane')[2] < 1\" \"expr:rect('main-pane')[2] >= vw - 248 - 8.5\" has:needs-toggle"),
    ("R6.rail-empty-opened", R6, "V6", "rail-empty-opened: the Overview sheet opened on a fresh project is a 640 pt dialog with Plan and Files tabs", "cmd", "python3 scripts/scene_assert.py rail-empty-opened \"expr:rect('overview-dialog')[2] >= 640\" 'text:overview-tabs~Plan' 'text:overview-tabs~Files' has:plan-empty"),
    ("R6.chrome-scenes", R6, "V6", "review uses the unified 3-pane breadcrumb with 40 pt review-header, while settings-general keeps Back in page-header", "cmd", "python3 scripts/scene_assert.py review --name r6-review 'inside:review-back<toolbar-path' 'inside:review-crumb<toolbar-path' 'text:title~Checkout redesign' \"expr:abs(rect('review-header')[3] - 40) < 0.5\" && python3 scripts/scene_assert.py settings-general --name r6-settings-general \"expr:rect('settings-back')[1] >= 56\" 'inside:settings-back<page-header' 'inside:page-title<page-header' 'text:title~Checkout redesign'"),
    ("R6.scene.rail-empty", R6, "V6", "Scene: a fresh project, rail hidden", "scene", "rail-empty"),
    ("R6.scene.rail-empty-opened", R6, "V6", "Scene: a fresh project with the Overview sheet open", "scene", "rail-empty-opened"),
    ("R6.overview-sheet-height", R6, "V6", "The Overview sheet is one height on every tab and fits the 900x560 minimum window", "cmd", "for s in overview-groups context; do python3 scripts/scene_assert.py $s --name sheet-$s \"expr:abs(rect('overview-dialog')[3] - 560) < 1\" || exit 1; python3 scripts/scene_assert.py $s --size 900x560 --name sheet-$s-min \"expr:rect('overview-dialog')[1] >= 16 and rect('overview-dialog')[1] + rect('overview-dialog')[3] <= vh - 16 + 0.5\" || exit 1; done"),
    ("R6.scene.code-wrap", R6, "V6", "Scene: inline code at a line end in the thread panel", "scene", "code-wrap"),

    # ---- Generative UI & Tier 1/2 scenes ----
    ("GENUI.scene.openui", R6, "V6", "Scene: a coordinator reply with a generative UI block and a malformed block shown as code", "scene", "openui"),
    ("GENUI.scene.openui-confirm", R6, "V6", "Scene: a generated view's confirm-marked button asks the user before its action runs", "scene", "openui-confirm"),
    ("T1.3.scene.scope-outside", T1, "T1.3", "Scene: outside-worktree permission card with reason and narrow grant", "scene", "permission-scope-outside"),
    ("T1.3.scene.settings-grants", T1, "T1.3", "Scene: Settings > Workflow listing active permission grants", "scene", "settings-grants"),
    ("T2.2.scene.genui", T2, "T2.2", "Scene: stored GenUI cards shown as fallback text", "scene", "stored-cards"),
    ("T2.3.scene.annotations", T2, "T2.3", "Scene: the Cite popover and the thread composer's citation chip", "scene", "prose-annotations"),
    ("T2.3.scene.cite-chip", T2, "T2.3", "Scene: a selection in a thread reply with only the floating Cite chip", "scene", "prose-cite-chip"),
    ("T2.3.scene.cite-chip-coordinator", T2, "T2.3", "Scene: a selection in a coordinator reply under six turns with only the floating Cite chip above it", "scene", "prose-cite-chip-coordinator"),
    ("T2.3.scene.annotations-coordinator", T2, "T2.3", "Scene: numbered citation chips over the coordinator composer", "scene", "prose-annotations-coordinator"),
    ("T2.4.scene.palette", T2, "T2.4", "Scene: Cmd+K command palette open", "scene", "palette-open"),
    ("T2.5.scene.pills", T2, "T2.5", "Scene: status pills across all four tones", "scene", "status-pills"),
    ("T2.6.scene.write-error", T2, "T2.6", "Scene: Settings > General with inline write error", "scene", "write-error-inline"),
    ("T2.6.scene.latest", T2, "T2.6", "Scene: long conversation scrolled up showing Latest pill", "scene", "long-transcript-scrolled"),
    ("T2.7.scene.loom-settings", T2, "T2.7", "Scene: Loom Settings > General", "scene", "loom-settings"),
    ("T2.7.scene.loom-settings-agents", T2, "T2.7", "Scene: Loom Settings > Agents with new-project defaults", "scene", "loom-settings-agents"),
    ("T2.7.scene.loom-settings-no-project", T2, "T2.7", "Scene: Loom Settings with no project", "scene", "loom-settings-no-project"),
]


# Every test in the workspace runs in the gate, not only the ones a check above names. A check
# names tests by filter, and a test executable runs only the filters that name it, so a new test
# binary (or a new test in a filtered one) used to be skipped without a word. Each crate's lib,
# bins and `tests/*.rs` get one `ALL.` check that runs the whole executable once; the named checks
# above still report against their own tests from the same run.
#
# A target leaves the gate only here, with the reason.
UNGATED_TARGETS = {
    # "<package>/<test target>": "why it cannot run headless, in parallel, in the gate",
}


def _bin_has_tests(src):
    """Whether src/main.rs, or a module it declares, has unit tests (they build only with --bins)."""
    main = (src / "main.rs").read_text()
    files = [src / "main.rs"]
    for m in re.finditer(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;", main, re.M):
        files += [src / f"{m.group(1)}.rs", src / m.group(1) / "mod.rs"]
    return any(f.exists() and "#[cfg(test)]" in f.read_text() for f in files)


def discovered_checks():
    out = []
    for crate_dir in sorted((ROOT / "crates").iterdir()):
        if not (crate_dir / "Cargo.toml").exists():
            continue
        pkg = package_name_from_manifest(crate_dir / "Cargo.toml")
        targets = []
        if (crate_dir / "src" / "lib.rs").exists():
            targets.append(("lib", "--lib"))
        # A binary's own unit tests: in main.rs or the modules it declares (loomctl, loom-fakeagent).
        if (crate_dir / "src" / "main.rs").exists() and _bin_has_tests(crate_dir / "src"):
            targets.append(("bins", "--bins"))
        for t in sorted((crate_dir / "tests").glob("*.rs")):
            targets.append((t.stem, f"--test {t.stem}"))
        for name, scope in targets:
            if f"{pkg}/{name}" in UNGATED_TARGETS:
                continue
            out.append((f"ALL.{pkg}.{name}", 99, "infra", f"Every test in {pkg} {name} passes", "test", f"-p {pkg} {scope}"))
    return out


# Keys each scene must contain (flat, stable; see docs/keys.md).
SCENE_KEYS = {
    "image-composer": ["composer-tiles", "composer-tile:0", "composer-tile:0:remove", "composer-tile:1", "entry:1:tiles", "entry:1:tile:0", "entry:1:tile:1"],
    "image-thread": ["thread-composer-tiles", "thread-composer-tile:0", "thread-composer-tile:0:remove"],
    "image-viewer": ["viewer", "viewer-header", "viewer-image", "viewer-close"],
    "openui-confirm": ["confirm-dialog", "confirm-openui-says", "confirm-openui-does", "confirm-cancel", "confirm-openui", "close"],
    "openui": ["conv-list", "entry:2", "entry:2:openui:0", "entry:2:openui:0:btn:0", "entry:2:openui:0:btn:1", "entry:2:openui:0:btn:2", "composer-input"],
    "openui-polish": ["conv-list", "entry:2", "entry:2:openui:0", "entry:2:openui:0:btn:0", "composer-input"],
    "openui-phase1-viz": ["conv-list", "entry:2", "entry:2:openui:0", "composer-input"],
    "openui-phase1-interactive": ["conv-list", "entry:2", "entry:2:openui:0", "entry:2:openui:0:tabs:0", "entry:2:openui:0:disc:0", "entry:2:openui:0:tbl:0:filter", "entry:2:openui:0:answered", "entry:2:openui:0:unlock", "composer-input"],
    "openui-phase2-forms": ["conv-list", "entry:2", "entry:2:openui:0", "entry:2:openui:0:expand", "entry:2:openui:0:field:service", "entry:2:openui:0:field:env", "entry:2:openui:0:field:replicas:inc", "entry:2:openui:0:field:canary", "composer-input"],
    "mermaid": ["conv-list", "entry:2", "entry:2:diagram-copy:0", "composer-input"],
    "empty": ["sidebar-new", "empty-new"],
    "welcome-fresh": ["conv-welcome", "conv-welcome-goal", "conv-how", "conv-how:say", "conv-how:threads", "conv-how:asks", "conv-starters", "conv-starter:0", "conv-starter:3"],
    "welcome-threads": ["conv-welcome", "conv-standing", "conv-starters", "conv-starter:2"],
    "new-project": ["np-name", "np-goal", "np-create", "np-add-repo", "np-files-note", "np-disclosure", "np-explore", "np-explore-help"],
    "toast": ["toast:1", "toast:2", "close"],
    "conversation": ["composer-input", "composer-send", "conv-list", "entry:1", "entry:2", "thread-card:t-0001", "sidebar-new", "project:checkout-redesign", "needs-toggle"],
    "suggestions": ["suggest:3:start:1", "suggest:3:start-all", "proposal:4:apply", "proposal:4:dismiss"],
    "overview-groups": ["overview-dialog", "overview-tabs", "overview-icon", "plan-empty"],
    "thread-unread": ["thread-back", "thread-back-unread", "needs-coordinator-unread"],
    "terminal-open": ["terminal", "terminal-card", "terminal-header", "terminal-scope", "terminal-cwd", "terminal-branch", "terminal-clear", "terminal-menu", "terminal-hide", "terminal-grid", "terminal-screen", "terminal-toggle", "thread-composer-input"],
    "thread-open": ["thread-header", "thread-strip", "thread-back", "thread-title", "thread-details", "thread-menu", "thread-composer-input", "thread-list", "item:1", "thread-review", "thread-state"],
    "thread-steps": ["thread-steps", "thread-steps-count", "thread-details-popover", "thread-steps-list", "thread-step:1", "thread-step:3", "thread-working", "needs-line:t-0002:steps", "needs-line:t-0002:sub"],
    "thread-steps-long": ["thread-steps", "thread-steps-count", "thread-details-popover", "thread-steps-list", "thread-step:1", "thread-step:12"],
    "permission": ["perm:req-1:allow", "perm:req-1:allow-session", "perm:req-1:deny", "thread-reason"],
    "context": ["context-add", "context-add-folder", "context-item:f-1", "context-item:f-1:name", "context-item:f-3", "context-item:f-4:sub", "context-reveal:f-1", "context-remove:f-1"],
    "overview-files-images": ["files-thread:t-0005", "files-file:t-0005:screens/queue-dark.png", "files-file:t-0005:screens/queue-dark.png:reveal", "files-file:t-0005:incidents-q3.md:name", "files-file:t-0005:incidents-q3.md:sub"],
    "overview-files": ["files-search", "files-library:head", "files-thread:t-0002:head", "files-thread:t-0002:open", "files-thread:t-0002:all", "files-file:t-0002:docs/apple-pay.md:name", "files-file:t-0002:docs/apple-pay.md:sub", "files-file:t-0002:cart/Cart.tsx:reveal", "context-reveal:f-1", "context-remove:f-1", "files-thread:t-0005", "files-file:t-0005:incidents-q3.md"],
    "overview-plan": ["plan-tab", "plan-progress", "plan-freshness", "plan-section:1:head", "plan-step:0:thread", "plan-step:2:mark", "plan-step:4:label", "needs-sheet-plan"],
    "overview-plan-empty": ["plan-empty", "plan-ask", "needs-sheet-plan"],
    "review": ["review-back", "review-crumb", "review-header", "review-summary", "review-branch", "review-facts", "review-merge", "review-menu", "review-diff"],
    "settings-general": ["settings-tabs", "settings-general", "settings-name", "settings-instructions-input", "settings-goal", "settings-icon", "settings-instructions-count", "settings-disclosure"],
    "settings-agents": ["settings-tabs", "settings-workflow", "settings-coord-model", "settings-coord-effort", "settings-thread-model", "settings-thread-effort"],
    "settings-workflow": ["settings-tabs", "settings-workflow", "settings-permission-mode", "settings-grants", "settings-max-parallel", "settings-go-ahead", "settings-auto-continue", "settings-pull-requests", "settings-notifications"],
    "settings-memory": ["settings-memory-enabled", "settings-memory-file:decisions.md", "settings-memory-input", "settings-memory-undo", "settings-memory-index"],
    "settings-usage": ["settings-manage", "settings-usage", "settings-usage-cost-per-landed", "settings-usage-cost-per-landed-value"],
    "settings-manage": ["settings-manage", "settings-pause", "settings-restart", "settings-archive", "settings-delete", "settings-usage"],
    "pi-permission-waiting": ["thread-state", "perm:pi-gate-1:allow", "perm:pi-gate-1:allow-session", "perm:pi-gate-1:deny", "needs-perm:pi-gate-1:allow"],
    "paused": ["banner-paused", "banner-resume"],
    "cli-missing": ["banner-cli-missing", "banner-recheck"],
    "route-choice": ["route:9:answer", "route:9:new", "route:9:existing", "banner-restart"],
    "strip-quiet": ["composer", "composer-scope", "conv-list"],
    "strip-thinking": ["composer-scope", "coordinator-status", "conv-list"],
    "strip-tool": ["composer-scope", "needs-line:t-0002"],
    "strip-waiting": ["composer-scope", "needs-ask:t-0002", "needs-perm:req-1:allow"],
    "strip-parked": ["composer-scope", "needs-line:t-0002"],
    "composer-queue": ["composer-queue", "cqueue:1", "cqueue:1:remove", "cqueue:2", "composer-send", "composer-stop"],
    "composer-queue-thread": ["thread-queue", "tqueue:5", "tqueue:5:remove", "tqueue:5:send", "thread-composer-send"],
    "thread-checkpoints": ["checkpoints-dialog", "checkpoints", "checkpoints-blocked", "checkpoints-blocked-details", "checkpoint:4", "checkpoint:3", "checkpoint:3:revert", "checkpoint:5:revert"],
    "review-comments": ["review-comments-count", "review-send-comments", "comment:1", "comment:1:resolve", "comment:1:delete", "comment:4", "comment:4:moved", "comment:2", "review-adrift", "comment:3", "comment-draft", "comment-draft-input", "comment-draft-save", "comment-draft-cancel"],
    "review-explain-first": ["review-merge", "review-menu", "review-diff", "diff-tier:2", "diff-tier:3"],
    "review-nit-edit": ["review-diff", "nit-edit-card", "nit-edit-input", "nit-edit-save", "nit-edit-cancel"],
    "thread-parked": ["thread-park", "thread-continue", "thread-state", "thread-composer-input"],
    "strip-finished": ["composer-scope", "needs-ready:t-0001"],
    "handoff-packet": ["handoff:8", "handoff:8:toggle", "handoff:8:packet", "thread-menu"],
    "handoff-preparing": ["handoff:8"],
    "thread-legacy": ["thread-legacy", "thread-readonly", "thread-continue-import", "thread-composer-readonly"],
    "pi-model-switch-parked": ["thread-park", "thread-continue", "thread-switch-model", "thread-switch-model-reason", "thread-switch-model-google/gemini-4-argon"],
    "pi-model-pending": ["thread-composer-model", "thread-pending-model", "thread-pending-model-cancel", "thread-pending-model-force", "thread-model-notice"],
    "pi-model-menu-curated": ["model-deck-popover", "model-deck-item:anthropic/claude-opus-4-8", "model-deck-item:google/gemini-4-argon", "model-deck-manage"],
    "pi-model-menu": ["thread-menu-resolve", "thread-menu-checkpoints", "thread-menu-fork", "thread-menu-fresh", "thread-menu-editor", "thread-menu-reveal", "thread-menu-copy-id", "thread-pending-model"],
    "thread-midturn-model-switch": ["model-deck-popover", "model-deck-pending-switch", "model-deck-cancel-switch", "model-deck-after-turn", "model-deck-force-switch", "thread-pending-model", "thread-pending-model-force"],
    "coord-midturn-model-switch": ["model-deck-popover", "model-deck-pending-switch", "model-deck-cancel-switch", "model-deck-after-turn", "model-deck-force-switch", "coord-pending-model", "coord-pending-model-cancel", "coord-pending-model-force"],
    "import-thread": ["thread-imported", "thread-imported-where", "thread-imported-rules", "thread-review", "item:7"],
    "import-readonly": ["thread-readonly", "thread-continue-import", "thread-imported-rules", "thread-composer-input"],
    "review-checks": ["review-merge", "review-ask-verify", "review-checks", "review-checks-count", "review-check-list", "check:1", "check:1:status", "check:1:origin", "check:1:evidence", "check:1:ref", "check:1:menu", "check:2:confirm", "check:3:confirm", "check:4:confirm", "review-check-input", "review-check-add"],
    "review-checks-done": ["review-merge", "review-safeguards", "review-safeguards-count"],
    "review-checks-empty": ["review-merge", "review-safeguards", "review-safeguards-count"],
    "review-checks-menu": ["review-merge", "review-ask-verify", "check:2:menu-confirm", "check:2:menu-recheck", "check:2:menu-remove"],
    "review-advisor-findings": ["review-menu", "review-advisor-receipt", "review-advisor-toggle", "review-advisor-details", "review-advisor-finding:0", "review-advisor-finding:1", "review-advisor-prev", "review-advisor-next", "review-advisor-inline", "review-advisor-fix:0", "review-advisor-inline-fix:0", "review-ask-verify", "check:1"],
    "review-advisor-clean": ["review-menu", "review-advisor-receipt", "review-advisor-toggle", "review-merge"],
    "thread-advisor-receipt": ["thread-advisor-receipt", "thread-advisor-toggle", "thread-header"],
    "composer-model-deck": ["composer-model", "composer-effort", "composer-advisor", "model-deck-popover", "model-deck-close", "model-deck-manage"],
    "composer-advisor-popover": ["composer-model", "composer-effort", "composer-advisor", "advisor-popover", "advisor-popover-policy", "advisor-popover-explain", "advisor-popover-settings"],
    "thread-advisor-same-model": ["thread-composer-model", "thread-composer-effort", "thread-composer-advisor", "advisor-popover", "advisor-popover-policy", "advisor-popover-explain", "advisor-popover-run"],
    "thread-advisor-running": ["thread-composer-model", "thread-composer-effort", "thread-composer-advisor", "thread-advisor-receipt"],
    "check-suggestions": ["safeguards-receipt:10", "safeguards-receipt:10:open", "safeguards-receipt:10:text", "safeguards-receipt:10:undo"],
    "settings-icon": ["settings-tabs", "settings-icon", "settings-icon-current", "customize-preview", "customize-name", "customize-symbols", "customize-colors", "customize-symbol:layers", "customize-symbol:terminal", "customize-color:indigo", "customize-color:teal", "customize-save"],
    "sidebar-icons": ["project:checkout-redesign", "project-icon:checkout-redesign", "project-icon:billing-audit", "project-icon:design-system", "project-icon:onboarding-emails", "project-icon:roadmap-2026", "project-icon:search-ranking", "project-icon:docs-site", "project-icon:kanji-notes"],
    "settings-notify": ["loom-settings-general", "settings-notify", "settings-notify-test", "settings-notify-result", "settings-notify-permission", "settings-notify-open-system"],
    "settings-environment": ["settings-repos", "settings-repo:storefront", "settings-repo-setup:storefront", "settings-repo-setup:api", "settings-repo:design-tokens", "settings-repo-worktree:design-tokens", "settings-repo-add"],
    "permission-two": ["needs-ask:t-0002:viewing", "needs-perm:req-2:allow", "perm:req-1:allow", "perm:req-1:tile", "thread"],
    "strip-crowded": ["needs-ask:t-0003", "coordinator-status", "composer-scope", "needs-line:t-0002"],
    "long-values": ["thread-title", "thread-back", "thread-composer-target", "thread-composer-model", "thread-meta-place", "item:9:detail", "item:10:detail", "title"],
    "long-values-dialog": ["np-repo:0", "np-repo:0:path", "np-repo:0-remove", "np-file:0:path", "np-file:1:path", "np-file:1-remove"],
    "say-once": ["composer-scope", "coordinator-status", "project:checkout-redesign:status", "project:design-system:paused", "project:design-system:goal", "project:search-ranking:status"],
    "dispatch-records": ["thread-card:t-0001", "thread-card:t-0002", "thread-card:t-0002:asked", "needs-line:t-0002"],
    "ready-chain": ["composer-scope", "needs-ready-group", "needs-ready:t-0001", "needs-land:t-0001", "needs-ready-indent:t-0007", "needs-ready-toggle:t-0007", "board-ready-details:t-0007", "needs-line:t-0008:stop-waiting"],
    "handoff-card": ["handoff:8", "handoff:8:title", "handoff:8:subline", "handoff:8:toggle"],
    "handoff-continued": ["handoff:8", "handoff:8:title", "handoff:8:subline", "handoff:8:toggle"],
    "composer-idle": ["composer", "composer-send"],
    "composer-idle-thread": ["thread-composer", "thread-composer-send"],
    "composer-midturn": ["composer-send", "composer-stop"],
    "composer-midturn-thread": ["thread-composer-send", "thread-composer-steer", "thread-stop"],
    "checkpoints-menu": ["checkpoint:3:revert", "checkpoint:3:files", "checkpoint:3:chat", "checkpoint:3:both", "checkpoint:5:revert"],
    "checkpoints-details": ["checkpoints-blocked", "checkpoints-blocked-details", "checkpoints-blocked-more"],
    "overview-states": ["overview-dialog", "overview-tabs", "overview-icon", "plan-empty"],
    "sidebar-icons-all": ["project-icon:checkout-redesign", "project-icon:telemetry", "project-icon:support-macros", "project-icon:design-ops", "project-icon:qa-suite", "project-icon:rune-kit", "project-icon:home-lab"],
    "rail-empty": ["composer-input", "conv-list", "entry:2", "needs-toggle", "title", "settings-open"],
    "rail-empty-opened": ["overview-dialog", "overview-tabs", "plan-empty", "composer-input"],
    "code-wrap": ["thread-list", "item:2", "item:2:code:0", "thread-composer-input"],
    "permission-scope-outside": ["perm:req-1:scope", "perm:req-1:allow", "perm:req-1:allow-outside", "perm:req-1:deny"],
    "settings-grants": ["settings-grants", "settings-workflow"],
    "stored-cards": ["entry:8", "entry:9"],
    "prose-annotations": ["thread-notes", "note-chip:3", "cite-popover", "cite-quote", "cite-input", "cite-add"],
    "prose-cite-chip": ["cite-chip", "cite-anchor"],
    "prose-cite-chip-coordinator": ["cite-chip", "cite-anchor", "turn:16", "entry:17"],
    "prose-annotations-coordinator": ["conv-notes", "note-chip:1", "note-chip:2"],
    "palette-open": ["sidebar-palette", "palette", "palette-input", "palette-list", "palette-item:0"],
    "status-pills": ["item:2:p0", "item:2:pill:0", "item:2:pill:1", "item:2:pill:2", "item:2:pill:3", "item:2:code:0"],
    "emphasis-reply": ["item:2:p0", "item:2:pill:0", "item:2:pill:15", "item:2:mark:0", "item:2:code:0"],
    "write-error-inline": ["settings-name", "write-error:settings-name"],
    "long-transcript-scrolled": ["conv-list", "conv-latest"],
    "loom-settings": ["loom-settings", "loom-settings-tabs", "loom-settings-back", "loom-settings-scope", "loom-settings-open-project", "loom-settings-general", "settings-notify-test", "loom-settings-build-cleanup", "loom-settings-reuse-builds"],
    "loom-settings-models": ["loom-settings-models", "loom-settings-models-show-all", "loom-settings-models-group:anthropic", "loom-settings-models-group:anthropic:count", "loom-settings-models-group:google:all", "loom-settings-model-toggle:anthropic/claude-opus-4-8", "loom-settings-model-note:anthropic/claude-opus-4-8"],
    "loom-settings-agents": ["loom-settings-agents", "loom-settings-coord-model", "loom-settings-coord-effort", "loom-settings-thread-model", "loom-settings-thread-effort"],
    "loom-settings-no-project": ["loom-settings", "loom-settings-general", "settings-notify-test", "loom-settings-build-cleanup"],
}


def run(cmd, log, timeout=1800, env=None):
    t0 = time.time()
    e = dict(os.environ)
    e.update(env or {})
    try:
        p = subprocess.run(cmd, shell=True, cwd=ROOT, capture_output=True, text=True, timeout=timeout, env=e)
        out, code = p.stdout + p.stderr, p.returncode
    except subprocess.TimeoutExpired as ex:
        out, code = f"TIMEOUT after {timeout}s\n{ex.stdout or ''}{ex.stderr or ''}", 124
    log.write_text(f"$ {cmd}\n{out}\n[exit {code}, {time.time() - t0:.1f}s]\n")
    return code, out


def png_stats(path):
    """(width, height, distinct sampled byte values). Pure stdlib: enough to tell blank from drawn."""
    data = path.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        return 0, 0, 0
    pos, idat, w, h = 8, b"", 0, 0
    while pos < len(data):
        (n,) = struct.unpack(">I", data[pos:pos + 4])
        kind = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + n]
        if kind == b"IHDR":
            w, h = struct.unpack(">II", body[:8])
        elif kind == b"IDAT":
            idat += body
        pos += 12 + n
    raw = zlib.decompress(idat)
    stride = len(raw) // max(h, 1)
    seen = set()
    for row in range(0, h, 8):
        seen.update(raw[row * stride + 1:row * stride + stride:7])
    return w, h, len(seen)


def validate_tree(name, theme, tree_path):
    """Validate a rendered scene's JSON element tree for required keys, bounds, and warnings."""
    problems = []
    if not tree_path.exists():
        return [f"{theme}: missing tree JSON"]
    t = json.loads(tree_path.read_text())
    els = t.get("elements", [])
    keys = {e.get("key") for e in els if e.get("key")}
    missing = [k for k in SCENE_KEYS.get(name, []) if k not in keys]
    if missing:
        problems.append(f"{theme}: missing keys: " + ", ".join(missing))
    vw, vh = (t.get("viewport") or [1280.0, 800.0])[:2]
    for e in els:
        k, r = e.get("key"), e.get("rect") or [0, 0, 1, 1]
        if k in SCENE_KEYS.get(name, []):
            if r[2] <= 0 or r[3] <= 0:
                problems.append(f"{theme}: {k} has zero area")
            # Below the fold of a scroll viewport is fine; outside the window with no
            # scrolling ancestor is a layout bug.
            scrolls = any("scroll" in seg for seg in (e.get("path") or "").split("/")[:-1])
            if not scrolls and (r[0] < -1 or r[1] < -1 or r[0] + r[2] > vw + 1 or r[1] + r[3] > vh + 1):
                problems.append(f"{theme}: {k} is outside the window {r}")
    if t.get("warnings"):
        problems.append(f"{theme}: {len(t['warnings'])} rune warning(s): {json.dumps(t['warnings'])[:200]}")
    return problems


def parse_test_arg(args):
    """Parse a verify `test` check arg into (pkg, scope_kind, target_name, filters), or None if unsupported."""
    parts = args.split()
    pkg = None
    scope_kind = "all"
    target_name = None
    filters = []
    i = 0
    while i < len(parts):
        tok = parts[i]
        if tok == "-p" and i + 1 < len(parts):
            pkg = parts[i + 1]
            i += 2
        elif tok == "--lib":
            scope_kind = "lib"
            target_name = None
            i += 1
        elif tok == "--bins":
            scope_kind = "bin"
            target_name = None
            i += 1
        elif tok == "--test" and i + 1 < len(parts):
            scope_kind = "test"
            target_name = parts[i + 1]
            i += 2
        elif tok.startswith("-"):
            return None
        else:
            filters.append(tok)
            i += 1
    if not pkg:
        return None
    return (pkg, scope_kind, target_name, filters)


def package_name_from_manifest(manifest_path):
    text = Path(manifest_path).read_text(errors="ignore")
    in_pkg = False
    for line in text.splitlines():
        s = line.strip()
        if s.startswith("["):
            in_pkg = s == "[package]"
        elif in_pkg:
            m = re.match(r'^name\s*=\s*"([^"]+)"', s)
            if m:
                return m.group(1)
    return Path(manifest_path).parent.name


def package_has_lib(pkg):
    return any(
        (d / "src" / "lib.rs").exists() and package_name_from_manifest(d / "Cargo.toml") == pkg
        for d in (ROOT / "crates").iterdir() if (d / "Cargo.toml").exists()
    )


def build_test_executables(specs, log):
    """Compile all needed test targets in one `cargo test --no-run` pass and return artifact metadata."""
    pkgs = sorted({s[0] for s in specs})
    # If all checks target a single package and single integration/lib target, compile only that target.
    single_targets = {(s[0], s[1], s[2]) for s in specs}
    cmd = ["cargo", "test", "--no-run", "--message-format=json"]
    if len(single_targets) == 1:
        pkg, scope_kind, target_name = next(iter(single_targets))
        cmd.extend(["-p", pkg])
        if scope_kind == "lib":
            cmd.append("--lib")
        elif scope_kind == "bin":
            cmd.append("--bins")
        elif scope_kind == "test":
            cmd.extend(["--test", target_name])
        else:
            cmd.extend((["--lib"] if package_has_lib(pkg) else []) + ["--tests", "--bins"])
    else:
        for pkg in pkgs:
            cmd.extend(["-p", pkg])
        # cargo refuses --lib when no selected package has a library (loomctl alone).
        cmd.extend((["--lib"] if any(package_has_lib(p) for p in pkgs) else []) + ["--tests", "--bins"])

    t0 = time.time()
    p = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=1800)
    elapsed = time.time() - t0
    artifacts = []
    manifest_pkg_cache = {}
    compiler_errors = []
    for line in p.stdout.splitlines():
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        reason = msg.get("reason")
        if reason == "compiler-message":
            rendered = (msg.get("message") or {}).get("rendered")
            if rendered and (msg.get("message") or {}).get("level") == "error":
                compiler_errors.append(rendered.strip())
        elif reason == "compiler-artifact" and msg.get("executable") and (msg.get("profile") or {}).get("test"):
            manifest = msg.get("manifest_path") or ""
            if manifest not in manifest_pkg_cache:
                manifest_pkg_cache[manifest] = package_name_from_manifest(manifest) if manifest else ""
            target = msg.get("target") or {}
            artifacts.append({
                "pkg": manifest_pkg_cache[manifest],
                "kinds": target.get("kind") or [],
                "name": target.get("name") or "",
                "exe": msg["executable"],
                "cwd": str(Path(manifest).parent) if manifest else str(ROOT),
            })

    log_body = f"$ {' '.join(cmd)}\n{p.stderr}\n"
    if compiler_errors:
        log_body += "\n".join(compiler_errors) + "\n"
    log_body += f"[exit {p.returncode}, {elapsed:.1f}s, {len(artifacts)} test executable(s)]\n"
    log.write_text(log_body)
    if p.returncode != 0:
        err_lines = [l for l in (("\n".join(compiler_errors) + "\n" + p.stderr).splitlines()) if l.startswith("error")]
        err_msg = (err_lines[0] if err_lines else f"cargo test --no-run failed (exit {p.returncode})")[:300]
        return None, err_msg, log_body
    return artifacts, None, log_body


def matching_artifacts(artifacts, pkg, scope_kind, target_name):
    out = []
    for a in artifacts:
        if a["pkg"] != pkg:
            continue
        kinds = a["kinds"]
        if scope_kind == "lib":
            if any(k in kinds for k in ("lib", "rlib", "proc-macro")):
                out.append(a)
        elif scope_kind == "bin":
            if "bin" in kinds:
                out.append(a)
        elif scope_kind == "test":
            if "test" in kinds and a["name"] == target_name:
                out.append(a)
        else:
            out.append(a)
    return out


def parse_libtest_output(out):
    """Parse libtest stdout/stderr into (passed, failed, ignored, failure_blocks, saw_summary)."""
    passed, failed, ignored = set(), set(), set()
    failure_blocks = {}
    saw_summary = False
    cur_fail = None
    cur_lines = []
    for line in out.splitlines():
        # libtest prints `test name - should panic ... FAILED` for a `#[should_panic]` test.
        m = re.match(r"^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED|ignored)\b", line)
        if m:
            name, st = m.group(1), m.group(2)
            if st == "ok":
                passed.add(name)
            elif st == "FAILED":
                failed.add(name)
            else:
                ignored.add(name)
            continue
        m = re.match(r"^---- (\S+) stdout ----$", line)
        if m:
            if cur_fail is not None:
                failure_blocks[cur_fail] = "\n".join(cur_lines).strip()
            cur_fail = m.group(1)
            cur_lines = []
            continue
        if cur_fail is not None:
            if line == "failures:":
                failure_blocks[cur_fail] = "\n".join(cur_lines).strip()
                cur_fail = None
                cur_lines = []
            else:
                cur_lines.append(line)
        if line.startswith("test result:"):
            saw_summary = True
    if cur_fail is not None:
        failure_blocks[cur_fail] = "\n".join(cur_lines).strip()
    return passed, failed, ignored, failure_blocks, saw_summary


# Extra environment for every test executable (set once in Phase B).
TEST_ENV = {}


def pin_fakeagent(log):
    """Build `fakeagent` once and point every test at it through LOOM_FAKEAGENT_BIN.

    Otherwise each test process runs its own `cargo build --bin fakeagent`, and when that build differs
    from the one `cargo test --no-run` made, cargo swaps target/debug/fakeagent while another
    executable running in parallel tries to start it ("fakeagent not found").
    """
    code, out = run("cargo build --quiet --bin fakeagent --manifest-path crates/loom-fakeagent/Cargo.toml", log)
    target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target")
    if not target.is_absolute():
        target = ROOT / target
    bin_path = target / "debug" / "fakeagent"
    if code == 0 and bin_path.is_file():
        TEST_ENV["LOOM_FAKEAGENT_BIN"] = str(bin_path)


def _darwin_user_temp_dir():
    """Return macOS `_CS_DARWIN_USER_TEMP_DIR` via libc `confstr` (Python's `os.confstr` lacks it)."""
    if sys.platform != "darwin":
        return None
    try:
        import ctypes
        libc = ctypes.CDLL(None)
        buf = ctypes.create_string_buffer(1024)
        n = libc.confstr(65537, buf, len(buf))
        if 0 < n <= len(buf):
            return buf.value.decode("utf-8", errors="surrogateescape") or None
    except (OSError, AttributeError, ValueError):
        pass
    return None


def solo_lock_path(env=None):
    """Micro-exclusive lock for timing/GPU-sensitive steps (ui_perf, --scene-batch).
    Bypassed when LOOM_GATE_LOCK=off."""
    env = os.environ if env is None else env
    override = env.get("LOOM_GATE_LOCK")
    if override == "off":
        return None
    if override:
        p = Path(override)
        return (p / "loom-gate-solo.lock") if (p.is_dir() or override.endswith(os.sep)) else (p.parent / "loom-gate-solo.lock")
    tmp = _darwin_user_temp_dir()
    return Path(tmp or env.get("TMPDIR") or "/tmp") / "loom-gate-solo.lock"


@contextmanager
def solo_gate_lock(label="solo"):
    """Hold loom-gate-solo.lock across timing- or GPU-sensitive steps."""
    path = solo_lock_path()
    if path is None:
        yield
        return
    try:
        fd = os.open(str(path), os.O_RDWR | os.O_CREAT, 0o644)
    except OSError as e:
        print(f"verify: cannot open solo lock {path} ({e}); running unlocked", file=sys.stderr, flush=True)
        yield
        return
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            holder = ""
            try:
                holder = os.pread(fd, 512, 0).decode(errors="replace").strip()
            except OSError:
                pass
            print(f"waiting for solo gate lock ({label})" + (f" (held by {holder})" if holder else ""), file=sys.stderr, flush=True)
            fcntl.flock(fd, fcntl.LOCK_EX)
        os.ftruncate(fd, 0)
        os.pwrite(fd, f"pid {os.getpid()} {ROOT.name} {label}".encode(), 0)
        yield
    finally:
        try:
            os.ftruncate(fd, 0)
            fcntl.flock(fd, fcntl.LOCK_UN)
        finally:
            os.close(fd)


def run_test_executable(artifact, filters, log):
    """Run one compiled Rust test executable once and return its parsed test outcomes."""
    cmd = [artifact["exe"], "--color", "never"]
    if filters is not None:
        cmd.extend(filters)
    has_test_threads = bool(filters and any(
        f == "--test-threads" or f.startswith("--test-threads=") for f in filters
    ))
    raw_threads = (os.environ.get("LOOM_TEST_THREADS") or "").strip()
    if raw_threads and not has_test_threads:
        try:
            n_threads = max(1, int(raw_threads))
        except ValueError:
            n_threads = None
        if n_threads is not None:
            cmd.extend(["--test-threads", str(n_threads)])
    env = dict(os.environ)
    env.update(TEST_ENV)
    env["CARGO_MANIFEST_DIR"] = artifact["cwd"]
    env.setdefault("GIT_CONFIG_GLOBAL", "/dev/null")
    env.setdefault("GIT_CONFIG_NOSYSTEM", "1")
    for k in list(env):
        if k in ("GIT_CONFIG_COUNT", "GIT_CONFIG_PARAMETERS") or k.startswith(("GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_")):
            env.pop(k, None)
    t0 = time.time()
    try:
        p = subprocess.run(cmd, cwd=artifact["cwd"], capture_output=True, text=True, timeout=1800, env=env)
        out, code = p.stdout + p.stderr, p.returncode
    except subprocess.TimeoutExpired as ex:
        out, code = f"TIMEOUT after 1800s\n{ex.stdout or ''}{ex.stderr or ''}", 124
    secs = time.time() - t0
    log.write_text(f"$ {' '.join(cmd)}\n[cwd {artifact['cwd']}]\n{out}\n[exit {code}, {secs:.1f}s]\n")
    passed, failed, ignored, failure_blocks, saw_summary = parse_libtest_output(out)
    # A failing exit that names no failed test is a failure that this parser could not read.
    crashed = code != 0 and not (saw_summary and failed)
    return {
        "exe": artifact["exe"],
        "cmd": cmd,
        "code": code,
        "secs": secs,
        "out": out,
        "passed": passed,
        "failed": failed,
        "ignored": ignored,
        "failure_blocks": failure_blocks,
        "crashed": crashed,
        "flaky": {},
    }


def load_flaky_list(path=None):
    """scripts/flaky.json: {(crate, target, test)} allowed one solo rerun after a failure."""
    path = path or (ROOT / "scripts" / "flaky.json")
    if not Path(path).is_file():
        return set()
    out = set()
    for e in json.loads(Path(path).read_text()).get("tests", []):
        out.add((e["crate"], e["target"], e["test"]))
    return out


def is_listed_flake(listed, artifact, name):
    for crate, target, test in listed:
        if artifact["pkg"] == crate and artifact["name"] == target and (name == test or name.endswith("::" + test)):
            return True
    return False


def retry_listed_flakes(artifact, run, listed, log_dir, rerun=None):
    """Rerun each failed listed test once, alone. A passing rerun moves it from failed to flaky.
    Unlisted tests never retry. Crashed binaries (no libtest summary) are not retried here."""
    if run["crashed"] or not run["failed"]:
        return run
    rerun = rerun or run_test_executable
    for name in sorted(run["failed"]):
        if not is_listed_flake(listed, artifact, name):
            continue
        safe = re.sub(r"[^A-Za-z0-9_.-]", "_", name)
        again = rerun(artifact, ["--exact", name, "--test-threads", "1"], log_dir / f"_flaky_rerun_{artifact['pkg']}_{artifact['name']}_{safe}.log")
        if name in again["passed"] and not again["failed"]:
            run["failed"].discard(name)
            run["flaky"][name] = run["failure_blocks"].get(name, "")
    return run


def evaluate_test_check(spec, artifacts, exe_runs, log):
    pkg, scope_kind, target_name, filters = spec
    matched_arts = matching_artifacts(artifacts, pkg, scope_kind, target_name)
    if not matched_arts:
        msg = f"no test executable found for -p {pkg} {scope_kind} {target_name or ''}".strip()
        log.write_text(msg + "\n")
        return "FAIL", msg, 0.0

    matched_ok = []
    matched_fail = []
    matched_flaky = []
    fail_details = []
    crashed_runs = []
    total_secs = 0.0
    log_parts = []
    for a in matched_arts:
        r = exe_runs[a["exe"]]
        total_secs += r["secs"]
        if r["crashed"]:
            crashed_runs.append(r)
        for name in sorted(r["passed"]):
            if not filters or any(f in name for f in filters):
                matched_ok.append(name)
        for name in sorted(r["failed"]):
            if not filters or any(f in name for f in filters):
                matched_fail.append(name)
                block = r["failure_blocks"].get(name, "")
                fail_details.append((name, block))
        for name in sorted(r.get("flaky", {})):
            if not filters or any(f in name for f in filters):
                matched_flaky.append(name)
        log_parts.append(f"exe: {a['exe']} (exit {r['code']}, {r['secs']:.1f}s)")

    log_parts.append(f"filters: {filters or ['<all>']}")
    log_parts.append(f"passed ({len(matched_ok)}): {', '.join(matched_ok)}")
    if matched_fail:
        log_parts.append(f"failed ({len(matched_fail)}): {', '.join(matched_fail)}")
        for name, block in fail_details:
            log_parts.append(f"---- {name} stdout ----\n{block}")
    if matched_flaky:
        log_parts.append(f"flaky ({len(matched_flaky)}): failed, then passed a solo rerun: {', '.join(matched_flaky)}")
        for a in matched_arts:
            for name, block in exe_runs[a["exe"]].get("flaky", {}).items():
                if name in matched_flaky:
                    log_parts.append(f"---- {name} first-run stdout ----\n{block}")
    if crashed_runs:
        for r in crashed_runs:
            log_parts.append(f"CRASHED exit {r['code']}:\n{r['out'][-2000:]}")
    log.write_text("\n".join(log_parts) + "\n")

    if crashed_runs:
        r = crashed_runs[0]
        tail = [l for l in r["out"].splitlines() if "panicked" in l or "FAILED" in l or l.startswith("error")]
        return "FAIL", (tail[0] if tail else f"test binary exited {r['code']} without naming a failed test")[:300], total_secs
    if matched_fail:
        first_name, first_block = fail_details[0]
        tail = [l for l in first_block.splitlines() if "panicked" in l or "FAILED" in l or "assertion" in l or l.startswith("error")]
        detail = tail[0] if tail else (first_block.splitlines()[0] if first_block else f"{first_name} FAILED")
        return "FAIL", detail[:300], total_secs
    if not matched_ok and not matched_flaky:
        return "FAIL", "the test filter matched no tests", total_secs
    if matched_flaky:
        return "FLAKY", f"{len(matched_ok)} passed; {', '.join(matched_flaky)} failed, then passed a solo rerun (scripts/flaky.json)"[:300], total_secs
    return "PASS", f"{len(matched_ok)} test(s) passed", total_secs


def test_check(args, log):
    # `-p pkg --test bin filter1 filter2`: cargo takes one filter before `--`, the rest after it.
    parts = args.split()
    filt = [p for i, p in enumerate(parts) if not p.startswith("-") and (i == 0 or parts[i - 1] not in ("-p", "--test"))]
    base = [p for p in parts if p not in filt]
    cmd = "cargo test " + " ".join(base) + ((" -- " + " ".join(filt)) if filt else "")
    code, out = run(cmd, log)
    ran = sum(int(n) for n in re.findall(r"test result: \w+\. (\d+) passed", out))
    failed = sum(int(n) for n in re.findall(r"(\d+) failed", out))
    if code == 0 and ran > 0 and failed == 0:
        return "PASS", f"{ran} test(s) passed"
    if code == 0 and ran == 0:
        return "FAIL", "the test filter matched no tests"
    tail = [l for l in out.splitlines() if "panicked" in l or "FAILED" in l or l.startswith("error")]
    return "FAIL", (tail[0] if tail else f"exit {code}")[:300]


def real_check(cid, log):
    if not REAL:
        return "DEFERRED", "real-CLI check not run in this pass (set LOOM_REAL=1; it spends plan usage)"
    code, out = run(f"scripts/smoke_real.sh {cid}", log, timeout=600)
    last = next((l for l in reversed(out.splitlines()) if l.startswith(("PASS", "FAIL", "BLOCKED", "DEFERRED"))), "")
    if last:
        status, _, detail = last.partition(" ")
        return status, detail.strip()[:300]
    return "FAIL", f"no verdict line (exit {code})"


# Test executables run this many at a time. Measured in t-0095: 180 s serial, 87 s at 3, 75-89 s at 4,
# 134 s with 7 load failures at 8. `--jobs 1` (or LOOM_JOBS=1) runs them one at a time.
DEFAULT_TEST_JOBS = 3
# Timing tests that compare frame costs: they run alone, after the pool, so other test load does not skew them.
SOLO_TEST_BINS = {"ui_perf"}


def previous_exe_secs(outdir, test_specs, artifacts):
    """Estimate each executable's run time from the check secs in the last verify.json (missing = unknown)."""
    try:
        prev = json.loads((outdir / "verify.json").read_text()).get("results", {})
    except (OSError, ValueError):
        return {}
    est = {}
    for cid, spec in test_specs.items():
        secs = prev.get(cid, {}).get("secs")
        if not isinstance(secs, (int, float)):
            continue
        pkg, scope_kind, target_name, _ = spec
        for a in matching_artifacts(artifacts, pkg, scope_kind, target_name):
            est[a["exe"]] = max(est.get(a["exe"], 0.0), float(secs))
    return est


def parse_cli_args(argv):
    want = "all"
    no_baseline = os.environ.get("LOOM_NO_BASELINE") == "1"
    gate = False
    jobs = max(1, int(os.environ.get("LOOM_JOBS") or DEFAULT_TEST_JOBS))
    i = 0
    while i < len(argv):
        a = argv[i]
        if a == "--no-baseline":
            no_baseline = True
            i += 1
        elif a == "--gate":
            gate = True
            no_baseline = True
            i += 1
        elif a == "--jobs" and i + 1 < len(argv):
            jobs = max(1, int(argv[i + 1]))
            i += 2
        elif not a.startswith("-"):
            want = a.lower()
            i += 1
        else:
            sys.exit(f"verify.py: unknown flag {a}")
    return want, no_baseline, gate, jobs


GATE_SKIP_EXACT = {
    "M9.strip",
    "M10.bundle",
    "M10.finder-path",
    "M10.notify-bundle",
    "M10.release-headless",
    "M10.windowed",
}
GATE_SANITY_SCENE = "conversation"


def is_gate_skipped(cid):
    return cid in GATE_SKIP_EXACT or ".windowed" in cid


def extract_scene_assert_requests(cmd):
    """Extract (scene, size, theme) tuples referenced by scene_assert.py commands in CHECKS."""
    out = []
    if "scene_assert.py" not in cmd:
        return out
    # Direct invocations: `scripts/scene_assert.py <scene> [--size WxH]`
    for m in re.finditer(r"scripts/scene_assert\.py\s+([a-z0-9-]+)(?:\s+--size\s+(\d+x\d+))?", cmd):
        sc, sz = m.group(1), m.group(2) or "1280x800"
        for theme in ("light", "dark"):
            out.append((sc, sz, theme))
    # Shell loop pattern used in R6.overview-sheet-height
    if "overview-groups context" in cmd:
        for sc in ("overview-groups", "context"):
            for sz in ("1280x800", "900x560"):
                for theme in ("light", "dark"):
                    out.append((sc, sz, theme))
    return out


def run_scene_batch(requests, snap_set, outdir, log):
    """Render all requested (scene, size, theme) trees (and optional PNGs) in one loom process."""
    scenes_dir = outdir / "scenes"
    scenes_dir.mkdir(parents=True, exist_ok=True)
    jobs = []
    index = {}
    seen = set()
    for sc, sz, theme in requests:
        key = (sc, sz, theme)
        if key in seen:
            continue
        seen.add(key)
        w, h = (float(x) for x in sz.lower().split("x"))
        stem = f"{sc}-{theme}" if sz == "1280x800" else f"{sc}-{sz}-{theme}"
        tree_path = scenes_dir / f"{stem}.json"
        snap_path = (scenes_dir / f"{stem}.png") if key in snap_set else None
        job = {"scene": sc, "size": [w, h], "theme": theme, "scale": 2.0, "tree": str(tree_path)}
        if snap_path is not None:
            job["snap"] = str(snap_path)
        jobs.append(job)
        index[f"{sc}|{sz}|{theme}"] = str(tree_path)

    manifest_path = outdir / "logs" / "_scene_batch_manifest.json"
    index_path = outdir / "logs" / "_scene_index.json"
    report_path = outdir / "logs" / "_scene_batch_report.json"
    manifest_path.write_text(json.dumps(jobs, indent=2) + "\n")
    index_path.write_text(json.dumps(index, indent=2) + "\n")

    t0 = time.time()
    cmd = [str(LOOM), "--scene-batch", "--manifest", str(manifest_path), "--report", str(report_path)]
    with solo_gate_lock("scene_batch"):
        try:
            p = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=600)
            out, code = p.stdout + p.stderr, p.returncode
        except subprocess.TimeoutExpired as ex:
            out, code = f"TIMEOUT after 600s\n{ex.stdout or ''}{ex.stderr or ''}", 124
    secs = time.time() - t0
    log.write_text(f"$ {' '.join(cmd)}\n{out}\n[exit {code}, {secs:.1f}s, {len(jobs)} jobs, {len(snap_set)} png(s)]\n")
    job_outcomes = None
    if report_path.is_file():
        try:
            raw_rep = json.loads(report_path.read_text())
            job_outcomes = {}
            for item in raw_rep:
                sz_s = f"{int(round(item['size'][0]))}x{int(round(item['size'][1]))}"
                job_outcomes[(item["scene"], sz_s, item["theme"])] = (bool(item.get("ok")), item.get("error"))
        except (OSError, ValueError, KeyError, TypeError):
            job_outcomes = None
    return code, out, secs, index_path, scenes_dir, job_outcomes


def evaluate_scene_from_batch(name, scenes_dir, expect_png, batch_ok, batch_err, job_outcomes, log):
    problems = []
    if not batch_ok and job_outcomes is None:
        msg = f"scene-batch failed: {batch_err}"
        log.write_text(msg + "\n")
        return "FAIL", msg, msg
    for theme in ("light", "dark"):
        if job_outcomes is not None:
            ok_err = job_outcomes.get((name, "1280x800", theme))
            if ok_err is not None and not ok_err[0]:
                problems.append(f"{theme}: {ok_err[1] or 'scene-batch job failed'}")
                continue
        tree = scenes_dir / f"{name}-{theme}.json"
        if expect_png:
            png = scenes_dir / f"{name}-{theme}.png"
            if not png.exists():
                problems.append(f"{theme}: missing PNG")
            else:
                w, h, distinct = png_stats(png)
                if (w, h) != (2560, 1600):
                    problems.append(f"{theme}: PNG is {w}x{h}, expected 2560x1600")
                if distinct < 24:
                    problems.append(f"{theme}: PNG looks blank ({distinct} distinct sampled values)")
        problems.extend(validate_tree(name, theme, tree))
    log_text = ("\n".join(problems) if problems else "ok") + "\n"
    log.write_text(log_text)
    mode = "light+dark PNG+tree" if expect_png else "light+dark tree"
    detail = f"{mode}, {len(SCENE_KEYS.get(name, []))} required keys present" if not problems else "; ".join(problems)
    return ("PASS" if not problems else "FAIL"), detail, log_text


CHECKS += discovered_checks()


def main():
    want, no_baseline, gate, jobs = parse_cli_args(sys.argv[1:])
    if want != "all" and not re.fullmatch(r"[mpqrt]?\d+", want):
        sys.exit(f"verify.py: {want!r} is not a milestone (m3, p2, q4, r6, t2, all). "
                 f"To run single checks, use: ./bin/agent-cli gate --only '^{re.escape(want.upper())}'")
    upto = 99 if want == "all" else (26 + int(want[1:]) if want.startswith("t") else 20 + int(want[1:]) if want.startswith("r") else 15 + int(want[1:]) if want.startswith("q") else 10 + int(want[1:]) if want.startswith("p") else int(want.lstrip("m")))
    label = "gate" if gate else (want if want == "all" or want[0] in "pqrt" else f"m{upto}")
    outdir = ROOT / "evidence" / label
    logs = outdir / "logs"
    logs.mkdir(parents=True, exist_ok=True)
    deferred = json.loads((ROOT / "scripts" / "deferred.json").read_text()) if (ROOT / "scripts" / "deferred.json").exists() else {}
    only = os.environ.get("LOOM_ONLY")

    selected = [c for c in CHECKS if c[1] <= upto and (not only or re.search(only, c[0]))]

    # Phase A: run M0.build first if selected so workspace binaries (loom, loomctl, fakeagent) are fresh.
    precomputed_cmd = {}
    for cid, ms, feature, title, kind, arg in selected:
        if cid == "M0.build" and cid not in deferred and kind == "cmd":
            t0 = time.time()
            code, out = run(arg, logs / f"{cid}.log")
            status, detail = ("PASS", "exit 0") if code == 0 else ("FAIL", (out.strip().splitlines() or [f"exit {code}"])[-1][:300])
            precomputed_cmd[cid] = (status, detail, time.time() - t0)

    # Phase B: single-pass cargo test --no-run + one run per needed test executable.
    test_specs = {}
    for cid, ms, feature, title, kind, arg in selected:
        if kind == "test" and cid not in deferred and not (gate and is_gate_skipped(cid)):
            spec = parse_test_arg(arg)
            if spec is not None:
                test_specs[cid] = spec

    test_build_err = None
    test_build_log = ""
    test_artifacts = []
    exe_runs = {}
    if test_specs:
        flaky_list = load_flaky_list()
        artifacts, err, build_log = build_test_executables(list(test_specs.values()), logs / "_test_build.log")
        if err is not None:
            test_build_err = err
            test_build_log = build_log
        else:
            test_artifacts = artifacts
            # Collect each needed executable and the union of filters targeting it (None = run all tests).
            exe_plan = {}
            for spec in test_specs.values():
                pkg, scope_kind, target_name, filters = spec
                for a in matching_artifacts(test_artifacts, pkg, scope_kind, target_name):
                    key = a["exe"]
                    if key not in exe_plan:
                        exe_plan[key] = [a, list(filters) if filters else None]
                    elif exe_plan[key][1] is not None:
                        if not filters:
                            exe_plan[key][1] = None
                        else:
                            for f in filters:
                                if f not in exe_plan[key][1]:
                                    exe_plan[key][1].append(f)
            # Run the executables in a pool, longest first (by the last run), so a slow one never starts last.
            # Executables with no recorded time go first: they may be new and slow.
            est = previous_exe_secs(outdir, test_specs, test_artifacts)
            order = list(enumerate(exe_plan.items()))
            order.sort(key=lambda it: -est.get(it[1][0], float("inf")))

            def run_one(item):
                idx, (exe_path, (artifact, filters)) = item
                if filters is not None and len(filters) > 64:
                    filters = None
                run_log = logs / f"_test_bin_{idx}_{artifact['pkg']}_{artifact['name']}.log"
                return exe_path, retry_listed_flakes(artifact, run_test_executable(artifact, filters, run_log), flaky_list, logs)

            pin_fakeagent(logs / "_fakeagent_build.log")
            t_tests = time.time()
            solo = [it for it in order if it[1][1][0]["name"] in SOLO_TEST_BINS]
            with ThreadPoolExecutor(max_workers=jobs) as pool:
                for exe_path, r in pool.map(run_one, [it for it in order if it not in solo]):
                    exe_runs[exe_path] = r
            if solo:
                with solo_gate_lock("solo_tests"):
                    for exe_path, r in map(run_one, solo):
                        exe_runs[exe_path] = r
            line = f"tests: {len(exe_runs)} executable(s) in {time.time() - t_tests:.1f}s at --jobs {jobs}"
            (logs / "_tests_phase.log").write_text(line + "\n")
            print(line, flush=True)

    # Phase C: single-process `--scene-batch` for all selected scenes + scene_assert.py trees.
    # In --gate mode: tree-only for all scenes + 1 sanity PNG per theme (`conversation`).
    # In milestone mode: single-GPU PNG + tree for all `scene` checks, tree-only for `scene_assert.py`.
    batch_requests = []
    snap_set = set()
    unique_scenes = []
    seen_scenes = set()
    for cid, ms, feature, title, kind, arg in selected:
        if cid in deferred or (gate and is_gate_skipped(cid)):
            continue
        if kind == "scene":
            if arg not in seen_scenes:
                seen_scenes.add(arg)
                unique_scenes.append(arg)
                for theme in ("light", "dark"):
                    batch_requests.append((arg, "1280x800", theme))
                    if not gate:
                        snap_set.add((arg, "1280x800", theme))
        elif kind == "cmd" and "scene_assert.py" in arg:
            batch_requests.extend(extract_scene_assert_requests(arg))

    if gate and batch_requests:
        for theme in ("light", "dark"):
            batch_requests.append((GATE_SANITY_SCENE, "1280x800", theme))
            snap_set.add((GATE_SANITY_SCENE, "1280x800", theme))

    scene_results = {}
    scene_env = None
    gate_sanity_fail = None
    if batch_requests:
        code, bout, bsecs, index_path, scenes_dir, job_outcomes = run_scene_batch(batch_requests, snap_set, outdir, logs / "_scene_batch.log")
        batch_ok = code == 0
        batch_err = (bout.strip().splitlines() or [f"exit {code}"])[-1][:200]
        if batch_ok or (job_outcomes is not None and any(ok for ok, _ in job_outcomes.values())):
            scene_env = {"LOOM_SCENE_INDEX": str(index_path)}
        per_scene_secs = bsecs / max(len(unique_scenes), 1)
        for sc in unique_scenes:
            expect_png = (sc, "1280x800", "dark") in snap_set
            st, det, text = evaluate_scene_from_batch(sc, scenes_dir, expect_png, batch_ok, batch_err, job_outcomes, logs / f"_scene_{sc}.log")
            scene_results[sc] = (st, det, text, per_scene_secs)
        if gate and GATE_SANITY_SCENE not in seen_scenes:
            st, det, _ = evaluate_scene_from_batch(GATE_SANITY_SCENE, scenes_dir, True, batch_ok, batch_err, job_outcomes, logs / "_scene_sanity.log")
            if st != "PASS":
                gate_sanity_fail = det

    # Phase D: the other `cmd` checks (scene_assert.py trees included) are independent, so they run in
    # parallel. The scene batch is already joined, so LOOM_SCENE_INDEX is set for the tree checks.
    cmd_todo = [
        (cid, arg) for cid, ms, feature, title, kind, arg in selected
        if kind == "cmd" and cid not in deferred and not (gate and is_gate_skipped(cid)) and cid not in precomputed_cmd
    ]

    def _cmd_verdict(code, out):
        last = (out.strip().splitlines() or [f"exit {code}"])[-1][:300]
        if code == 0:
            return "PASS", "exit 0"
        if code == 77:
            return "DEFERRED", last.removeprefix("DEFERRED:").strip() or "deferred (exit 77)"
        return "FAIL", last

    def run_cmd_check(item):
        cid, arg = item
        t0 = time.time()
        code, out = run(arg, logs / f"{cid}.log", env=scene_env if ("scene_assert.py" in arg and scene_env) else None)
        status, detail = _cmd_verdict(code, out)
        return cid, (status, detail, time.time() - t0)

    if cmd_todo:
        cmd_workers = 1 if jobs <= 1 else min(os.cpu_count() or 4, 8)
        with ThreadPoolExecutor(max_workers=max(1, min(cmd_workers, len(cmd_todo)))) as ex:
            precomputed_cmd.update(ex.map(run_cmd_check, cmd_todo))

    results = {}
    for cid, ms, feature, title, kind, arg in selected:
        t0 = time.time()
        log = logs / f"{cid}.log"
        elapsed = None
        if cid in deferred:
            status, detail = deferred[cid].split(":", 1) if ":" in deferred[cid] else ("DEFERRED", deferred[cid])
            status, detail = status.strip(), detail.strip()
        elif gate and is_gate_skipped(cid):
            status, detail = "DEFERRED", "skipped in --gate mode (recorded-evidence or bundle check)"
        elif cid in precomputed_cmd:
            status, detail, elapsed = precomputed_cmd[cid]
        elif kind == "cmd":
            env = scene_env if ("scene_assert.py" in arg and scene_env) else None
            code, out = run(arg, log, env=env)
            status, detail = _cmd_verdict(code, out)
        elif kind == "test":
            if cid in test_specs:
                if test_build_err is not None:
                    log.write_text(test_build_log)
                    status, detail, elapsed = "FAIL", test_build_err, 0.0
                else:
                    spec = test_specs[cid]
                    matched_arts = matching_artifacts(test_artifacts, spec[0], spec[1], spec[2])
                    if any(exe_runs[a["exe"]]["crashed"] for a in matched_arts):
                        # Isolate crashes: rerun only checks belonging to the crashed binary one by one.
                        status, detail = test_check(arg, log)
                    else:
                        status, detail, elapsed = evaluate_test_check(spec, test_artifacts, exe_runs, log)
            else:
                status, detail = test_check(arg, log)
        elif kind == "scene":
            status, detail, text, elapsed = scene_results[arg]
            log.write_text(text)
        elif kind in ("real", "realcmd") and ms < upto and want != "all":
            # Real-CLI checks spend plan usage: a milestone run executes only its own and carries
            # earlier milestones' verdicts forward from their evidence. `all` reruns every one.
            tag = tag_of(ms)
            prev = ROOT / "evidence" / tag / "verify.json"
            r = json.loads(prev.read_text())["results"].get(cid) if prev.exists() else None
            status, detail = (r["status"], r["detail"] if r["detail"].startswith("carried from") else f"carried from the {tag} run: {r['detail']}") if r else ("DEFERRED", f"no {tag} evidence to carry")
        elif kind in ("real", "realcmd") and want == "all" and not REAL and (ROOT / "evidence" / "all" / "verify.json").exists() and json.loads((ROOT / "evidence" / "all" / "verify.json").read_text())["results"].get(cid, {}).get("status") in ("PASS", "FAIL", "BLOCKED") and "not run in this pass" not in json.loads((ROOT / "evidence" / "all" / "verify.json").read_text())["results"][cid]["detail"]:
            # `all` without LOOM_REAL=1 does not spend usage again: it carries the verdict of the
            # last `all` run that did execute the real check, and says so.
            prev = json.loads((ROOT / "evidence" / "all" / "verify.json").read_text())
            r = prev["results"][cid]
            d = r["detail"]
            status, detail = r["status"], d if d.startswith("carried from") else f"carried from the real-CLI run of {prev['run']}: {d}"
        elif kind == "real":
            status, detail = real_check(arg, log)
        elif kind == "realcmd":
            if not REAL:
                status, detail = "DEFERRED", "real-CLI check not run in this pass (set LOOM_REAL=1; it spends plan usage)"
            else:
                code, out = run(arg, log, timeout=900, env={"LOOM_REAL": "1"})
                fails = [l.strip() for l in out.splitlines() if "FAIL" in l]
                status, detail = ("PASS", (out.strip().splitlines() or ["ok"])[-1][:200]) if code == 0 and not fails else ("FAIL", (fails[0] if fails else f"exit {code}")[:300])
        elif kind == "alias":
            # Resolved after the loop, once the check it points at has run.
            status, detail = "DEFERRED", f"closed by {arg}, a later milestone that is not part of this run"
        elif kind == "note":
            status, detail = "FAIL", "a note check needs an entry in scripts/deferred.json"
        else:
            status, detail = "FAIL", f"unknown check kind {kind}"
        secs = elapsed if elapsed is not None else (time.time() - t0)
        results[cid] = {"status": status, "milestone": ms, "feature": feature, "title": title, "detail": detail, "secs": round(secs, 1)}
        print(f"{status:<8} {cid:<26} {title}" + (f"\n         -> {detail}" if status != "PASS" else ""), flush=True)

    if gate_sanity_fail is not None:
        results["_gate.png-sanity"] = {"status": "FAIL", "milestone": 0, "feature": "infra", "title": f"Sanity PNG render ({GATE_SANITY_SCENE}, light+dark)", "detail": gate_sanity_fail, "secs": 0.0}
        print(f"FAIL     {'_gate.png-sanity':<26} Sanity PNG render ({GATE_SANITY_SCENE}, light+dark)\n         -> {gate_sanity_fail}", flush=True)

    for cid, ms, feature, title, kind, arg in CHECKS:
        if kind == "alias" and cid in results and arg in results:
            results[cid]["status"] = results[arg]["status"]
            results[cid]["detail"] = f"same verdict as {arg}: {results[arg]['detail']}"
            print(f"{results[cid]['status']:<8} {cid:<26} (takes the verdict of {arg})", flush=True)
    counts = {s: sum(1 for r in results.values() if r["status"] == s) for s in ("PASS", "FLAKY", "FAIL", "BLOCKED", "DEFERRED")}
    summary = {"run": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "milestone": label, "real_cli": REAL, "counts": counts, "results": results}
    if not only:
        (outdir / "verify.json").write_text(json.dumps(summary, indent=2) + "\n")
        rows = ["| Check | Feature | Result | Detail |", "|---|---|---|---|"]
        for cid, r in results.items():
            rows.append(f"| {cid} {r['title']} | {r['feature']} | **{r['status']}** | {r['detail'].replace('|', '/')} |")
        (outdir / "scorecard.md").write_text(f"# Loom verify: {label}\n\nRun {summary['run']} · real CLI checks {'on' if REAL else 'off'} · " + " · ".join(f"{k} {v}" for k, v in counts.items()) + "\n\n" + "\n".join(rows) + "\n")
    print(f"\n{label}: " + "  ".join(f"{k} {v}" for k, v in counts.items()))
    sys.exit(1 if counts["FAIL"] else 0)


if __name__ == "__main__":
    main()
