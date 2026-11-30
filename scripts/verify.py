#!/usr/bin/env python3
"""Loom verification harness (amendment A4: verification honesty).

    scripts/verify.sh m3        # every check of milestones M0..M3
    scripts/verify.sh p2        # everything up to phase-2 milestone P2 (M0..M10, P1, P2)
    scripts/verify.sh q2        # everything up to phase-3 milestone Q2 (M0..M10, P1..P5, Q1, Q2)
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
The ratchet (scripts/verify.baseline.json) lists checks that passed at an earlier milestone;
one of them failing now is reported as a REGRESSION and fails the run.
"""
import json
import os
import re
import struct
import subprocess
import sys
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILD = Path(os.environ.get("LOOM_BUILD_ROOT", "/Volumes/Mini-External/Development/Builds/loom"))
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", BUILD / "target"))
LOOM = TARGET / "debug" / "loom"
LOOMCTL = TARGET / "debug" / "loomctl"
REAL = os.environ.get("LOOM_REAL") == "1"

# Phase-2 milestones continue the ladder after M10.
P1, P2, P3, P4, P5 = 11, 12, 13, 14, 15
# Phase-3 milestones follow: Q1..Q5 are 16..20.
Q1, Q2, Q3, Q4, Q5 = 16, 17, 18, 19, 20


def tag_of(ms):
    """The evidence folder / git tag of a milestone number."""
    return f"q{ms - 15}" if ms > 15 else f"p{ms - 10}" if ms > 10 else f"m{ms}"

# (id, milestone, feature, title, kind, arg)
#   kind "cmd":   shell command, PASS on exit 0
#   kind "test":  cargo test args; PASS on exit 0 with at least one test run
#   kind "scene": scene name; renders light + dark and checks the tree for required keys
#   kind "real":  scripts/smoke_real.sh check id (needs LOOM_REAL=1)
CHECKS = [
    ("M0.build", 0, "infra", "Workspace builds on the private toolchain", "cmd", "cargo build --workspace"),
    ("M0.docs", 0, "infra", "Both plans and both critiques are in docs/design", "cmd", "test -s docs/design/PLAN-loom-fable.md -a -s docs/design/PLAN-local-projects-astra.md -a -s docs/design/CRITIQUE-fable-on-astra.md -a -s docs/design/CRITIQUE-astra-on-fable.md"),
    ("M0.snap", 0, "infra", "Headless snapshot renders and the tree carries the composer", "scene", "conversation"),
    ("M0.bridge", 0, "F2", "A typed message round-trips UI -> hub thread -> bridge queue -> view", "test", "-p loom-app --test ui_smoke a_typed_message_round_trips"),
    ("M0.scenes-build", 0, "infra", "Every fixture scene builds and names its controls", "test", "-p loom-app --test ui_smoke every_scene_builds"),

    ("M1.engine", 1, "F3", "Engine: JSONL framing, process groups, claude adapter on captured fixtures and through fakeagent", "test", "-p loom-engine"),
    ("M1.resolve", 1, "A3", "Executable resolution survives a minimal (Finder-like) PATH", "test", "-p loom-engine --lib resolve"),
    ("M1.fakeagent", 1, "infra", "fakeagent speaks the claude stream-json protocol deterministically", "test", "-p loom-fakeagent"),
    ("M1.loomctl", 1, "infra", "loomctl doctor / oneshot / session end to end against fakeagent", "test", "-p loomctl"),
    ("M1.real.R1", 1, "A3", "REAL: doctor finds claude, version >= 2.1.280, signed in; pi reported without failing", "real", "r1"),
    ("M1.real.engine", 1, "F3", "REAL: engine smoke (deltas, usage, schema, permission, interrupt, resume) through loomctl", "realcmd", "scripts/smoke_engine.sh"),

    ("M2.core-unit", 2, "infra", "Core unit tests (store, envelope, prompt, report, FSM, memory, usage, git, library, cron)", "test", "-p loom-core --lib"),
    ("M2.answer-in-place", 2, "F2", "A quick question is answered in place: no thread, isolated structured coordinator turn, usage row", "test", "-p loom-core --test hub_routing a_quick_question"),
    ("M2.ui-chat", 2, "F1", "UI: new project -> ask -> streamed reply; conversation survives quit and relaunch", "test", "-p loom-app --test ui_flows a_new_project_answers"),
    ("M2.envelope-fallback", 2, "A4", "A failed envelope is repaired once, then the manual chooser appears with the text intact", "test", "-p loom-core --test hub_routing an_unusable_reply"),
    ("M2.is-error", 2, "A2", "is_error beats subtype=success; a fenced JSON reply still parses", "test", "-p loom-core --test hub_routing is_error_beats"),
    ("M2.scene.empty", 2, "F1", "Scene: empty state", "scene", "empty"),
    ("M2.scene.new-project", 2, "F1", "Scene: New project dialog with the hosted-inference disclosure", "scene", "new-project"),
    ("M2.scene.conversation", 2, "F2", "Scene: conversation with thread cards", "scene", "conversation"),
    ("M2.real.R2", 2, "F2", "REAL: 'What is 2+2?' answered in place, zero threads, usage > 0 tokens", "real", "r2"),

    ("M3.new-thread", 3, "F3", "New work becomes a thread with its own worktree and branch; the report returns to the coordinator", "test", "-p loom-core --test hub_routing new_work_becomes"),
    ("M3.follow-up", 3, "F2", "A follow-up reuses the thread and resumes the same native session; cost is a per-turn delta", "test", "-p loom-core --test hub_routing a_follow_up_goes"),
    ("M3.thread-composer", 3, "F3", "The thread composer bypasses the coordinator", "test", "-p loom-core --test hub_routing the_thread_composer"),
    ("M3.invalid-actions", 3, "A1", "Invalid actions (unknown repo, unknown thread, unknown type, cap above ceiling) become notes", "test", "-p loom-core --test hub_routing invalid_actions"),
    ("M3.idempotency", 3, "A1", "An action key already in the dispatch ledger is never executed again", "test", "-p loom-core --test hub_routing the_same_action"),
    ("M3.report-guard", 3, "A1", "A thread report cannot start threads by itself (downgraded to suggestions)", "test", "-p loom-core --test hub_routing a_thread_report_can_never"),
    ("M3.permission", 3, "F3", "Permission prompt parks the thread; allow / deny / allow-for-thread (survives respawn)", "test", "-p loom-core --test hub_lifecycle permission"),
    ("M3.stop", 3, "F3", "Stop interrupts the turn; the next message resumes the same session", "test", "-p loom-core --test hub_lifecycle stop_interrupts"),
    ("M3.ui-thread", 3, "F3", "UI: message -> thread card -> open thread -> allow permission -> ready for review -> direct follow-up -> review -> merge", "test", "-p loom-app --test ui_flows work_is_routed"),
    ("M3.real.R3", 3, "F3", "REAL: 'create hello.txt and commit' -> one thread, commit on its branch, Ready for review", "real", "r3"),
    ("M3.real.R4", 3, "F2", "REAL: follow-up routed with send_to_thread to the same native session", "real", "r4"),
    ("M3.real.R6", 3, "F3", "REAL: manual mode permission request -> allow -> file exists", "real", "r6"),
    ("M3.real.R7", 3, "F3", "REAL: interrupt within 5 s; next message resumes the same session", "real", "r7"),

    ("M4.fsm", 4, "F4", "Thread state machine table (six groups)", "test", "-p loom-core --lib thread_fsm"),
    ("M4.cap", 4, "A1", "Three tasks -> three threads; the hard ceiling of 2 queues the third until a slot frees", "test", "-p loom-core --test hub_routing several_tasks"),
    ("M4.suggestions", 4, "F2", "require_go_ahead -> suggestion cards -> Start all (each item starts once)", "test", "-p loom-core --test hub_routing require_go_ahead"),
    ("M4.ui-suggestions", 4, "F2", "UI: suggestion card starts threads and they land in their Overview group", "test", "-p loom-app --test ui_flows suggestions_start"),
    ("M4.crash", 4, "A1", "A worker crash mid-turn parks the thread with the error and frees its slot", "test", "-p loom-core --test hub_lifecycle a_worker_crash"),
    ("M4.quit-recovery", 4, "A1", "Quitting mid-turn: worker killed, thread Idle, nothing replayed, resumable", "test", "-p loom-core --test hub_lifecycle quitting_mid_turn"),
    ("M4.uncertain-dispatch", 4, "A1", "An unconfirmed dispatch is reported after a crash and never retried", "test", "-p loom-core --test hub_lifecycle an_unconfirmed_dispatch"),
    ("M4.resolve", 4, "F4", "Resolve, reopen, 7-day idle sweep, message reopens a resolved thread", "test", "-p loom-core --test hub_lifecycle resolve_reopen"),
    ("M4.needs-input", 4, "F4", "needs_input parks the thread with its question and notifies", "test", "-p loom-core --test hub_lifecycle needs_input"),
    ("M4.scene.overview-groups", 4, "F4", "Scene: Overview with all six groups", "scene", "overview-groups"),
    ("M4.scene.suggestions", 4, "F2", "Scene: suggestion and proposal cards", "scene", "suggestions"),
    ("M4.scene.thread-open", 4, "F3", "Scene: thread open in the Overview pane", "scene", "thread-open"),
    ("M4.scene.permission", 4, "F3", "Scene: permission card", "scene", "permission"),
    ("M4.real.R8", 4, "A1", "REAL: kill mid-turn, restart -> thread Idle, orphan reaped, resume works", "real", "r8"),
    ("M4.real.R9", 4, "F3", "REAL: two threads on one repository -> distinct worktrees and branches, no cross-talk", "real", "r9"),

    ("M5.memory-unit", 5, "F5", "Memory writer: sections, index, history, undo, tombstones, safe file names", "test", "-p loom-core --lib memory"),
    ("M5.memory-flow", 5, "F5", "Memory: three inlets, curation, brief injection, memory_update, forget, undo, off switch", "test", "-p loom-core --test hub_lifecycle memory_three_inlets"),
    ("M5.instructions", 5, "F5", "Instruction proposals need a click; the 16,000 limit holds in the store", "test", "-p loom-core --test hub_lifecycle instructions_proposals"),
    ("M5.ui-settings", 5, "F5", "UI: instructions editor (save, limit blocks Save, discard), every Settings tab, Pause", "test", "-p loom-app --test ui_flows instructions_past"),
    ("M5.scene.settings-general", 5, "F7", "Scene: Settings > General", "scene", "settings-general"),
    ("M5.scene.settings-memory", 5, "F5", "Scene: Settings > Memory", "scene", "settings-memory"),
    ("M5.real.R5", 5, "F5", "REAL: 'remember the release moved to Friday' -> memory file + index; next thread's brief has it", "real", "r5"),

    ("M6.library-unit", 6, "F6", "Library: copy, skip hidden/dependency dirs, clashes, outbox escapes refused", "test", "-p loom-core --lib library"),
    ("M6.library-flow", 6, "F6", "Deliverables flow from the outbox into the library; clashes are reported", "test", "-p loom-core --test hub_lifecycle deliverables_flow"),
    ("M6.ui-context", 6, "F6", "UI: add a file through the picker; a name clash asks before replacing", "test", "-p loom-app --test ui_flows a_file_is_added"),
    ("M6.git-unit", 6, "F3", "Git: pinned-base worktrees, review diff incl. untracked, guarded merge, conflict abort", "test", "-p loom-core --lib git"),
    ("M6.merge", 6, "F4", "Review + local merge: clean merge resolves; conflict aborts and leaves base untouched", "test", "-p loom-core --test hub_lifecycle merge_lands"),
    ("M6.scene.context", 6, "F6", "Scene: Context tab", "scene", "context"),
    ("M6.scene.review", 6, "F4", "Scene: Review page with diff", "scene", "review"),

    ("M7.usage-unit", 7, "A2", "Usage: cumulative cost becomes per-turn deltas against a checkpoint", "test", "-p loom-core --lib usage"),
    ("M7.limit", 7, "F8", "Usage limit: thread waits, then continues once at the reported reset (fake clock)", "test", "-p loom-core --test hub_lifecycle a_usage_limit"),
    ("M7.pause", 7, "F9", "Pause kills workers and refuses messages; resume does not replay", "test", "-p loom-core --test hub_lifecycle pause_stops"),
    ("M7.archive-delete", 7, "F9", "Archive / unarchive / delete keep branches and write a recovery manifest", "test", "-p loom-core --test hub_lifecycle archive_unarchive"),
    ("M7.restart-claude", 7, "F9", "Restart Claude fences out the stuck turn; a hanging turn times out, retries once, degrades", "test", "-p loom-core --test hub_routing restart_claude a_hanging_coordinator"),
    ("M7.keep-awake", 7, "F9", "caffeinate is held only while a thread works", "test", "-p loom-core --test hub_lifecycle a_keep_awake"),
    ("M7.scene.settings-usage", 7, "F8", "Scene: Settings > Usage", "scene", "settings-usage"),
    ("M7.scene.settings-advanced", 7, "F9", "Scene: Settings > Advanced", "scene", "settings-advanced"),
    ("M7.scene.paused", 7, "F9", "Scene: paused banner", "scene", "paused"),
    ("M7.scene.cli-missing", 7, "A3", "Scene: CLI-missing banner", "scene", "cli-missing"),
    ("M7.scene.route-choice", 7, "A4", "Scene: manual routing chooser with the stuck banner", "scene", "route-choice"),

    ("M7.thread-model", 7, "F7", "A per-thread model change applies at the next process spawn, same session", "test", "-p loom-core --test hub_lifecycle a_per_thread_model"),
    ("M4.review-slots", 4, "A1", "Review fix: a queued second turn keeps its worker slot (never three running)", "test", "-p loom-core --test hub_safety a_queued_second_turn"),
    ("M4.review-prep-pause", 4, "A1", "Review fix: pausing during worktree preparation dispatches nothing; the pinned base survives", "test", "-p loom-core --test hub_safety pausing_during_preparation"),
    ("M4.review-prep-quit", 4, "A1", "Review fix: quitting during setup leaves the thread queued; it starts later with its prompt", "test", "-p loom-core --test hub_safety quitting_during_setup"),
    ("M4.review-hop-guard", 4, "A1", "Review fix: only a user-rooted turn may start threads, even through a read_thread hop", "test", "-p loom-core --test hub_safety only_a_user_rooted_turn"),
    ("M4.review-sending", 4, "A1", "Review fix: a message caught mid-send is uncertain after a crash, never re-sent", "test", "-p loom-core --test hub_safety a_message_caught_mid_send"),
    ("M4.review-expire", 4, "F3", "Review fix: a permission prompt dies with its turn; memory candidates survive a failed report turn", "test", "-p loom-core --test hub_safety a_prompt_dies"),
    ("M4.review-pause-note", 4, "A1", "Review fix: pause names the unanswered message; a base that is not a local branch is refused", "test", "-p loom-core --test hub_safety pause_says_which"),
    ("M7.review-limit-once", 7, "F8", "Review fix: limit auto-continue fires once, and never for a reset already in the past", "test", "-p loom-core --test hub_safety limit_auto_continue"),
    ("M4.mid-turn-messages", 4, "F3", "Messages sent while a worktree is prepared or a turn runs are delivered once, in order, and the state follows", "test", "-p loom-core --test hub_lifecycle messages_sent_while"),
    ("M4.exploration", 4, "F1", "First-run exploration only proposes (suggestions), and only when asked", "test", "-p loom-core --test hub_routing first_run_exploration"),
    ("M4.read-thread", 4, "A5", "read_thread feeds a bounded digest into a second turn, at most two hops", "test", "-p loom-core --test hub_routing read_thread_feeds"),
    ("M4.coordinator-actions", 4, "F2", "Coordinator can park/resolve/stop threads and change enforced settings; cannot override running work", "test", "-p loom-core --test hub_routing the_coordinator_can_park"),
    ("M4.fuse", 4, "A1", "The daily thread fuse refuses start number 101 and resets the next day", "test", "-p loom-core --test hub_routing the_daily_fuse"),
    ("M4.priority", 4, "A5", "A user message goes ahead of queued thread reports", "test", "-p loom-core --test hub_routing a_user_message_goes_ahead"),
    ("M6.ui-drop-delete", 6, "F9", "UI: files dropped on the Context tab are added; Delete asks first and Cancel deletes nothing", "test", "-p loom-app --test ui_flows files_dropped"),
    ("M9.perf", 9, "infra", "A frame does not get proportionally slower as conversation and transcript history grow", "test", "-p loom-app --test ui_perf"),
    ("M5.memory-curation", 5, "F5", "Memory past its index budget is tidied by one model call, at most hourly, with history and undo", "test", "-p loom-core --test hub_lifecycle memory_past_its_budget"),
    ("M7.ui-prefs", 7, "F9", "Window layout and the open project are remembered across launches (state.json, written by the hub)", "test", "-p loom-core --test hub_lifecycle window_layout"),
    ("M7.ui-reopen", 7, "F9", "UI: the window reopens on the project it was left on, with the Overview as it was", "test", "-p loom-app --test ui_flows the_window_reopens"),
    ("M9.strip", 9, "infra", "Scripted interaction filmstrip (tap a thread card, back, close the Overview) renders from the fixture scene", "cmd", "mkdir -p evidence/strips && \"$CARGO_TARGET_DIR/debug/loom\" --scene conversation --script fixtures/scripts/open_thread.json --frames 156 --every 12 --cols 5 --size 1280x800 --scale 1 --strip evidence/strips/open_thread.png >/dev/null 2>&1 && test $(stat -f %z evidence/strips/open_thread.png) -gt 200000"),
    # Things the plan describes that this build does not prove or does not have. Their status and
    # cause live in scripts/deferred.json so the scorecard says so instead of staying silent.
    ("M7.limit-real", 7, "F8", "REAL: the shape of a genuine usage-limit stop", "note", ""),
    ("M7.project-icon", 7, "F9", "Per-project icon setting", "test", "-p loom-app --test ui_phase3b the_icon_picker_sets_a_project_icon"),
    ("M9.notify-delivery", 9, "F10", "A desktop notification actually delivered from the bundle", "note", ""),
    ("M10.import-session", 10, "F1", "Import a local CLI session into a project (the plan's stretch item)", "note", ""),
    ("M8.pi-parser", 8, "F7", "pi adapter: RPC record mapping, argv, usage summed per turn, cumulative cost seeded across resume", "test", "-p loom-engine --lib pi"),
    ("M8.pi-engine", 8, "F7", "pi adapter end to end against fake pi: session, abort, crash, resume, one-shot fenced envelope", "test", "-p loom-engine --test fake_pi"),
    ("M8.pi-hub", 8, "F7", "pi threads and a pi coordinator through the same hub; per-task provider override", "test", "-p loom-core --test hub_lifecycle pi_threads"),
    ("M8.real.R10", 8, "F7", "REAL: a pi thread streams text, records usage, and resumes its session", "real", "r10"),

    ("M9.cron", 9, "F10", "Cron parser and next-fire computation", "test", "-p loom-core --lib schedule"),
    ("M9.schedule", 9, "F10", "A schedule fires once under the fake clock, routes like a request, and is skipped while paused", "test", "-p loom-core --test hub_lifecycle a_schedule_fires"),
    ("M9.scene.scheduled", 9, "F10", "Scene: Scheduled tab", "scene", "scheduled"),
    ("M9.notify-policy", 9, "F10", "Notification policy per project setting (default / every turn / off)", "test", "-p loom-app --lib notification_policy"),
    ("M9.dot", 9, "F4", "UI: the attention dot shows when a thread needs you and the Overview is closed", "test", "-p loom-app --test ui_flows the_dot_shows"),
    ("M9.a11y", 9, "infra", "UI: every control on the live main screen has an accessible name", "test", "-p loom-app --test ui_flows every_control"),
    ("M10.bundle", 10, "infra", "Loom.app exists on the external drive, is signed (ad hoc) and carries its icon and loomctl", "cmd", "test -x \"$LOOM_BUILD_ROOT/Loom.app/Contents/MacOS/loom\" -a -x \"$LOOM_BUILD_ROOT/Loom.app/Contents/MacOS/loomctl\" -a -s \"$LOOM_BUILD_ROOT/Loom.app/Contents/Resources/Loom.icns\" && codesign --verify \"$LOOM_BUILD_ROOT/Loom.app\""),
    ("M10.finder-path", 10, "A3", "From the bundle, with a Finder-like environment (PATH=/usr/bin:/bin:/usr/sbin:/sbin), claude is still found and usable", "cmd", "env -i HOME=\"$HOME\" USER=\"$USER\" SHELL=\"$SHELL\" PATH=/usr/bin:/bin:/usr/sbin:/sbin \"$LOOM_BUILD_ROOT/Loom.app/Contents/MacOS/loomctl\" doctor"),
    ("M10.notify-bundle", 10, "F10", "Launched from the bundle, desktop notifications are available", "cmd", "\"$LOOM_BUILD_ROOT/Loom.app/Contents/MacOS/loom\" --loom-notify-check | grep -q 'available: true'"),
    ("M10.release-headless", 10, "infra", "The release binary in the bundle renders a scene headlessly (tooling feature)", "cmd", "\"$LOOM_BUILD_ROOT/Loom.app/Contents/MacOS/loom\" --scene conversation --snap \"$LOOM_BUILD_ROOT/scratch/release-snap.png\" --size 1280x800 --scale 1 >/dev/null 2>&1 && test -s \"$LOOM_BUILD_ROOT/scratch/release-snap.png\""),
    ("M10.windowed", 10, "F1", "Recorded windowed run: Loom.app launched by LaunchServices, project created and a real reply received (evidence/windowed; not re-run here)", "cmd", "test -s evidence/windowed/window.png && grep -q '\"kind\":\"coordinator\"' evidence/windowed/conversation.jsonl"),
    ("M10.report", 10, "infra", "REPORT.md exists and its scorecard matches this run's verify.json", "cmd", "python3 scripts/scorecard.py --check"),
    ("M9.visual", 9, "infra", "Agent-reviewed visual rubric over every scene (clipping, overlap, contrast, empty states, alignment) >= 90%", "cmd", "python3 scripts/check_visual.py"),

    # ---- Phase 2 (Tier 1). Milestones P1..P5 are numbered 11..15 here. ----
    ("P1.activity-phrases", P1, "T1", "Tool events become specific plain-language phrases (running cargo test, editing src/main.rs)", "test", "-p loom-core --lib activity"),
    ("P1.activity-stream", P1, "T1", "Hub: the activity stream names each real tool event, a permission wait, and empties when the turn ends; coordinator outcomes are sentences", "test", "-p loom-core --test hub_phase2 the_activity_stream a_permission_prompt_is_the_named"),
    ("P1.strip-model", P1, "T1", "Strip: one truth per subject (All quiet, coordinator, per-thread chip with action + elapsed, queued, waiting pinned + counted, stall named, park countdown, finished)", "test", "-p loom-app --lib strip"),
    ("P1.dither-field", P1, "T1", "Dither field: real Bayer matrix; quiet still, thinking wave, tool density, waiting freeze, park refill, finished band; density continuous and retargetable mid-flight", "test", "-p loom-app --lib dither"),
    ("P1.ui-strip", P1, "T1", "UI: the strip follows a real run (quiet -> thinking -> outcome -> waiting with Dock count -> tool with elapsed -> finished -> quiet); a worker's approval is answered above the coordinator composer", "test", "-p loom-app --test ui_phase2 the_strip_always"),
    ("P1.ui-launch", P1, "T1", "UI: the launch letter-mark is gone within 300 ms and a key or press skips it", "test", "-p loom-app --test ui_phase2 the_launch_mark"),
    ("P1.ui-first-project", P1, "T1", "UI: the first project's name materialises through a dither veil once (not for a second project, not after relaunch); the empty state carries the still halftone illustration", "test", "-p loom-app --test ui_phase2 the_first_project"),
    ("P1.no-text-glyph-visuals", P1, "T1", "Hard rule: no ASCII or text glyphs as visuals (no spinner/loader component, no glyph-art characters) anywhere in the app's sources", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("P1.motion-tokens", P1, "T1", "Motion tokens: the two cubic-bezier curves, durations in range, press 0.97, entrance 0.95, exits 20% faster, non-uniform 30-80 ms stagger", "test", "-p loom-app --lib motion_tokens"),
    ("P1.scene.strip-quiet", P1, "T1", "Scene: strip, quiet", "scene", "strip-quiet"),
    ("P1.scene.strip-thinking", P1, "T1", "Scene: strip, coordinator thinking", "scene", "strip-thinking"),
    ("P1.scene.strip-tool", P1, "T1", "Scene: strip, tool running + queued", "scene", "strip-tool"),
    ("P1.scene.strip-waiting", P1, "T1", "Scene: strip, waiting on you, with the approval above the composer", "scene", "strip-waiting"),
    ("P1.scene.strip-parked", P1, "T1", "Scene: strip, parked on a limit", "scene", "strip-parked"),
    ("P1.scene.strip-finished", P1, "T1", "Scene: strip, finished", "scene", "strip-finished"),
    ("P1.windowed", P1, "T1", "Windowed screenshots of the strip in each state (quiet, thinking, tool, waiting, parked, finished) are in evidence/phase2/windowed (recorded; not re-run here)", "cmd", "for s in quiet thinking tool waiting parked finished; do test -s evidence/phase2/windowed/strip-$s.png || exit 1; done"),
    ("P2.engine-windows", P2, "T2", "Engine: each limit window's own reset time is parsed from the real captures (five-hour and seven-day)", "test", "-p loom-engine --test claude_fixtures"),
    ("P2.park-resume", P2, "T2", "A usage-limit stop parks the thread; the park survives a restart; it resumes once at reset + grace, says so in the thread and to the strip, and the user's message reaches the CLI exactly once", "test", "-p loom-core --test hub_phase2 a_limit_parks_the_thread"),
    ("P2.manual-only", P2, "T2", "No reset time (or auto-resume off): parked for manual resume only, said in those words; no wait resumes it; Resume does", "test", "-p loom-core --test hub_phase2 a_limit_without_a_reset_time turning_auto_resume_off"),
    ("P2.pi-limit", P2, "T2", "pi parity: a pi limit stop parks for manual resume (pi reports no reset time) and no pi meters are invented", "test", "-p loom-core --test hub_phase2 a_pi_thread_that_hits"),
    ("P2.meters", P2, "T2", "Plan-limit meters are kept per window for the account, announced on change, and survive a restart (limits.json)", "test", "-p loom-core --test hub_phase2 plan_limit_meters"),
    ("P2.ui-park", P2, "T2", "UI: a park is a strip countdown (not 'waiting on you'), the thread says when it resumes, the Overview shows 5h and 7d bars with reset countdowns, and the resume is named on the strip and in the thread", "test", "-p loom-app --test ui_phase2 a_limit_park_is_a_countdown"),
    ("P2.ui-manual", P2, "T2", "UI: a limit with no reset time is counted as waiting on you, the thread says 'manual resume only', it does not resume by itself, and Resume now resumes it", "test", "-p loom-app --test ui_phase2 a_limit_with_no_reset_time"),
    ("P2.scene.thread-parked", P2, "T2", "Scene: a parked thread with its park line and Resume now", "scene", "thread-parked"),
    ("P2.real.R12", P2, "T2", "REAL: a real claude turn reports both windows with their own reset times; the limits strip's data is live and persisted", "real", "r12"),
    ("P2.limit-real", P2, "T2", "REAL: a genuine usage-limit stop parks and resumes a thread", "note", ""),
    ("P3.engine-replay", P3, "T3", "Engine: the CLI's replay of a user message tells a mid-turn steer from the start of a turn (a live capture of a real steer, and its shapes)", "test", "-p loom-engine --test claude_fixtures a_replayed_user_message a_real_mid_turn_steer"),
    ("P3.steer", P3, "T3", "Enter while a turn runs steers it: the message is folded into the running turn (one turn, marked steered, no slot held for a turn that never comes); with no tool step left it runs as its own turn and does not claim otherwise", "test", "-p loom-core --test hub_phase2 enter_steers_the_running_turn a_steer_with_no_tool_step_left"),
    ("P3.queue", P3, "T3", "Option+Enter queues: held by Loom (nothing written to the worker), counted for the strip, removable, sent one per completed turn in order", "test", "-p loom-core --test hub_phase2 option_enter_queues"),
    ("P3.interrupt", P3, "T3", "Cmd+Enter interrupts the running turn, then sends: same session, the message delivered once after the stop", "test", "-p loom-core --test hub_phase2 cmd_enter_interrupts"),
    ("P3.queue-held", P3, "T3", "Queued messages are not sent by a stop or at launch: they stay queued across a restart and can be sent by hand", "test", "-p loom-core --test hub_phase2 queued_messages_are_held"),
    ("P3.coordinator", P3, "T3", "Coordinator composer: its one-shot turn cannot be steered, so Enter and Option+Enter queue while it is busy (listed, removable, in order); Cmd+Enter stops the turn and sends", "test", "-p loom-core --test hub_phase2 the_coordinator_cannot_be_steered"),
    ("P3.pi", P3, "T3", "pi parity: Enter uses pi's own steering channel mid-run; Option+Enter is held by Loom and sent as a plain prompt after the run", "test", "-p loom-core --test hub_phase2 pi_threads_steer_natively"),
    ("P3.hints", P3, "T3", "The modifier picks the mode, and the hint line says what Enter does right now (send / steer / queue-because-it-cannot-steer) and names the other two", "test", "-p loom-app --lib compose"),
    ("P3.ui-thread", P3, "T3", "UI: thread composer: Enter steers (transcript says steered), Option+Enter lists queued messages with remove controls and the strip says queued, Cmd+Enter interrupts and sends; the hint follows the thread's state; each message reaches the CLI once", "test", "-p loom-app --test ui_phase2 the_thread_composer_steers"),
    ("P3.ui-coordinator", P3, "T3", "UI: coordinator composer: the hint says Enter queues while busy and why, queued messages are listed and removable, Cmd+Enter stops the turn and sends", "test", "-p loom-app --test ui_phase2 the_coordinator_composer_queues"),
    ("P3.scene.composer-queue", P3, "T3", "Scene: both composers with queued messages and hint lines", "scene", "composer-queue"),
    ("P3.real.R13", P3, "T3", "REAL: a message sent while a real claude turn runs is taken into that turn (acknowledged mid-turn, one turn) and shapes the reply", "real", "r13"),
    ("P3.real.R14", P3, "T3", "REAL: a real pi run accepts a mid-run steer on its steering channel (one settled run, reply shows it)", "real", "r14"),
    ("P4.git", P4, "T4", "Checkpoint plumbing: a snapshot holds tracked, staged and untracked files through a temporary index and moves nothing; restore writes files back, removes new ones, leaves HEAD alone and is undoable; an outside change is detected; a plain folder gets a private repository", "test", "-p loom-core --lib checkpoint"),
    ("P4.every-turn", P4, "T4", "Every ended turn writes a checkpoint: full worktree state incl. untracked files in refs/loom/checkpoints/<project>/<thread>/<turn>, with summary, files-changed count, transcript position and session alongside; hidden from branches and the worktree", "test", "-p loom-core --test hub_phase2 every_ended_turn_is_checkpointed"),
    ("P4.revert", P4, "T4", "Revert files only / chat only / both; each revert is checkpointed first and undone from that row; a chat revert starts a fresh provider session briefed with the conversation so far, and undoing it resumes the original session; nothing outside the worktree and transcript is touched", "test", "-p loom-core --test hub_phase2 revert_files_chat_or_both"),
    ("P4.conflict", P4, "T4", "A files revert stops with a plain explanation when the worktree changed outside the thread (no force, no checkpoint written, chat revert still available) and nothing is reverted under a running turn; a stopped turn is checkpointed too", "test", "-p loom-core --test hub_phase2 a_files_revert_stops"),
    ("P4.no-worktree", P4, "T4", "A thread that works in the shared repository says in place that its files are not checkpointed; a files revert is refused with that reason", "test", "-p loom-core --test hub_phase2 a_thread_without_its_own_worktree"),
    ("P4.merge-prune", P4, "T4", "Checkpoints are excluded from the in-app merge (no checkpoint commit on the base branch), kept across the merge and a pause, and pruned when the project is deleted; a research thread keeps its own in a private repository", "test", "-p loom-core --test hub_phase2 checkpoints_stay_out_of_the_merge"),
    ("P4.ui-checkpoints", P4, "T4", "UI: the checkpoint list shows each turn (time, summary, files changed) with three revert actions; revert files and undo from the list; a conflict is explained in place and forces nothing; chat revert rewinds the conversation", "test", "-p loom-app --test ui_phase2 the_checkpoint_list_reverts"),
    ("P4.scene.thread-checkpoints", P4, "T4", "Scene: checkpoint list with a stopped revert's explanation", "scene", "thread-checkpoints"),
    ("P4.windowed", P4, "T4", "Windowed screenshot of the checkpoint list is in evidence/phase2/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase2/windowed/checkpoints.png"),
    ("P4.real.R15", P4, "T4", "REAL: a real claude thread is checkpointed (hidden refs, untracked file in the snapshot); files revert and undo; a chat revert continues on a fresh real session", "real", "r15"),
    ("P5.batch", P5, "T5", "Comments: file:line references (ranges, removed lines), the count sentence, and the batch message (numbered, open + unsent only, phrased as review feedback)", "test", "-p loom-core --lib comments"),
    ("P5.comments", P5, "T5", "Diff comments are saved per thread, resolved by hand, and Send comments posts one batched message into the owning thread; sent comments stay (open until checked off), nothing is sent twice, and they survive a restart", "test", "-p loom-core --test hub_phase2 diff_comments_are_saved"),
    ("P5.pi", P5, "T5", "pi parity: the same batch reaches a pi thread (diff-level, not stream-level)", "test", "-p loom-core --test hub_phase2 diff_comments_reach_a_pi_thread"),
    ("P5.ui-comments", P5, "T5", "UI: the + on any diff line opens a composer under it; the comment shows inline under its line; counts read '2 open comments'; Resolve is manual; Send comments posts one batch and the sent comment stays in the diff, also after a refresh; Escape cancels a draft", "test", "-p loom-app --test ui_phase2 any_diff_line_takes_a_comment"),
    ("P5.scene.review-comments", P5, "T5", "Scene: Review with open, resolved and sent comments, one on a line no longer in the diff, and a comment being written", "scene", "review-comments"),
    ("P5.windowed", P5, "T5", "Windowed screenshot of diff comments is in evidence/phase2/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase2/windowed/diff-comments.png"),
    ("P5.real.R16", P5, "T5", "REAL: a comment on a diff line, sent to a real claude thread as one batch, is addressed in its worktree; the comment stays, marked sent", "real", "r16"),
    ("P1.real.R11", P1, "T1", "REAL: a real claude Bash call is named in the activity stream and the list empties when the turn ends", "real", "r11"),

    # ---- Phase 3 (Tier 2). Milestones Q1..Q5 are numbered 16..20 here. Features U1..U5. ----
    # Each milestone's checks go directly above its own "end" line (keeps parallel work mergeable).
    # ---- Q1 same-thread provider handoff (U1): end ----
    # ---- Q2 fan-out compare (U2): end ----
    # ---- Q3 session import (U3): end ----
    ("Q4.fuzzy", Q4, "U4", "Fuzzy matcher: every query word is an ordered subsequence of the name, description or body (ignoring case, not too spread out); contiguous, word-start and name matches rank first, project prompts win ties", "test", "-p loom-core --lib prompts"),
    ("Q4.todo-logic", Q4, "U4", "Todos: only unchecked blocking todos refuse, the refusal names each one; a comment's todo keeps its file:line reference (ranges, removed lines); one-line bounded text; count sentence", "test", "-p loom-core --lib todos"),
    ("Q4.prompts", Q4, "U4", "Hub: prompts are saved, edited and deleted, globally (LOOM_HOME/prompts.json) and per project, ids never reused, and they survive a restart; nothing reaches the CLI", "test", "-p loom-core --test hub_phase3b prompts_are_saved"),
    ("Q4.todos", Q4, "U4", "Hub: todos are added, checked, flagged, edited and deleted (projects/<slug>/todos.json) and survive a restart", "test", "-p loom-core --test hub_phase3b todos_are_added"),
    ("Q4.merge-guard", Q4, "U4", "Hub: a merge with an unchecked blocking todo is refused in the hub's merge path, the refusal names the blocker, the base branch is untouched; after the check-off the same merge goes through", "test", "-p loom-core --test hub_phase3b an_unchecked_blocking_todo"),
    ("Q4.non-blocking", Q4, "U4", "Hub: an unchecked todo that does not block (and a checked blocking one) refuses nothing", "test", "-p loom-core --test hub_phase3b a_non_blocking_unchecked_todo"),
    ("Q4.comment-todo", Q4, "U4", "Hub: Make todo on a diff comment turns it into a todo that keeps its file:line reference (single line, range, removed line, removed range) and survives a restart", "test", "-p loom-core --test hub_phase3b a_diff_comment_becomes_a_todo"),
    ("Q4.suggest", Q4, "U4", "Hub: the coordinator's suggest_todos only shows a card; todos exist only for the items accepted (one, then the rest); a dismissed card adds nothing", "test", "-p loom-core --test hub_phase3b suggested_todos_are_only_a_card"),
    ("Q4.ui-picker", Q4, "U4", "UI: the picker opens by button (popover entrance) and by Cmd+P (instant) from both composers; fuzzy filtering, Up/Down and Enter; the chosen prompt lands in the composer it was opened from and the fake CLI receives nothing", "test", "-p loom-app --test ui_phase3b the_picker_opens"),
    ("Q4.ui-manage", Q4, "U4", "UI: prompts are added, edited (including a move to every project) and deleted in the picker and in Settings > Prompts", "test", "-p loom-app --test ui_phase3b prompts_are_added_edited"),
    ("Q4.ui-guard", Q4, "U4", "UI: the todo list lives in the Context tab; Review refuses the merge naming the blocker, with its checkbox; checking it there enables the same Merge button, which merges", "test", "-p loom-app --test ui_phase3b the_context_tab_lists_todos"),
    ("Q4.ui-make-todo", Q4, "U4", "UI: Make todo on a comment card moves it to the todo list with its file:line reference, shown in the Context tab", "test", "-p loom-app --test ui_phase3b make_todo_on_a_diff_comment"),
    ("Q4.ui-suggest", Q4, "U4", "UI: the suggested-todos card; Accept adds that one todo, Dismiss adds nothing more", "test", "-p loom-app --test ui_phase3b the_coordinators_suggested_todos"),
    ("Q4.no-text-glyph-visuals", Q4, "U4", "Hard rule holds with the new picker, todo list and cards: no text glyphs as visuals", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("Q4.scene.prompt-picker", Q4, "U4", "Scene: the prompt picker over the coordinator composer with a filter typed", "scene", "prompt-picker"),
    ("Q4.scene.prompt-picker-thread", Q4, "U4", "Scene: the prompt picker over a thread's composer", "scene", "prompt-picker-thread"),
    ("Q4.scene.review-blocked", Q4, "U4", "Scene: Review with the merge refused by two blocking todos, named, with their checkboxes", "scene", "review-blocked"),
    ("Q4.scene.context-todos", Q4, "U4", "Scene: the Context tab with the todo list (a todo from a comment shows its reference)", "scene", "context-todos"),
    ("Q4.scene.settings-prompts", Q4, "U4", "Scene: Settings > Prompts with both libraries and a prompt being edited", "scene", "settings-prompts"),
    ("Q4.scene.todo-suggestions", Q4, "U4", "Scene: the coordinator's suggested-todos card, one accepted", "scene", "todo-suggestions"),
    # ---- Q4 prompt library + merge-blocking todos (U4): end ----
    ("Q5.icon-set", Q5, "U5", "Icon set: ten built-in icons (letter-mark in six colors, four dither tiles), unique ids with spoken names; an empty or unknown id resolves to the default letter-mark; the hub stores only known ids; the letter is the name's first letter or digit (accents folded, other scripts draw Loom's woven mark)", "test", "-p loom-core --lib icons"),
    ("Q5.icon-drawing", Q5, "U5", "Icons are drawn, not typed: every letter and digit has a distinct 5x7 dot matrix, every id has a look, the four dither tiles are distinct Bayer patterns with ink and gaps", "test", "-p loom-app --lib icons::"),
    ("Q5.icon-hub", Q5, "U5", "Hub: UpdateProject stores a chosen icon in project.json, refuses an unknown id (falls back to the default), leaves it alone on other edits, and the restarted hub reports it; nothing reaches the CLI", "test", "-p loom-core --test hub_phase3b a_project_icon_is_stored"),
    ("Q5.ui-icons", Q5, "U5", "UI: a new project shows the default letter-mark in its sidebar row and the Overview; the Settings picker offers every icon as a named radio; choosing a teal letter-mark, then a dither tile, shows in the sidebar and the Overview without changing the row height, and survives a relaunch", "test", "-p loom-app --test ui_phase3b the_icon_picker_sets_a_project_icon"),
    ("Q5.ui-test-notification", Q5, "U5", "UI: Send test notification posts one labelled test through the poster seam even with Loom in front; unbundled (the real path in this test binary) and unavailable it says so in words and posts nothing; a real park posts only when Loom is not in front, an ordinary turn does not", "test", "-p loom-app --test ui_phase3b send_test_notification_posts"),
    ("Q5.park-notice", Q5, "U5", "Hub: a thread parked on a usage limit notifies as thread_parked saying 'Parked on a usage limit' with when Loom resumes it, or that it is manual-resume only (no reset reported; auto-resume off), never as needs-input", "test", "-p loom-core --test hub_phase3b a_thread_parked_on_a_usage_limit"),
    ("Q5.notify-policy", Q5, "U5", "The per-project notification policy test still passes unchanged (default / every turn / off)", "test", "-p loom-app --lib notification_policy"),
    ("Q5.no-text-glyph-visuals", Q5, "U5", "Hard rule holds with the icons and the picker: no text glyphs as visuals (the letter-mark is a dot matrix drawn as geometry)", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("Q5.scene.settings-icon", Q5, "U5", "Scene: the icon picker in Settings > General with every built-in icon and one chosen", "scene", "settings-icon"),
    ("Q5.scene.sidebar-icons", Q5, "U5", "Scene: the sidebar with projects carrying different icons (the default included) beside the selected, working, waiting and unread row states", "scene", "sidebar-icons"),
    ("Q5.scene.settings-notify", Q5, "U5", "Scene: Settings with the Send test notification button and what it says when notifications are unavailable", "scene", "settings-notify"),
    # ---- Q5 project icons + notification path (U5): end ----
]

# Keys each scene must contain (flat, stable; see docs/keys.md).
SCENE_KEYS = {
    "empty": ["sidebar-new", "empty-new", "sidebar-providers"],
    "new-project": ["np-name", "np-goal", "np-create", "np-add-repo", "np-disclosure"],
    "conversation": ["composer-input", "composer-send", "conv-list", "entry:1", "entry:2", "thread-card:t-0001", "sidebar-new", "project:checkout-redesign", "overview-toggle"],
    "suggestions": ["suggest:3:start:1", "suggest:3:start-all", "proposal:4:apply", "proposal:4:dismiss"],
    "overview-groups": ["limits", "limits-5h", "limits-7d", "overview-tabs", "group:ready_for_review", "group:waiting_on_you", "group:working", "group:landing", "group:idle", "group:resolved", "thread:t-0001"],
    "thread-open": ["thread-tabs", "thread-back", "thread-menu", "thread-composer-input", "thread-list", "item:1", "thread-review", "thread-state"],
    "permission": ["perm:req-1:allow", "perm:req-1:allow-session", "perm:req-1:deny", "thread-reason"],
    "context": ["context-add", "context-add-folder", "context-item:f-1", "context-item:f-3"],
    "scheduled": ["sched-new", "sched:s-001", "sched-toggle:s-001"],
    "review": ["review-comments-count", "review-send-comments", "review-merge", "review-copy", "review-back", "review-summary", "review-diff"],
    "settings-general": ["settings-tabs", "settings-name", "settings-coord-model", "settings-thread-model", "settings-instructions-input", "settings-instructions-save", "settings-instructions-count", "settings-disclosure"],
    "settings-memory": ["settings-memory-enabled", "settings-memory-file:decisions.md", "settings-memory-input", "settings-memory-undo", "settings-memory-index"],
    "settings-usage": ["settings-usage-row:coordinator", "settings-usage-row:t-0001", "settings-usage-row:total", "settings-usage-5h"],
    "settings-advanced": ["settings-pause", "settings-restart", "settings-archive", "settings-delete", "settings-cli"],
    "paused": ["banner-paused", "banner-resume"],
    "cli-missing": ["banner-cli-missing", "banner-recheck"],
    "route-choice": ["route:9:answer", "route:9:new", "route:9:existing", "banner-restart"],
    "strip-quiet": ["strip", "strip-field", "strip-quiet"],
    "strip-thinking": ["strip", "strip-field", "strip-coordinator", "conv-stream"],
    "strip-tool": ["strip", "strip-field", "strip-chip:t-0002", "strip-chip:t-0004"],
    "strip-waiting": ["strip", "strip-field", "strip-waiting", "approvals", "cperm:req-1:allow", "cperm:req-1:deny"],
    "strip-parked": ["strip", "strip-field", "strip-chip:t-0002", "limits", "limits-5h", "limits-7d", "limits-5h-reset"],
    "composer-queue": ["composer-queue", "cqueue:1", "cqueue:1:remove", "cqueue:2", "composer-hint", "thread-queue", "tqueue:5", "tqueue:5:remove", "tqueue:5:send", "thread-composer-hint"],
    "thread-checkpoints": ["thread-tabs", "checkpoints", "checkpoints-blocked", "checkpoint:4", "checkpoint:3", "checkpoint:3:files", "checkpoint:3:chat", "checkpoint:3:both"],
    "review-comments": ["review-comments-count", "review-send-comments", "comment:1", "comment:1:resolve", "comment:1:delete", "comment:2", "review-adrift", "comment:3", "comment-draft", "comment-draft-input", "comment-draft-save", "comment-draft-cancel"],
    "thread-parked": ["thread-park", "thread-continue", "thread-state", "strip-chip:t-0002"],
    "strip-finished": ["strip", "strip-field", "strip-chip:t-0001"],
    # ---- Phase 3: each milestone's scenes go directly above its own "end" line. ----
    # ---- Q1 scenes: end ----
    # ---- Q2 scenes: end ----
    # ---- Q3 scenes: end ----
    "prompt-picker": ["picker", "picker-search", "picker-new", "picker-item:g-001", "picker-item:pr-001", "picker-edit:g-001", "picker-delete:g-001", "picker-count", "composer-library"],
    "prompt-picker-thread": ["picker", "picker-search", "picker-item:pr-001", "picker-item:pr-002", "picker-item:g-003", "thread-composer-library", "composer-library"],
    "review-blocked": ["review-merge", "review-todo-blockers", "review-todo-refusal", "review-todo:1", "review-todo:1:done", "review-todo:1:ref", "review-todo:2:done"],
    "context-todos": ["todos", "todos-count", "todo-input", "todo-blocks", "todo-add", "todo-list", "todo:1", "todo:1:done", "todo:1:blocks", "todo:1:delete", "todo:1:ref", "todo:4:done", "context-add"],
    "settings-prompts": ["settings-tabs", "settings-prompts", "settings-prompt-new", "prompt-form", "prompt-form-name", "prompt-form-desc", "prompt-form-body", "prompt-form-scope", "prompt-form-save", "prompt-form-cancel", "settings-prompt:pr-001", "settings-prompt-edit:pr-001", "settings-prompt-delete:pr-001"],
    "todo-suggestions": ["todosug:10:accept:1", "todosug:10:accept:2", "todosug:10:accept-all", "todosug:10:dismiss", "todosug:10:item:0", "composer-library"],
    # ---- Q4 scenes: end ----
    "settings-icon": ["settings-tabs", "settings-icon", "settings-icon-current", "settings-icon:letter-indigo", "settings-icon:letter-teal", "settings-icon:letter-green", "settings-icon:letter-amber", "settings-icon:letter-rose", "settings-icon:letter-slate", "settings-icon:tile-weave", "settings-icon:tile-twill", "settings-icon:tile-dusk", "settings-icon:tile-halo"],
    "sidebar-icons": ["project:checkout-redesign", "project-icon:checkout-redesign", "project-icon:billing-audit", "project-icon:design-system", "project-icon:onboarding-emails", "project-icon:roadmap-2026", "project-icon:search-ranking", "project-icon:docs-site", "project-icon:kanji-notes", "overview-icon"],
    "settings-notify": ["settings-notify", "settings-notify-test", "settings-notify-result", "settings-notifications"],
    # ---- Q5 scenes: end ----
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


def scene_check(name, outdir, log):
    scenes = outdir / "scenes"
    scenes.mkdir(parents=True, exist_ok=True)
    problems, lines = [], []
    for theme in ("light", "dark"):
        png = scenes / f"{name}-{theme}.png"
        tree = scenes / f"{name}.json"
        cmd = f"'{LOOM}' --scene {name} --snap '{png}' --tree '{tree}' --theme {theme} --settle --size 1280x800 --scale 2"
        code, out = run(cmd, log.with_suffix(f".{theme}.log"), timeout=120)
        lines.append(out[-400:])
        if code != 0 or not png.exists():
            problems.append(f"{theme}: render failed (exit {code})")
            continue
        w, h, distinct = png_stats(png)
        if (w, h) != (2560, 1600):
            problems.append(f"{theme}: PNG is {w}x{h}, expected 2560x1600")
        if distinct < 24:
            problems.append(f"{theme}: PNG looks blank ({distinct} distinct sampled values)")
    tree = scenes / f"{name}.json"
    if tree.exists():
        t = json.loads(tree.read_text())
        els = t.get("elements", [])
        keys = {e.get("key") for e in els if e.get("key")}
        # Phase 2: the activity strip is on every screen.
        missing = [k for k in SCENE_KEYS.get(name, []) + ["strip", "strip-field"] if k not in keys]
        if missing:
            problems.append("missing keys: " + ", ".join(missing))
        vw, vh = (t.get("viewport") or [1280.0, 800.0])[:2]
        for e in els:
            k, r = e.get("key"), e.get("rect") or [0, 0, 1, 1]
            if k in SCENE_KEYS.get(name, []):
                if r[2] <= 0 or r[3] <= 0:
                    problems.append(f"{k} has zero area")
                # Below the fold of a scroll viewport is fine; outside the window with no
                # scrolling ancestor is a layout bug.
                scrolls = any("scroll" in seg for seg in (e.get("path") or "").split("/")[:-1])
                if not scrolls and (r[0] < -1 or r[1] < -1 or r[0] + r[2] > vw + 1 or r[1] + r[3] > vh + 1):
                    problems.append(f"{k} is outside the window {r}")
        if t.get("warnings"):
            problems.append(f"{len(t['warnings'])} rune warning(s): {json.dumps(t['warnings'])[:200]}")
    log.write_text("\n".join(lines) + "\n" + "\n".join(problems) + "\n")
    return ("PASS", f"light+dark rendered, {len(SCENE_KEYS.get(name, []))} required keys present") if not problems else ("FAIL", "; ".join(problems))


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


def main():
    want = (sys.argv[1] if len(sys.argv) > 1 else "all").lower()
    upto = 99 if want == "all" else (15 + int(want[1:]) if want.startswith("q") else 10 + int(want[1:]) if want.startswith("p") else int(want.lstrip("m")))
    label = want if want == "all" or want[0] in "pq" else f"m{upto}"
    outdir = ROOT / "evidence" / label
    logs = outdir / "logs"
    logs.mkdir(parents=True, exist_ok=True)
    deferred = json.loads((ROOT / "scripts" / "deferred.json").read_text()) if (ROOT / "scripts" / "deferred.json").exists() else {}
    baseline_path = ROOT / "scripts" / "verify.baseline.json"
    baseline = set(json.loads(baseline_path.read_text())) if baseline_path.exists() else set()
    only = os.environ.get("LOOM_ONLY")

    results = {}
    for cid, ms, feature, title, kind, arg in CHECKS:
        if ms > upto or (only and not re.search(only, cid)):
            continue
        t0 = time.time()
        log = logs / f"{cid}.log"
        if cid in deferred:
            status, detail = deferred[cid].split(":", 1) if ":" in deferred[cid] else ("DEFERRED", deferred[cid])
            status, detail = status.strip(), detail.strip()
        elif kind == "cmd":
            code, out = run(arg, log)
            status, detail = ("PASS", "exit 0") if code == 0 else ("FAIL", (out.strip().splitlines() or [f"exit {code}"])[-1][:300])
        elif kind == "test":
            status, detail = test_check(arg, log)
        elif kind == "scene":
            status, detail = scene_check(arg, outdir, log)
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
        elif kind == "note":
            status, detail = "FAIL", "a note check needs an entry in scripts/deferred.json"
        else:
            status, detail = "FAIL", f"unknown check kind {kind}"
        regression = status == "FAIL" and cid in baseline
        results[cid] = {"status": status, "milestone": ms, "feature": feature, "title": title, "detail": detail, "secs": round(time.time() - t0, 1), "regression": regression}
        print(f"{status:<8} {cid:<26} {title}" + (f"\n         -> {detail}" if status != "PASS" else "") + ("\n         -> REGRESSION: passed at an earlier milestone" if regression else ""), flush=True)

    counts = {s: sum(1 for r in results.values() if r["status"] == s) for s in ("PASS", "FAIL", "BLOCKED", "DEFERRED")}
    summary = {"run": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "milestone": label, "real_cli": REAL, "counts": counts, "results": results}
    if not only:
        (outdir / "verify.json").write_text(json.dumps(summary, indent=2) + "\n")
        rows = ["| Check | Feature | Result | Detail |", "|---|---|---|---|"]
        for cid, r in results.items():
            rows.append(f"| {cid} {r['title']} | {r['feature']} | **{r['status']}** | {r['detail'].replace('|', '/')} |")
        (outdir / "scorecard.md").write_text(f"# Loom verify: {label}\n\nRun {summary['run']} · real CLI checks {'on' if REAL else 'off'} · " + " · ".join(f"{k} {v}" for k, v in counts.items()) + "\n\n" + "\n".join(rows) + "\n")
        if counts["FAIL"] == 0 and want != "all":
            baseline_path.write_text(json.dumps(sorted(baseline | {c for c, r in results.items() if r["status"] == "PASS"}), indent=1) + "\n")
    print(f"\n{label}: " + "  ".join(f"{k} {v}" for k, v in counts.items()))
    sys.exit(1 if counts["FAIL"] else 0)


if __name__ == "__main__":
    main()
