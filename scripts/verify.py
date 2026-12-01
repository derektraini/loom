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
# Phase-4 milestones (the design critique fixes): R1..R6 are 21..26.
R1, R2, R3, R4, R5, R6 = 21, 22, 23, 24, 25, 26


def tag_of(ms):
    """The evidence folder / git tag of a milestone number."""
    return f"r{ms - 20}" if ms > 20 else f"q{ms - 15}" if ms > 15 else f"p{ms - 10}" if ms > 10 else f"m{ms}"

# (id, milestone, feature, title, kind, arg)
#   kind "cmd":   shell command, PASS on exit 0
#   kind "test":  cargo test args; PASS on exit 0 with at least one test run
#   kind "scene": scene name; renders light + dark and checks the tree for required keys
#   kind "real":  scripts/smoke_real.sh check id (needs LOOM_REAL=1)
#   kind "alias": an earlier milestone's check that a later milestone closed: it takes the
#                 verdict of the named check in the same run (DEFERRED before that milestone)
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
    ("M4.scene.overview-groups", 4, "F4", "Scene: Overview with its groups (R5.17: grouped by display state; Merging and Done replace Landing, Idle and Resolved, Queued is its own group)", "scene", "overview-groups"),
    ("M4.scene.suggestions", 4, "F2", "Scene: suggestion and proposal cards", "scene", "suggestions"),
    ("M4.scene.thread-open", 4, "F3", "Scene: thread open in the Overview pane", "scene", "thread-open"),
    ("M4.scene.permission", 4, "F3", "Scene: permission card", "scene", "permission"),
    ("M4.real.R8", 4, "A1", "REAL: kill mid-turn, restart -> thread Idle, orphan reaped, resume works", "real", "r8"),
    ("M4.real.R9", 4, "F3", "REAL: two threads on one repository -> distinct worktrees and branches, no cross-talk", "real", "r9"),

    ("M5.memory-unit", 5, "F5", "Memory writer: sections, index, history, undo, tombstones, safe file names", "test", "-p loom-core --lib memory"),
    ("M5.memory-flow", 5, "F5", "Memory: three inlets, curation, brief injection, memory_update, forget, undo, off switch", "test", "-p loom-core --test hub_lifecycle memory_three_inlets"),
    ("M5.instructions", 5, "F5", "Instruction proposals need a click; the 16,000 limit holds in the store", "test", "-p loom-core --test hub_lifecycle instructions_proposals"),
    ("M5.ui-settings", 5, "F5", "UI: instructions editor (R5.18: saves on Cmd+Enter with Saved shown, no Save button; past the limit nothing is saved on Cmd+Enter or blur; Escape restores the saved text), every Settings tab, Pause", "test", "-p loom-app --test ui_flows instructions_past"),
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
    ("M10.import-session", 10, "F1", "Import a local CLI session into a project (the plan's stretch item; built in phase 3, proved by Q3.real.R20)", "alias", "Q3.real.R20"),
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
    ("M10.report", 10, "infra", "The phase 1-4 report (docs/history) exists and its scorecard matches this run's verify.json", "cmd", "python3 scripts/scorecard.py --check"),
    ("M9.visual", 9, "infra", "Agent-reviewed visual rubric over every scene (clipping, overlap, contrast, empty states, alignment) >= 90%", "cmd", "python3 scripts/check_visual.py"),

    # ---- Phase 2 (Tier 1). Milestones P1..P5 are numbered 11..15 here. ----
    ("P1.activity-phrases", P1, "T1", "Tool events become specific plain-language phrases (running cargo test, editing src/main.rs)", "test", "-p loom-core --lib activity"),
    ("P1.activity-stream", P1, "T1", "Hub: the activity stream names each real tool event, a permission wait, and empties when the turn ends; coordinator outcomes are sentences", "test", "-p loom-core --test hub_phase2 the_activity_stream a_permission_prompt_is_the_named"),
    ("P1.strip-model", P1, "T1", "Strip: one truth per subject (All quiet, coordinator, per-thread chip with action + elapsed, queued, waiting pinned + counted, stall named, park countdown, finished)", "test", "-p loom-app --lib strip"),
    ("P1.dither-field", P1, "T1", "Dither field: real Bayer matrix; quiet still, thinking wave, tool density, waiting freeze, park refill, finished band; density continuous and retargetable mid-flight", "test", "-p loom-app --lib dither"),
    ("P1.ui-strip", P1, "T1", "UI: the strip follows a real run (quiet -> thinking -> outcome -> waiting with Dock count -> tool with elapsed -> finished -> quiet); a worker's approval is mirrored above the coordinator composer and answered in the thread (re-pointed by R1)", "test", "-p loom-app --test ui_phase2 the_strip_always"),
    ("P1.ui-launch", P1, "T1", "UI: the launch letter-mark is gone within 300 ms and a key or press skips it", "test", "-p loom-app --test ui_phase2 the_launch_mark"),
    ("P1.ui-first-project", P1, "T1", "UI: the first project's name materialises through a dither veil once (not for a second project, not after relaunch); the empty state carries the still halftone illustration", "test", "-p loom-app --test ui_phase2 the_first_project"),
    ("P1.no-text-glyph-visuals", P1, "T1", "Hard rule: no ASCII or text glyphs as visuals (no spinner/loader component, no glyph-art characters) anywhere in the app's sources", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("P1.motion-tokens", P1, "T1", "Motion tokens: the two cubic-bezier curves, durations in range, press 0.97, entrance 0.95, exits 20% faster, non-uniform 30-80 ms stagger", "test", "-p loom-app --lib motion_tokens"),
    ("P1.scene.strip-quiet", P1, "T1", "Scene: strip, quiet", "scene", "strip-quiet"),
    ("P1.scene.strip-thinking", P1, "T1", "Scene: strip, coordinator thinking", "scene", "strip-thinking"),
    ("P1.scene.strip-tool", P1, "T1", "Scene: strip, tool running + queued", "scene", "strip-tool"),
    ("P1.scene.strip-waiting", P1, "T1", "Scene: strip, waiting on you, with the mirror line above the composer (re-pointed by R1)", "scene", "strip-waiting"),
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
    ("P3.hints", P3, "T3", "The modifier picks the mode, and the send control says what Enter does right now (R4.12: its label Send / Steer / Queue, queue-because-it-cannot-steer named in its tooltip with the other modes); every state's label is the mode Enter sends", "test", "-p loom-app --lib compose"),
    ("P3.ui-thread", P3, "T3", "UI: thread composer: Enter steers (transcript says steered), Option+Enter lists queued messages with remove controls and the strip says queued, Cmd+Enter interrupts and sends; the send control's label and tooltip follow the thread's state (R4.12, was the hint line); each message reaches the CLI once", "test", "-p loom-app --test ui_phase2 the_thread_composer_steers"),
    ("P3.ui-coordinator", P3, "T3", "UI: coordinator composer: the send control says Queue while busy and its tooltip why (R4.12, was the hint line), Stop beside it, queued messages are listed and removable, Cmd+Enter stops the turn and sends", "test", "-p loom-app --test ui_phase2 the_coordinator_composer_queues"),
    ("P3.scene.composer-queue", P3, "T3", "Scene: both composers with queued messages and their state-aware send controls (R4.12: the hint lines are gone)", "scene", "composer-queue"),
    ("P3.real.R13", P3, "T3", "REAL: a message sent while a real claude turn runs is taken into that turn (acknowledged mid-turn, one turn) and shapes the reply", "real", "r13"),
    ("P3.real.R14", P3, "T3", "REAL: a real pi run accepts a mid-run steer on its steering channel (one settled run, reply shows it)", "real", "r14"),
    ("P4.git", P4, "T4", "Checkpoint plumbing: a snapshot holds tracked, staged and untracked files through a temporary index and moves nothing; restore writes files back, removes new ones, leaves HEAD alone and is undoable; an outside change is detected; a plain folder gets a private repository", "test", "-p loom-core --lib checkpoint"),
    ("P4.every-turn", P4, "T4", "Every ended turn writes a checkpoint: full worktree state incl. untracked files in refs/loom/checkpoints/<project>/<thread>/<turn>, with summary, files-changed count, transcript position and session alongside; hidden from branches and the worktree", "test", "-p loom-core --test hub_phase2 every_ended_turn_is_checkpointed"),
    ("P4.revert", P4, "T4", "Revert files only / chat only / both; each revert is checkpointed first and undone from that row; a chat revert starts a fresh provider session briefed with the conversation so far, and undoing it resumes the original session; nothing outside the worktree and transcript is touched", "test", "-p loom-core --test hub_phase2 revert_files_chat_or_both"),
    ("P4.conflict", P4, "T4", "A files revert stops with a plain explanation when the worktree changed outside the thread (no force, no checkpoint written, chat revert still available) and nothing is reverted under a running turn; a stopped turn is checkpointed too", "test", "-p loom-core --test hub_phase2 a_files_revert_stops"),
    ("P4.no-worktree", P4, "T4", "A thread that works in the shared repository says in place that its files are not checkpointed; a files revert is refused with that reason", "test", "-p loom-core --test hub_phase2 a_thread_without_its_own_worktree"),
    ("P4.merge-prune", P4, "T4", "Checkpoints are excluded from the in-app merge (no checkpoint commit on the base branch), kept across the merge and a pause, and pruned when the project is deleted; a research thread keeps its own in a private repository", "test", "-p loom-core --test hub_phase2 checkpoints_stay_out_of_the_merge"),
    ("P4.ui-checkpoints", P4, "T4", "UI: the checkpoint list shows each turn (time, summary, files changed) with its revert actions (R4.13: one Revert control opening files / chat / both, none on Start); revert files and undo from the list; a conflict is explained in place (one sentence, the hub's explanation behind Details) and forces nothing; chat revert rewinds the conversation", "test", "-p loom-app --test ui_phase2 the_checkpoint_list_reverts"),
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
    ("Q1.both-ways", Q1, "U1", "A claude thread continues on pi and a pi thread continues on claude, in place: same id, worktree, branch and checkpoints, a new provider session recorded as a segment, the trail claude then pi", "test", "-p loom-core --test hub_phase3 a_claude_thread_continues_on_pi a_pi_thread_continues_on_claude"),
    ("Q1.packet", Q1, "U1", "What the new provider is actually sent: the packet with the project instructions, the four summary parts and the last 10 turns verbatim (not the 11th-oldest), on its first message; a handoff alone spends nothing", "test", "-p loom-core --test hub_phase3 a_claude_thread_continues_on_pi"),
    ("Q1.summary-oneshot", Q1, "U1", "The summary is written by exactly one stripped one-shot on the receiving provider (no tools, no session; schema output on claude), never by a conversational session", "test", "-p loom-core --test hub_phase3 a_claude_thread_continues_on_pi a_pi_thread_continues_on_claude"),
    ("Q1.fallback", Q1, "U1", "A summary call that fails or answers with no usable summary does not stop the handoff: the packet is assembled from the thread record and says so, in the packet and in the event", "test", "-p loom-core --test hub_phase3 a_summary_that_fails"),
    ("Q1.parked", Q1, "U1", "A parked thread's handoff clears the park and runs the pending turn on the new provider in one app-written message, with zero further writes to the parked provider's session (counted)", "test", "-p loom-core --test hub_phase3 a_parked_thread_hands"),
    ("Q1.refusals", Q1, "U1", "A handoff is refused in words while a turn runs, while one is being prepared, and onto the provider it is already on; messages written during preparation go to the new provider", "test", "-p loom-core --test hub_phase3 a_handoff_is_refused"),
    ("Q1.quit", Q1, "U1", "A handoff cut off by a quit (or a crash) leaves the thread on its old provider, says so, and never sends what was written meanwhile", "test", "-p loom-core --test hub_phase3 a_handoff_cut_off_by_a_quit"),
    ("Q1.git-level", Q1, "U1", "Checkpoints, the diff and diff comments work across a handoff: a pre-handoff checkpoint reverts files after it, and comments reach the new provider", "test", "-p loom-core --test hub_phase3 checkpoints_diff_comments"),
    ("Q1.chat-revert", Q1, "U1", "A chat revert across a handoff goes back to the earlier provider's session when it is that point in time, otherwise a fresh session on the current provider; no packet either way", "test", "-p loom-core --test hub_phase3 a_chat_revert_across_a_handoff"),
    ("Q1.usage", Q1, "U1", "Usage rows are attributed to the right provider (the summary call to the receiving one) and the cost checkpoint restarts with the new session", "test", "-p loom-core --test hub_phase3 a_claude_thread_continues_on_pi a_pi_thread_continues_on_claude"),
    ("Q1.suggest", Q1, "U1", "The coordinator's suggest_handoff only produces a card (dismissable; accepting it is the ordinary handoff), and its thread table shows each thread's provider", "test", "-p loom-core --test hub_phase3 the_coordinator_can_only_suggest"),
    ("Q1.ui-menu", Q1, "U1", "UI: Continue on pi from the thread menu; the event card with its Show packet disclosure; the strip says 'Fix tests handed off from claude to pi'; the header shows 'claude, then pi'", "test", "-p loom-app --test ui_phase3 a_thread_continues_on_pi_from_its_menu"),
    ("Q1.ui-parked", Q1, "U1", "UI: a parked thread offers Continue on pi beside Resume now, and pressing it runs the pending turn on pi", "test", "-p loom-app --test ui_phase3 a_parked_thread_offers"),
    ("Q1.ui-unavailable", Q1, "U1", "UI: with pi missing the control is disabled and the reason is written beside it (and in the menu)", "test", "-p loom-app --test ui_phase3 without_pi_the_handoff_control"),
    ("Q1.ui-suggestion", Q1, "U1", "UI: the coordinator's suggestion card with Continue and Dismiss", "test", "-p loom-app --test ui_phase3 the_coordinators_handoff_suggestion"),
    ("Q1.packet-unit", Q1, "U1", "Packet assembly: last 10 turns verbatim, messages never sent left out, long messages cut with a pointer, summary parsed from schema / fence / bare object, models and efforts translated", "test", "-p loom-core --lib handoff"),
    ("Q1.scene.handoff-packet", Q1, "U1", "Scene: a thread handed off from claude to pi with its packet open and the trail in the header", "scene", "handoff-packet"),
    ("Q1.scene.handoff-preparing", Q1, "U1", "Scene: a handoff being prepared (dither field and words)", "scene", "handoff-preparing"),
    ("Q1.scene.parked-handoff", Q1, "U1", "Scene: a parked thread offering Continue on pi beside Resume now", "scene", "parked-handoff"),
    ("Q1.scene.handoff-unavailable", Q1, "U1", "Scene: the handoff control disabled with its reason when pi is missing", "scene", "handoff-unavailable"),
    ("Q1.scene.handoff-suggestion", Q1, "U1", "Scene: the coordinator's handoff suggestion card", "scene", "handoff-suggestion"),
    ("Q1.real.R17", Q1, "U1", "REAL: a real claude thread told a code word continues on real pi, which answers the code word from the packet alone", "real", "r17"),
    ("Q1.real.R18", Q1, "U1", "REAL: a real pi thread told a code word continues on real claude, which answers the code word from the packet alone", "real", "r18"),
    ("Q1.windowed", Q1, "U1", "Windowed screenshot of the handoff event with its packet open is in evidence/phase3/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase3/windowed/handoff-packet.png"),
    # ---- Q1 same-thread provider handoff (U1): end ----
    ("Q2.fan-out", Q2, "U2", "A fan-out of 3 starts three code threads with distinct outcomes (different files, different summaries, one with uncommitted and untracked work), each in its own worktree, one card in the conversation, nothing written to the main checkout", "test", "-p loom-core --test hub_phase3 a_fan_out_of_three_runs_distinct"),
    ("Q2.pinned-base", Q2, "U2", "Every attempt forks from the one commit pinned when the group is created, even when the base branch moves before the last attempt is prepared", "test", "-p loom-core --test hub_phase3 a_fan_out_of_three_runs_distinct"),
    ("Q2.ceiling", Q2, "U2", "Ceiling, counted at every step: members of an active group may run while fewer than 4 run; a non-member queued during the fan-out waits until fewer than 2 run; after the group ends the ceiling is 2 again for its former members too", "test", "-p loom-core --test hub_phase3 the_ceiling_is_four_only_for_members"),
    ("Q2.ceiling-two-projects", Q2, "U2", "Two projects' active fan-outs share one ceiling of 4: exceptions never stack past 4", "test", "-p loom-core --test hub_phase3 two_projects_cannot_stack"),
    ("Q2.ceiling-unit", Q2, "U2", "The ceiling rule as a pure function: 2 for everyone, 4 only for members of an active group, never more", "test", "-p loom-core --lib fanout"),
    ("Q2.compare", Q2, "U2", "Compare data per candidate (diff stat, files, final summary, elapsed time in turns, cost from its usage rows, state) matches what each candidate actually did", "test", "-p loom-core --test hub_phase3 a_fan_out_of_three_runs_distinct"),
    ("Q2.refusals", Q2, "U2", "A fan-out is refused in words for a count outside 2..4, a project without a repository, a repository with worktrees off, and while another group is active in the project", "test", "-p loom-core --test hub_phase3 a_fan_out_is_refused_in_words"),
    ("Q2.pick", Q2, "U2", "Picking a winner merges exactly that candidate through the guarded merge (Hub::merge), and only then archives the others", "test", "-p loom-core --test hub_phase3 picking_a_winner_merges_exactly_it"),
    ("Q2.archive-lossless", Q2, "U2", "Archived candidates keep branch, transcript, checkpoints (an archive checkpoint with its own ref) and comments, lose their worktree, refuse messages and merges in words, and reopen as normal threads with exactly their files, uncommitted and untracked included", "test", "-p loom-core --test hub_phase3 picking_a_winner_merges_exactly_it"),
    ("Q2.blocked", Q2, "U2", "A pick the guarded merge refuses (uncommitted winner), blocks (dirty main checkout) or that conflicts archives nothing, leaves the group active and says why", "test", "-p loom-core --test hub_phase3 a_refused_blocked_or_conflicting_pick"),
    ("Q2.recovery", Q2, "U2", "A quit mid fan-out leaves the group whole and active (the exception still holds); a quit between merge and archive, or mid-archive, is finished at the next launch; a reopened loser is never archived again", "test", "-p loom-core --test hub_phase3 a_quit_mid_fan_out"),
    ("Q2.suggest", Q2, "U2", "The coordinator's suggest_fanout only produces a card (count brought into 2..4, unknown repository refused); starting it is the ordinary FanOut and marks the card", "test", "-p loom-core --test hub_phase3 the_coordinator_can_only_suggest_a_fan_out"),
    ("Q2.ui-flow", Q2, "U2", "UI: the Fan out dialog (prompt, 3 preselected, ceiling line, dirty-checkout line), the group in the Overview, the compare cards and their contents, a candidate's full diff with a comment on a line and Back to the comparison, picking a winner, an archived candidate and its Reopen", "test", "-p loom-app --test ui_phase3 fan_out_from_the_dialog"),
    ("Q2.ui-suggestion", Q2, "U2", "UI: the coordinator's fan-out suggestion card with Fan out and Dismiss", "test", "-p loom-app --test ui_phase3 the_coordinators_fan_out_suggestion"),
    ("Q2.scene.compare", Q2, "U2", "Scene: the compare view with three attempts in different states (finished, working, finished with uncommitted work)", "scene", "compare"),
    ("Q2.scene.fanout-dialog", Q2, "U2", "Scene: the Fan out dialog with the ceiling and dirty-checkout lines", "scene", "fanout-dialog"),
    ("Q2.scene.compare-picked", Q2, "U2", "Scene: a picked group: the winner merged, two attempts archived with Reopen", "scene", "compare-picked"),
    ("Q2.scene.fanout-overview", Q2, "U2", "Scene: the fan-out in the Overview and its card in the conversation", "scene", "fanout-overview"),
    ("Q2.scene.fanout-suggestion", Q2, "U2", "Scene: the coordinator's fan-out suggestion card", "scene", "fanout-suggestion"),
    ("Q2.real.R19", Q2, "U2", "REAL: a real fan-out of 2 on a trivial task: both from one pinned commit, both compared, one picked and merged, the other archived and reopened with its files", "real", "r19"),
    ("Q2.windowed", Q2, "U2", "Windowed screenshot of the fan-out compare view is in evidence/phase3/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase3/windowed/compare.png"),
    # ---- Q2 fan-out compare (U2): end ----
    ("Q3.engine-list", Q3, "U3", "Both CLI stores are listed from fixture directories in their real formats: newest first, first-prompt preview, last active, cwd; other folders and look-alike siblings left out; a subfolder and a linked worktree included; bookkeeping-only, empty, torn and sidechain records tolerated", "test", "-p loom-engine --test sessions sessions_for_a_repository pi_sessions_list"),
    ("Q3.engine-parse", Q3, "U3", "A stored claude or pi session parses into Loom's item kinds (user, assistant, tool with its result), with the cumulative cost a resume continues from", "test", "-p loom-engine --test sessions transcript_parses pi_sessions_list"),
    ("Q3.engine-unit", Q3, "U3", "Store folder names match the real CLIs', ISO times parse, containment is by path component, CLI noise is not a prompt", "test", "-p loom-engine --lib sessions"),
    ("Q3.fake-store", Q3, "U3", "The fake CLI writes claude- and pi-format records when a store is named (never the real ones) and resumes a record it never ran", "test", "-p loom-fakeagent --lib native"),
    ("Q3.list", Q3, "U3", "The project's import list: this project's repositories only (folder, subfolder, linked worktree), newest first, with place, 'differs from the project folder', provider and kind; sessions Loom already holds (its own threads', imported ones) are left out", "test", "-p loom-core --test hub_phase3c the_import_list_shows"),
    ("Q3.bind", Q3, "U3", "Importing binds a thread to the native id (resume on first spawn, the session's own folder, origin import) and sends nothing; the transcript renders from the record", "test", "-p loom-core --test hub_phase3c an_imported_claude_session_resumes"),
    ("Q3.true-resume", Q3, "U3", "The next message resumes that same session (--resume <id>, no --name, the session's third message): the record for that id grows with Loom's message and no new session file appears", "test", "-p loom-core --test hub_phase3c an_imported_claude_session_resumes"),
    ("Q3.usage-baseline", Q3, "U3", "The first usage row after an import is the new turn's cost only; the session's earlier spend is the baseline, never booked (claude and pi)", "test", "-p loom-core --test hub_phase3c an_imported_claude_session_resumes an_imported_pi_session_resumes"),
    ("Q3.checkpoints", Q3, "U3", "Checkpoints start at the import (chat only; no file snapshot in a folder Loom did not create, said in place), then each Loom-run turn", "test", "-p loom-core --test hub_phase3c an_imported_claude_session_resumes"),
    ("Q3.worktree", Q3, "U3", "A session in a linked worktree runs there, is reviewable against the base from the merge base, gets no Loom refs, and survives a project delete with 'remove worktrees'", "test", "-p loom-core --test hub_phase3c a_session_in_a_linked_worktree"),
    ("Q3.pi-resume", Q3, "U3", "pi sessions import as resumable: the thread continues the record by file (--session <file>), which grows; no new file", "test", "-p loom-core --test hub_phase3c an_imported_pi_session_resumes"),
    ("Q3.read-only", Q3, "U3", "A session whose folder is gone imports read-only: sends and handoffs are refused in words; Continue as new thread starts a fresh ordinary thread whose first message carries a Q1 packet from the imported transcript", "test", "-p loom-core --test hub_phase3c a_read_only_import"),
    ("Q3.restart", Q3, "U3", "An import survives a relaunch (nothing sent) and resumes the same session afterwards", "test", "-p loom-core --test hub_phase3c an_import_survives_a_restart"),
    ("Q3.handoff-after", Q3, "U3", "An imported thread can be handed off (Q1): the imported session becomes the first segment, the new provider gets its own session and the packet", "test", "-p loom-core --test hub_phase3c an_imported_thread_can_be_handed_off"),
    ("Q3.refusals", Q3, "U3", "A file outside the provider's store, or a session outside the project's repositories, is not imported, in words", "test", "-p loom-core --test hub_phase3c imports_are_refused"),
    ("Q3.ui-list", Q3, "U3", "UI: Import session from the Overview; rows newest first with preview, last active, directory, 'differs from the project folder', provider and the kind in words; one sentence per row to VoiceOver", "test", "-p loom-app --test ui_phase3c the_import_list_opens"),
    ("Q3.ui-import", Q3, "U3", "UI: importing opens the thread with its imported transcript and where it works; a turn from its composer resumes the session", "test", "-p loom-app --test ui_phase3c importing_shows_the_transcript"),
    ("Q3.ui-read-only", Q3, "U3", "UI: a read-only import says why, its composer is disabled, and Continue as new thread starts the new thread", "test", "-p loom-app --test ui_phase3c a_read_only_import"),
    ("Q3.scene.import-list", Q3, "U3", "Scene: the import list with claude and pi, same and different folders, resumable and read-only", "scene", "import-list"),
    ("Q3.scene.import-thread", Q3, "U3", "Scene: an imported thread with its imported transcript and Loom's first turn", "scene", "import-thread"),
    ("Q3.scene.import-readonly", Q3, "U3", "Scene: a read-only import with Continue as new thread", "scene", "import-readonly"),
    ("Q3.real.R20", Q3, "U3", "REAL: a real claude session made in a scratch repository is imported; a turn from Loom recalls its code word; the CLI's record for that id grew with Loom's message; no other session file appeared", "real", "r20"),
    ("Q3.real.R21", Q3, "U3", "REAL: the same for a real pi session (pi resumes by file)", "real", "r21"),
    ("Q3.windowed", Q3, "U3", "Windowed screenshot of the import list is in evidence/phase3/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase3/windowed/import-list.png"),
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
    ("Q4.pick-guard", Q4, "U4", "Integration with fan-out: an unchecked blocking todo refuses Pick as winner too (it is a merge), the compare card says so beforehand, the refusal names the todo, nothing is archived, and the same pick goes through after the check-off", "test", "-p loom-core --test hub_phase3 an_unchecked_blocking_todo_refuses_a_pick"),
    ("Q4.windowed", Q4, "U4", "Windowed screenshots of the prompt picker and of a merge refused by a blocking todo are in evidence/phase3/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase3/windowed/prompt-picker.png -a -s evidence/phase3/windowed/merge-refused.png"),
    # ---- Q4 prompt library + merge-blocking todos (U4): end ----
    ("Q5.icon-set", Q5, "U5", "Icon set: ten built-in icons (letter-mark in six colors, four dither tiles), unique ids with spoken names; an empty or unknown id resolves to the default letter-mark; the hub stores only known ids; the letter is the name's first letter or digit (accents folded, other scripts draw Loom's woven mark)", "test", "-p loom-core --lib icons"),
    ("Q5.icon-drawing", Q5, "U5", "Icons are drawn, not typed: every letter and digit has a distinct 5x7 dot matrix, every id has a look, the four dither tiles differ in structure and density at sidebar size (R5.19: was distinct Bayer patterns), the letter-marks keep their hues", "test", "-p loom-app --lib icons::"),
    ("Q5.icon-hub", Q5, "U5", "Hub: UpdateProject stores a chosen icon in project.json, refuses an unknown id (falls back to the default), leaves it alone on other edits, and the restarted hub reports it; nothing reaches the CLI", "test", "-p loom-core --test hub_phase3b a_project_icon_is_stored"),
    ("Q5.ui-icons", Q5, "U5", "UI: a new project shows the default letter-mark in its sidebar row and the Overview; the Settings picker offers every icon as a named radio; choosing a teal letter-mark, then a dither tile, shows in the sidebar and the Overview without changing the row height, and survives a relaunch", "test", "-p loom-app --test ui_phase3b the_icon_picker_sets_a_project_icon"),
    ("Q5.ui-test-notification", Q5, "U5", "UI: Send test notification posts one labelled test through the poster seam even with Loom in front; unbundled (the real path in this test binary) and unavailable it says so in words and posts nothing; a real park posts only when Loom is not in front, an ordinary turn does not", "test", "-p loom-app --test ui_phase3b send_test_notification_posts"),
    ("Q5.park-notice", Q5, "U5", "Hub: a thread parked on a usage limit notifies as thread_parked saying 'Parked on a usage limit' with when Loom resumes it, or that it is manual-resume only (no reset reported; auto-resume off), never as needs-input", "test", "-p loom-core --test hub_phase3b a_thread_parked_on_a_usage_limit"),
    ("Q5.notify-policy", Q5, "U5", "The per-project notification policy test still passes unchanged (default / every turn / off)", "test", "-p loom-app --lib notification_policy"),
    ("Q5.no-text-glyph-visuals", Q5, "U5", "Hard rule holds with the icons and the picker: no text glyphs as visuals (the letter-mark is a dot matrix drawn as geometry)", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("Q5.scene.settings-icon", Q5, "U5", "Scene: the icon picker in Settings > General with every built-in icon and one chosen", "scene", "settings-icon"),
    ("Q5.scene.sidebar-icons", Q5, "U5", "Scene: the sidebar with projects carrying different icons (the default included) beside the selected, working, waiting and unread row states", "scene", "sidebar-icons"),
    ("Q5.scene.settings-notify", Q5, "U5", "Scene: Settings with the Send test notification button and what it says when notifications are unavailable", "scene", "settings-notify"),
    ("Q5.windowed", Q5, "U5", "Windowed screenshot of the project icon picker is in evidence/phase3/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase3/windowed/icon-picker.png"),
    # ---- Q5 project icons + notification path (U5): end ----
    # ==== Phase 4: the design critique fixes (docs/design/PHASE4-polish.md). Each milestone's
    # checks go directly above its own "end" line. A windowed check only confirms the recorded
    # screenshot is in evidence/phase4/windowed (taking one needs a desktop session).
    ("R1.perm-one-card", R1, "V1", "One live permission card: with the thread open, perm:req-1:allow once, no cperm: key, the mirror line in the conversation, Allow once on screen once", "cmd", "python3 scripts/scene_assert.py permission count:perm:req-1:allow=1 'absent:cperm:*' 'absent:approval:*' has:mirror:req-1 'says:Allow once=1' 'text:mirror:req-1~Bash wants permission in Add Apple Pay button to cart: waiting on your answer in the thread'"),
    ("R1.perm-two-requests", R1, "V1", "Two open requests, one thread open: two mirror lines, one live card (the open thread's), no decision buttons for the other thread anywhere", "cmd", "python3 scripts/scene_assert.py permission-two has:mirror:req-1 has:mirror:req-2 count:perm:req-1:allow=1 'absent:perm:req-2:*' 'absent:cperm:*' 'says:Allow once=1' 'count:mirror:*=2'"),
    ("R1.perm-live-look", R1, "V1", "The live card differs in kind: the raised surface with its shadow and a solid warning rule on its leading edge; the mirror line is lighter (no fill, no shadow)", "cmd", "python3 scripts/scene_assert.py permission has:perm:req-1:rule \"expr:bool(el('item:4').get('shadows')) and not el('mirror:req-1').get('shadows')\" \"expr:rect('perm:req-1:rule')[0] - rect('item:4')[0] < 1.5 and rect('perm:req-1:rule')[3] > 0.9 * rect('item:4')[3]\""),
    ("R1.perm-mirror-tracks", R1, "V1", "UI: the mirror and the live card are one request: the mirror opens the thread, answering there closes both in the same update, a second request brings both back with its own id (fake CLI)", "test", "-p loom-app --test ui_phase4 the_mirror_and_the_live_card_track_one_request"),
    ("R1.pick-refusal-unit", R1, "V1", "One refusal prediction (Option<reason>): still working, merging, the hub's block, uncommitted changes, blocking todos (counted, plural), the checkout blocker; a stale mid-turn block yields to the live state", "test", "-p loom-core --lib fanout::tests::one_prediction"),
    ("R1.diff-summary-unit", R1, "V1", "The card's one-line diff summary: count, then the file with the most lines changed and its +a -b; the count alone without per-file numbers", "test", "-p loom-core --lib fanout::tests::the_diff_summary"),
    ("R1.compare-honest", R1, "V1", "Compare, 3 attempts: the uncommitted and the working attempt have Pick disabled with the cause directly above it; the clean one is enabled with no reason line; a diff summary per card", "cmd", "python3 scripts/scene_assert.py compare 'text:compare-card:t-0009:merge-note~Uncommitted changes: the merge would refuse' 'text:compare-card:t-0008:merge-note~Still working' absent:compare-card:t-0007:merge-note \"expr:not el('compare-card:t-0009:pick')['focusable'] and not el('compare-card:t-0008:pick')['focusable'] and el('compare-card:t-0007:pick')['focusable']\" 'inside:compare-card:t-0009:merge-note<compare-card:t-0009:actions' 'count:compare-card:*:diff-summary=3' 'text:compare-card:t-0007:diff-summary~4 files changed · mostly src/cart/cents.ts'"),
    ("R1.compare-shape", R1, "V1", "Compare cards size to their content: no card taller than 1.4x the extent of its children (tree assertion)", "cmd", "python3 scripts/scene_assert.py compare \"expr:all(r[3] <= 1.4 * (max(e['rect'][1] + e['rect'][3] for e in under(k) if e.get('key') != k and e['rect'][3] > 0) - r[1]) for k, r in [(x['key'], x['rect']) for x in keys('compare-card:t-000?')])\""),
    ("R1.compare-todos", R1, "V1", "Blocking todos refuse every pick and say so at the button ('2 blocking todos unchecked')", "cmd", "python3 scripts/scene_assert.py compare-todos 'text:compare-card:t-0007:merge-note~2 blocking todos unchecked' \"expr:not any(e['focusable'] for e in keys('compare-card:*:pick'))\""),
    ("R1.pick-follows-prediction", R1, "V1", "UI: an enabled Pick is only ever shown when the prediction is None, and the reason line exactly when it is not, as the candidate, the live state and the todos change", "test", "-p loom-app --test ui_phase4 an_enabled_pick_is_only_ever_shown"),
    ("R1.compare-sizes", R1, "V1", "UI: compare cards measured headless: height at most 1.4x their content, and each carries its diff summary", "test", "-p loom-app --test ui_phase4 compare_cards_size_to_their_content"),
    ("R1.strip-fit-unit", R1, "V1", "The strip's pure priority fit: order (waiting, parked, stall, working, coordinator, queued), the waiting segment never drops, the summary counts what dropped, the exact-fit edge, a lone segment squeezed", "test", "-p loom-app --lib strip::tests"),
    ("R1.strip-1280", R1, "V1", "Crowded strip at 1280: every segment and the summary lie inside strip-line; waiting on you is shown", "cmd", "python3 scripts/scene_assert.py strip-crowded 'inside:strip-chip:*<strip-line' 'inside:strip-waiting<strip-line' 'inside:strip-more<strip-line' has:strip-waiting"),
    ("R1.strip-900", R1, "V1", "Crowded strip at 900x600: '+N more' present, every shown segment inside strip-line, waiting on you kept", "cmd", "python3 scripts/scene_assert.py strip-crowded --size 900x600 'text:strip-more~more' 'inside:strip-waiting<strip-line' 'inside:strip-more<strip-line' \"expr:all(e['rect'][0] + e['rect'][2] <= rect('strip-line')[0] + rect('strip-line')[2] + 0.5 for e in keys('strip-chip:*'))\""),
    ("R1.strip-no-cut", R1, "V1", "UI: in the fitted strip no text is cut (text_cut) or reaches under the right-edge fade, at 1280 and 900; every segment is shown or counted", "test", "-p loom-app --test ui_phase4 the_fitted_strip_never_cuts"),
    ("R1.strip-field-blocks", R1, "V1", "At strip size the field draws coarse density blocks (a quarter of the cells, each at least two pitches): density reads, waiting is an even tone, same lit fraction as the dot field", "test", "-p loom-app --lib dither::tests::the_strip_blocks"),
    ("R1.no-text-glyph-visuals", R1, "V1", "Hard rule holds with the mirror line, the reason line and the strip summary", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("R1.scene.permission-two", R1, "V1", "Scene: two open requests, one live card and two mirror lines", "scene", "permission-two"),
    ("R1.scene.compare-todos", R1, "V1", "Scene: compare with every kind of refused pick", "scene", "compare-todos"),
    ("R1.scene.strip-crowded", R1, "V1", "Scene: the strip with seven segments at once", "scene", "strip-crowded"),
    ("R1.windowed.permission", R1, "V1", "Windowed screenshot of a pending permission with its buttons in exactly one place is in evidence/phase4/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase4/windowed/r1-permission-one-card.png"),
    ("R1.windowed.compare", R1, "V1", "Windowed screenshot of the 3-attempt compare with a refusal-predicted attempt disabled and its reason is in evidence/phase4/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase4/windowed/r1-compare.png"),
    ("R1.windowed.strip", R1, "V1", "Windowed screenshots of the crowded strip at standard width and at 900 px, dropped segments summarised and nothing cut, are in evidence/phase4/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase4/windowed/r1-strip-standard.png -a -s evidence/phase4/windowed/r1-strip-900.png"),
    # ---- R1 truth on the surface (V1): end ----
    ("R2.trunc-unit", R2, "V2", "The one truncation component: exactly three modes; display_path makes a path relative to the deepest root holding it (a named root prefixes its name), abbreviates home to ~ outside every root, rewrites paths inside tool details and leaves the rest", "test", "-p loom-app --lib trunc::tests"),
    ("R2.lint", R2, "V2", "Lint: no .truncate*(), .max_lines( or clip( in crates/loom-app/src outside trunc.rs (empty allowlist)", "cmd", "python3 scripts/check_truncation.py"),
    ("R2.middle-mode", R2, "V2", "UI: middle mode keeps head and tail (the header's 60-character branch, a deep tool path, a path outside the roots), the whole value as tooltip; the id and model never shrink", "test", "-p loom-app --test ui_phase4 middle_mode_keeps_the_head_and_the_tail"),
    ("R2.end-mode", R2, "V2", "UI: end mode cuts the long prompt description at the end with the whole text as tooltip; a preview that fits has no tooltip", "test", "-p loom-app --test ui_phase4 end_mode_has_the_full_text_in_its_tooltip"),
    ("R2.wrap-mode", R2, "V2", "UI: wrap mode: the 90-character title occupies two lines in the thread header; longer still it stays at two lines, cut, with the tooltip; a short title is one line", "test", "-p loom-app --test ui_phase4 wrap_mode_occupies_two_lines"),
    ("R2.chips", R2, "V2", "UI: context chips are at most their max width, cut the path in the middle with the whole path as tooltip, and keep the remove control whole and full size", "test", "-p loom-app --test ui_phase4 context_chips_cut_the_path"),
    ("R2.header-meta", R2, "V2", "Thread header meta: t-0001 · opus · <branch>, the repository dropped, the branch middle-cut with its tooltip, the title in the header whole on two lines", "cmd", "python3 scripts/scene_assert.py long-values 'text:thread-meta-id~t-0001' 'text:thread-meta-model~opus' 'text:thread-meta-place~loom/checkout-redesign/t-0001-fix-flaky-checkout-total-tests' help:thread-meta-place \"expr:not any('storefront' in t for t in texts('thread-meta*'))\" 'text:thread-title~Fix the flaky checkout total test that fails when a nightly CI run crosses midnight in UTC'"),
    ("R2.paths-thread", R2, "V2", "Tool rows: a path in the worktree reads relative to it, one outside reads from ~, no /Users/you path on screen", "cmd", "python3 scripts/scene_assert.py long-values 'text:item:9:detail~src/checkout/payments/providers/apple-pay' 'text:item:10:detail~~/Library/Application Support/' \"expr:not any('/Users/you' in (e.get('text') or '') for e in els if visible(e))\""),
    ("R2.paths-import", R2, "V2", "Import list: directories relative to the project root (~ outside it); an absolute path only in a folder-difference warning, middle-cut", "cmd", "python3 scripts/scene_assert.py import-list 'text:import-row:7f3c9a20-5b1e-4c62-9d0a-3e8f1b2c4d51:dir~storefront' 'text:import-row:019a7c33-2f10-7a4e-8b91-55c0d2e4f6a7:dir~docs' 'has:import-row:019a7c33-2f10-7a4e-8b91-55c0d2e4f6a7:abs' \"expr:all(e['key'].endswith(':abs') for e in els if '/Users/you' in (e.get('text') or '') and e.get('key'))\" \"expr:not any('/Users/you' in (e.get('text') or '') for e in els if not e.get('key'))\""),
    ("R2.chips-scene", R2, "V2", "New project dialog with long chips: every chip at most 420 pt wide, each remove control inside its chip", "cmd", "python3 scripts/scene_assert.py long-values-dialog 'inside:np-repo:0-remove<np-repo:0' 'inside:np-file:0-remove<np-file:0' 'inside:np-file:1-remove<np-file:1' \"expr:all(r['rect'][2] <= 420.5 for r in keys('np-*:?') if r['key'].count(':') == 1)\" 'text:np-file:0:path~docs/architecture/decisions/' 'text:np-file:1:path~~/Library/Mobile Documents/'"),
    ("R2.system-line-900", R2, "V2", "At 900x600 with a thread open, the conversation's system line ('Saved to memory: ...') wraps inside the column (failed before R2)", "cmd", "python3 scripts/scene_assert.py thread-open --size 900x600 --name r2-system-line-900x600 \"expr:all(e['rect'][0]+e['rect'][2] <= rect('conv-list')[0]+rect('conv-list')[2]+0.5 for e in under('entry:7'))\""),
    ("R2.toolbar-title", R2, "V2", "At 900x600 the toolbar's project title is cut with the whole name as tooltip (R6: the scene's project has a long name, since the coordinator pane now keeps 316 pt at 900 and the short name fits)", "cmd", "python3 scripts/scene_assert.py long-values --size 900x600 --name long-values-900x600 help:title \"expr:el('title')['help'] == 'Northwind checkout redesign for the spring release'\""),
    ("R2.group-header", R2, "V2", "Overview group headers: the count is its own element, the header reads as words ('Waiting on you, 1 thread')", "cmd", "python3 scripts/scene_assert.py overview-groups 'text:group:waiting_on_you:label~Waiting on you' 'text:group:waiting_on_you:count~1' \"expr:el('group:waiting_on_you')['label'] == 'Waiting on you, 1 thread'\""),
    ("R2.counts-unit", R2, "V2", "One counting helper: plural, irregular plural and counted phrases read right at 0, 1, 2, 100 and past 999", "test", "-p loom-core --lib words::tests"),
    ("R2.counts-strip", R2, "V2", "Strip counts at 0, 1, 2 and 100: waiting on you, the coordinator's 'waiting on n threads', queued messages", "test", "-p loom-app --lib strip::tests::counted_phrases_at_0_1_2_and_100"),
    ("R2.strip-whole-titles", R2, "V2", "The strip model passes thread titles whole (no character clipping); the view cuts them to the room there is", "test", "-p loom-app --lib strip::tests::titles_are_never_clipped_by_character_count"),
    ("R2.counts-ui", R2, "V2", "UI: generated counts 0, 1, 2 and 100 rendered: group headers (label, count element, words), the strip's waiting and coordinator counts, the checkpoint files-changed pill", "test", "-p loom-app --test ui_phase4 counted_phrases_read_right_at_0_1_2_and_100"),
    ("R2.no-text-glyph-visuals", R2, "V2", "Hard rule holds with the truncation component and the meta separators", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("R2.scene.long-values", R2, "V2", "Scene: long values on every surface that cuts text (each truncation mode)", "scene", "long-values"),
    ("R2.scene.long-values-dialog", R2, "V2", "Scene: the New project dialog with long context chips", "scene", "long-values-dialog"),
    # ---- R2 text integrity (V2): end ----
    ("R3.thinking-once", R3, "V3", "Thinking state: 'Coordinator is thinking' is on screen exactly once (the strip); no conversation live row before text streams; the only dither field outside a thread panel is strip-field (the open thread's own status field stays)", "cmd", "python3 scripts/scene_assert.py say-once 'says:Coordinator is thinking=1' has:strip-field absent:conv-stream \"expr:[e['path'] for e in keys('dither-field') if '/thread/' not in e['path']] == []\" \"expr:len(keys('dither-field')) >= 1\""),
    ("R3.strip-thinking", R3, "V3", "The phase 2 thinking scene says it once too: the sentence only in the strip, no conversation live row (P1.scene.strip-thinking's key list re-pointed from conv-stream)", "cmd", "python3 scripts/scene_assert.py strip-thinking --name r3-strip-thinking 'says:Coordinator is thinking=1' 'text:strip-coordinator~Coordinator is thinking' absent:conv-stream"),
    ("R3.sidebar-goal", R3, "V3", "Sidebar: a busy project's row shows its goal, never activity text or a busy mark; a project without a goal shows its open-thread count; Paused is a word beside the name with the goal kept; every project row has the same height", "cmd", "python3 scripts/scene_assert.py say-once 'text:project:checkout-redesign:goal~Ship the new checkout flow' 'text:project:billing-audit:goal~1 open thread' 'text:project:design-system:paused~Paused' 'text:project:design-system:goal~Tokens, type scale' \"expr:not any(w in t for t in texts('project:*:goal') for w in ['thinking', 'working', 'Paused'])\" \"expr:len({round(e['rect'][3], 1) for e in keys('project:*') if e['key'].count(':') == 1}) == 1\" \"expr:not any('status-mark' in e['path'] for e in under('project:checkout-redesign'))\""),
    ("R3.ui-once", R3, "V3", "UI: through a real run (fake CLI) the thinking sentence is on screen once, with no conversation live row and no second dither field, and the sidebar row keeps its line; the thread card that lands shows title, id and what was asked with no state or branch, the rail row carries the live state, one press opens the thread", "test", "-p loom-app --test ui_phase4 the_thinking_sentence_is_said_once_and_the_card_is_a_dispatch_record"),
    ("R3.ui-sidebar-wrap", R3, "V3", "UI: the sidebar goal wraps to two lines, cut past them with the whole goal as tooltip (none when it fits); rows of one height; the row is a list item with the name and goal as its name and Paused in its description; a press selects the project", "test", "-p loom-app --test ui_phase4 the_sidebar_goal_wraps_to_two_lines_in_rows_of_one_height"),
    ("R3.dispatch-card", R3, "V3", "Conversation thread cards are dispatch records: thread-card:t-0002 shows no state label while thread:t-0002 in the rail carries Working; the card shows its id and what was asked", "cmd", "python3 scripts/scene_assert.py dispatch-records \"expr:not any(w in t for t in texts('thread-card:t-0002') for w in ['Working', 'Ready for review', 'Waiting on you', 'Queued', 'Idle', 'Resolved', 'Landing', 'Parked', 'Merging', 'Done'])\" \"expr:el('thread:t-0002')['label'].endswith('Working')\" 'text:thread-card:t-0002:id~t-0002' 'text:thread-card:t-0002:asked~Add the Apple Pay button' \"expr:not any('loom/' in t for t in texts('thread-card:*'))\""),
    ("R3.fanout-record", R3, "V3", "The conversation's fan-out card is the record plus Compare: no per-attempt live counts or dots (the rail has them)", "cmd", "python3 scripts/scene_assert.py dispatch-records 'text:fanout-card:f-001:record~3 attempts from main at 9f3c2e1' has:fanout-card:f-001:compare \"expr:not any('finished' in t or 'working' in t for t in texts('fanout-card:f-001'))\""),
    ("R3.handoff-card", R3, "V3", "The handoff card is titled 'Handoff packet' with the subline 'From claude to pi · written by pi (haiku), one call, no tools' (the thread's name is not repeated on the card)", "cmd", "python3 scripts/scene_assert.py handoff-packet --name r3-handoff-packet \"expr:texts('handoff:8:title') == ['Handoff packet']\" 'text:handoff:8:subline~From claude to pi · written by pi (haiku), one call, no tools'"),
    ("R3.handoff-continued", R3, "V3", "The 'Continued as a new thread' variant keeps its own wording in the same two-line shape", "cmd", "python3 scripts/scene_assert.py handoff-continued \"expr:texts('handoff:8:title') == ['Continued as a new thread']\" 'text:handoff:8:subline~From claude to pi, as t-0007 · written by pi (haiku), one call, no tools'"),
    ("R3.handoff-unit", R3, "V3", "The handoff event's author sentence reads back (written, assembled from the record, unrecognised), and the card's two lines are assembled from the event's fields, honest about a summary assembled from the record", "test", "-p loom-core --lib handoff::tests::the_author_sentence_reads_back"),
    ("R3.no-text-glyph-visuals", R3, "V3", "Hard rule holds with the rebuilt project row and cards", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("R3.lint", R3, "V3", "Truncation lint holds: the sidebar goal is cut by the one component", "cmd", "python3 scripts/check_truncation.py"),
    ("R3.scene.say-once", R3, "V3", "Scene: the coordinator thinking said once (the strip), with a thread working in its panel and the sidebar's goals", "scene", "say-once"),
    ("R3.scene.dispatch-records", R3, "V3", "Scene: thread cards and a fan-out card as dispatch records beside the rail", "scene", "dispatch-records"),
    ("R3.scene.handoff-continued", R3, "V3", "Scene: the handoff card's 'Continued as a new thread' variant", "scene", "handoff-continued"),
    ("R3.scene.handoff-card", R3, "V3", "Scene: the handoff card with its packet closed: 'Handoff packet' over 'From claude to pi · written by …', the thread's name nowhere on the card", "scene", "handoff-card"),
    ("R3.handoff-card-shown", R3, "V3", "The handoff card in view: its title says 'Handoff packet', its subline 'From claude to pi', and the thread's name appears once in the thread panel (its header)", "cmd", "python3 scripts/scene_assert.py handoff-card 'text:handoff:8:title~Handoff packet' 'text:handoff:8:subline~From claude to pi' \"expr:len([t for t in texts('thread') if 'Fix flaky checkout total test' in t]) == 1\""),
    ("R3.windowed.thinking", R3, "V3", "Windowed screenshot of the thinking state with the sentence in exactly one place is in evidence/phase4/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase4/windowed/r3-thinking-one-place.png"),
    ("R3.windowed.records", R3, "V3", "Windowed screenshots of the dispatch-record cards beside the rail and of the handoff packet card are in evidence/phase4/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase4/windowed/r3-dispatch-records.png -a -s evidence/phase4/windowed/r3-handoff-packet.png"),
    # ---- R3 say it once (V3): end ----
    ("R4.send-unit", R4, "V4", "Every state of both composers: the send control's label is the mode Enter sends (Send idle, Queue mid-turn for the coordinator, Steer mid-turn for a thread, Queue for a provider that cannot steer), the tooltip says what Enter and the modifiers do, a refusing state keeps its label and gives the reason", "test", "-p loom-app --lib compose::tests"),
    ("R4.composers-idle", R4, "V4", "Both composers idle: 'Send' on each send control, its tooltip the Enter rule, no hint paragraph, no inline 'Goes straight to this thread', no Stop", "cmd", "python3 scripts/scene_assert.py composer-idle 'text:composer-send~Send' 'text:thread-composer-send~Send' \"expr:el('composer-send')['help'] == 'Enter sends · Shift+Enter adds a line'\" \"expr:el('thread-composer-send')['help'] == 'Enter sends to this thread · Shift+Enter adds a line'\" absent:composer-hint absent:thread-composer-hint absent:composer-stop 'says:Goes straight to this thread=0' 'says:Enter sends=0'"),
    ("R4.composers-midturn", R4, "V4", "Both composers mid-turn: 'Queue' with Stop beside it (both visible, Stop with its tooltip), 'Steer' on the thread, tooltips naming Cmd+Enter and Option+Enter, no hint paragraph", "cmd", "python3 scripts/scene_assert.py composer-midturn 'text:composer-send~Queue' 'text:thread-composer-send~Steer' has:composer-stop help:composer-stop \"expr:el('composer-send')['help'].startswith('Enter queues this behind the coordinator') and 'Cmd+Enter stops the turn and sends' in el('composer-send')['help']\" \"expr:el('thread-composer-send')['help'] == 'Enter steers the running turn · Cmd+Enter stops it and sends · Option+Enter queues for after'\" \"expr:rect('composer-stop')[0] + rect('composer-stop')[2] <= rect('composer-send')[0] + 0.5\" absent:composer-hint absent:thread-composer-hint"),
    ("R4.composer-fits-900", R4, "V4", "At 900x600, idle and mid-turn (Stop, Queue and Fan out in the row), nothing in either composer leaves its composer (failed before R4: the last control crossed the border)", "cmd", "python3 scripts/scene_assert.py composer-midturn --size 900x600 --name composer-midturn-900x600 has:composer-stop \"expr:[(c, e.get('key')) for c in ('composer', 'thread-composer') for e in under(c) if e['rect'][2] > 0 and (e['rect'][0] < rect(c)[0] - 0.5 or e['rect'][0] + e['rect'][2] > rect(c)[0] + rect(c)[2] + 0.5 or e['rect'][1] < rect(c)[1] - 0.5 or e['rect'][1] + e['rect'][3] > rect(c)[1] + rect(c)[3] + 0.5)] == []\" && python3 scripts/scene_assert.py composer-idle --size 900x600 --name composer-idle-900x600 \"expr:[(c, e.get('key')) for c in ('composer', 'thread-composer') for e in under(c) if e['rect'][2] > 0 and (e['rect'][0] < rect(c)[0] - 0.5 or e['rect'][0] + e['rect'][2] > rect(c)[0] + rect(c)[2] + 0.5 or e['rect'][1] < rect(c)[1] - 0.5 or e['rect'][1] + e['rect'][3] > rect(c)[1] + rect(c)[3] + 0.5)] == []\""),
    ("R4.readonly-card", R4, "V4", "A read-only import says why inside its composer card (no hint line under it, no send control)", "cmd", "python3 scripts/scene_assert.py import-readonly --name r4-import-readonly 'inside:thread-composer-readonly<thread-composer' 'text:thread-composer-readonly~cannot be resumed here' absent:thread-composer-hint absent:thread-composer-send"),
    ("R4.ui-send", R4, "V4", "UI: through a run (fake CLI) the coordinator's control says Send, then Queue mid-turn with Stop beside it; pressing it queues; Stop ends the turn and Send returns; the thread's says Steer while its turn runs and Send after; no hint paragraph anywhere", "test", "-p loom-app --test ui_phase4 the_send_control_carries_the_enter_rule"),
    ("R4.checkpoints-four", R4, "V4", "Checkpoints tab with Start and four checkpoints: exactly four Revert controls, none on the Start row, no three-button rows; the stopped revert is one sentence plus Details", "cmd", "python3 scripts/scene_assert.py thread-checkpoints --name r4-thread-checkpoints 'count:checkpoint:*:revert=4' absent:checkpoint:1:revert 'absent:checkpoint:*:files' 'absent:checkpoint:*:both' 'text:checkpoints-blocked~Files changed outside this thread since its last turn. Commit or move them, then revert.' has:checkpoints-blocked-details absent:checkpoints-blocked-more 'says:Nothing was reverted=0'"),
    ("R4.checkpoints-menu", R4, "V4", "The open Revert menu: Revert files, Revert chat, Revert both under its trigger (right edges aligned), Revert both as its own label (its warning colour is asserted in R4.ui-revert-menu: the tree JSON carries no colours)", "cmd", "python3 scripts/scene_assert.py checkpoints-menu has:checkpoint:3:files has:checkpoint:3:chat has:checkpoint:3:both 'text:checkpoint:3:both:label~Revert both' \"expr:rect('checkpoint-menu:3-menu')[1] >= rect('checkpoint:3:revert')[1] + rect('checkpoint:3:revert')[3] - 0.5\" \"expr:abs(rect('checkpoint-menu:3-menu')[0] + rect('checkpoint-menu:3-menu')[2] - rect('checkpoint:3:revert')[0] - rect('checkpoint:3:revert')[2]) < 1.0\""),
    ("R4.checkpoints-details", R4, "V4", "Details opens the hub's full explanation (Nothing was reverted, the file names) under the one sentence", "cmd", "python3 scripts/scene_assert.py checkpoints-details 'text:checkpoints-blocked-more~Nothing was reverted' 'text:checkpoints-blocked-more~src/cart/total.ts'"),
    ("R4.ui-revert-menu", R4, "V4", "UI: four Revert controls and none on Start; the menu enters with the house motion (faded and scaled just after the press), sits under its trigger with right edges aligned, Revert both in the warning colour; while the thread works every option is disabled with its reason and does nothing", "test", "-p loom-app --test ui_phase4 the_revert_menu_opens_from_its_trigger"),
    ("R4.blocked-unit", R4, "V4", "The hub's stopped revert carries the files changed outside the thread (so the banner can be one sentence with the names behind Details); other refusals carry none", "test", "-p loom-core --test hub_phase2 a_files_revert_stops"),
    ("R4.tooltip-lint", R4, "V4", "Lint: no bare IconButton::new( in crates/loom-app/src outside theme::icon_button, which sets the label and the tooltip", "cmd", "python3 scripts/check_tooltips.py"),
    ("R4.tooltips-main", R4, "V4", "Main screen: every icon-only control has a tooltip (toolbar settings and Overview toggle, sidebar toggle, library button, strip field)", "cmd", "python3 scripts/scene_assert.py conversation --name r4-conversation help:settings-open help:overview-toggle help:composer-library help:sidebar-toggle help:strip-field"),
    ("R4.tooltips-thread", R4, "V4", "Thread panel and composers: back, thread actions, library, Stop and the queued messages' remove controls have tooltips", "cmd", "python3 scripts/scene_assert.py thread-open --name r4-thread-open help:thread-back help:thread-menu help:thread-composer-library && python3 scripts/scene_assert.py composer-queue --name r4-composer-queue 'help:cqueue:*:remove' 'help:tqueue:*:remove' help:composer-stop"),
    ("R4.tooltips-cards", R4, "V4", "Cards and lists: suggestion Start, prompt edit and delete (picker and Settings), library open / reveal / remove, schedule delete, comment delete, todo delete, chip remove, icon tiles and the sidebar's dots all have tooltips", "cmd", "python3 scripts/scene_assert.py suggestions --name r4-suggestions 'has:suggest:*:start:*' 'help:suggest:*:start:*' && python3 scripts/scene_assert.py prompt-picker --name r4-prompt-picker 'help:picker-edit:*' 'help:picker-delete:*' && python3 scripts/scene_assert.py settings-prompts --name r4-settings-prompts 'has:settings-prompt-edit:*' 'help:settings-prompt-edit:*' 'help:settings-prompt-delete:*' && python3 scripts/scene_assert.py context --name r4-context 'has:context-open:*' 'help:context-open:*' 'help:context-reveal:*' 'help:context-remove:*' && python3 scripts/scene_assert.py scheduled --name r4-scheduled 'has:sched-delete:*' 'help:sched-delete:*' && python3 scripts/scene_assert.py review-comments --name r4-review-comments 'has:comment:*:delete' 'help:comment:*:delete' && python3 scripts/scene_assert.py context-todos --name r4-context-todos 'has:todo:*:delete' 'help:todo:*:delete' && python3 scripts/scene_assert.py long-values-dialog --name r4-long-values-dialog has:np-repo:0-remove 'help:np-*-remove' && python3 scripts/scene_assert.py settings-icon --name r4-settings-icon has:settings-icon:tile-weave 'help:settings-icon:*' && python3 scripts/scene_assert.py say-once --name r4-say-once has:status help:status"),
    ("R4.ui-tooltip-timing", R4, "V4", "UI: the house tooltip waits a short delay before showing an icon's label, then shows the next icon's label along the toolbar at once", "test", "-p loom-app --test ui_phase4 icon_only_controls_show_their_label"),
    ("R4.picker-anchored", R4, "V4", "The picker opened by each composer's library button: its bottom edge meets the composer's top edge (within the gap) and it shares the composer's horizontal extent, at 1280 and at 900x600 (it spilled over the neighbouring pane at 460 pt before R4)", "cmd", "for sc in 'picker-composer composer' 'picker-thread-composer thread-composer'; do set -- $sc; for sz in 1280x800 900x600; do python3 scripts/scene_assert.py $1 --size $sz --name $1-$sz \"expr:abs(rect('picker')[1] + rect('picker')[3] + 6.0 - rect('$2')[1]) < 1.0 and abs(rect('picker')[0] - rect('$2')[0]) < 1.0 and abs(rect('picker')[2] - rect('$2')[2]) < 1.0\" || exit 1; done; done"),
    ("R4.ui-picker", R4, "V4", "UI: the picker opened by the button is attached to its composer's top edge at its width and enters with the appear motion, for both composers at 900 and 1280; opened by Cmd+P it is in the same place with no entrance", "test", "-p loom-app --test ui_phase4 the_picker_is_attached_to_the_composer"),
    ("R4.materialize", R4, "V4", "MATERIALIZE is 0.5 s with its ease unchanged; the motion token test covers it and the tooltip timing", "test", "-p loom-app --lib theme::tests"),
    ("R4.no-text-glyph-visuals", R4, "V4", "Hard rule holds with the labelled send controls, the Revert menu and the tooltips", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("R4.lint", R4, "V4", "Truncation lint holds: the composer's model line and the stopped revert's file names are cut by the one component", "cmd", "python3 scripts/check_truncation.py"),
    ("R4.scene.composer-idle", R4, "V4", "Scene: both composers idle, each send control labelled Send", "scene", "composer-idle"),
    ("R4.scene.composer-midturn", R4, "V4", "Scene: both composers mid-turn: Stop beside Queue, Steer on the thread", "scene", "composer-midturn"),
    ("R4.scene.checkpoints-menu", R4, "V4", "Scene: the checkpoints tab with one Revert menu open", "scene", "checkpoints-menu"),
    ("R4.scene.checkpoints-details", R4, "V4", "Scene: a stopped revert with its Details open", "scene", "checkpoints-details"),
    ("R4.scene.picker-composer", R4, "V4", "Scene: the picker attached to the coordinator composer", "scene", "picker-composer"),
    ("R4.scene.picker-thread-composer", R4, "V4", "Scene: the picker attached to the thread composer", "scene", "picker-thread-composer"),
    ("R4.windowed.composers", R4, "V4", "Windowed screenshots of both composers idle and mid-turn (labels on the send controls, no hint paragraph) are in evidence/phase4/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase4/windowed/r4-composers-idle.png -a -s evidence/phase4/windowed/r4-composers-midturn.png"),
    ("R4.windowed.checkpoints", R4, "V4", "Windowed screenshots of the checkpoints tab (one Revert per checkpoint) and of its open menu are in evidence/phase4/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase4/windowed/r4-checkpoints.png -a -s evidence/phase4/windowed/r4-checkpoints-menu.png"),
    ("R4.windowed.tooltip", R4, "V4", "Windowed screenshot showing a tooltip on an icon-only control, and one of the picker attached to its composer, are in evidence/phase4/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase4/windowed/r4-tooltip.png -a -s evidence/phase4/windowed/r4-prompt-picker.png"),
    # ---- R4 interaction rules (V4): end ----
    ("R5.display-unit", R5, "V5", "One mapping from the engine's states to seven display states (Waiting on you, Ready for review, Parked on limit, Working, Queued, Merging, Done): a limit park (auto or manual) is Parked, Landing is Merging, Idle and Resolved are Done; seven labels and group keys, none of them Landing / Idle / Resolved; ThreadMeta::display_state reads the park", "test", "-p loom-core --lib model::tests"),
    ("R5.prompt-states", R5, "V5", "The coordinator's thread table names states as the user sees them (Done, Merging, Queued, Parked on limit (reason), Ready for review), never landing / idle / (queued); the system prompt says neither Landing nor Idle; set_thread_state keeps its identifiers so an old-vocabulary reply still works", "test", "-p loom-core --lib the_thread_table_names_states"),
    ("R5.state-names-lint", R5, "V5", "Lint: no string literal in crates/loom-app/src or in the coordinator prompt contains Landing or Idle as a state name (the one allowed match is set_thread_state's quoted identifier list)", "cmd", "python3 scripts/check_state_names.py"),
    ("R5.overview-states", R5, "V5", "Overview rail with all seven display states: groups in the table's order, the manual park in its own group (not Waiting on you), idle and resolved both under Done, Merging for the landing thread, no Landing / Idle / Resolved on screen, at most four dot colours by construction (theme::state_color)", "cmd", "python3 scripts/scene_assert.py overview-states --size 1280x1100 \"expr:[e['key'] for e in keys('group:*') if e['key'].count(':') == 1] == ['group:waiting_on_you', 'group:ready_for_review', 'group:parked_on_limit', 'group:working', 'group:queued', 'group:merging', 'group:done']\" 'inside:thread:t-0008<group:parked_on_limit' 'inside:thread:t-0007<group:merging' 'inside:thread:t-0005<group:done' 'inside:thread:t-0006<group:done' says:Landing=0 says:Idle=0 says:Resolved=0 'text:group:done:label~Done'"),
    ("R5.ui-overview-groups", R5, "V5", "UI: the rail groups by display state in order with their labels; the parked thread is outside Waiting on you; what counts as waiting on you (the strip) is unchanged", "test", "-p loom-app --test ui_phase4 the_overview_groups_by_the_seven_display_states"),
    ("R5.settings-general", R5, "V5", "Settings General: no Save or Discard control anywhere, the copy in the user's terms (the coordinator Provider says what the choice means: whose plan it uses; nothing about structured replies or JSON blocks)", "cmd", "python3 scripts/scene_assert.py settings-general --name r5-settings-general \"expr:not any(('save' in e['key'] or 'discard' in e['key']) for e in keys('settings*'))\" 'says:counts against that CLI=1' says:JSON=0 'says:structured reply=0' 'says:Changes are saved as you make them=1'"),
    ("R5.ui-settings", R5, "V5", "UI: edit the name, leave the field: the hub stores it and Saved shows beside it, then goes; Escape restores the saved value and stays on the page; Enter commits; a switch applies at once with Saved; leaving the page commits a half-typed goal; with nothing to restore Escape still leaves", "test", "-p loom-app --test ui_phase4 settings_save_on_blur_enter_and_leaving"),
    ("R5.tiles-pairwise", R5, "V5", "The four dither tiles rendered at the sidebar's 16 pt to coverage grids: every pair differs by at least 0.12 mean coverage per pixel at 2x and 0.06 at a 4x4 glance; the diagonal is sparse, the gradient dense, the ring hollow", "test", "-p loom-app --lib icons::tests::the_dither_tiles_differ"),
    ("R5.letter-colours", R5, "V5", "The letter-marks keep their hues with chroma pulled toward the accent family (at most three quarters of before and six tenths of the accent's)", "test", "-p loom-app --lib icons::tests::the_letter_marks_keep"),
    ("R5.sidebar-icons", R5, "V5", "Every built-in icon in the sidebar at its own 16 pt, light and dark", "cmd", "python3 scripts/scene_assert.py sidebar-icons-all --size 1280x1100 'count:project-icon:*=10' \"expr:all(abs(e['rect'][2] - 16) < 0.5 and abs(e['rect'][3] - 16) < 0.5 for e in keys('project-icon:*'))\" 'expr:all(r[1] + r[3] <= vh for r in (e[\"rect\"] for e in keys(\"project-icon:*\")))'"),
    ("R5.light-theme", R5, "V5", "Measured: in light, base / muted / faint text contrast on the page and on a card, the page-sidebar, page-card and card-raised lightness steps and a card border against the page are each at least dark's (light pass only; dark untouched)", "test", "-p loom-app --lib theme::tests::the_light_theme_keeps"),
    ("R5.banner", R5, "V5", "Merge-refused banner spans the content width; every todo row has the same two lines (file:line and thread, or 'no file reference' in the same slot); every checkbox is at least the kit's 24 pt control size", "cmd", "python3 scripts/scene_assert.py review-blocked --name r5-review-blocked \"expr:rect('review-todo-blockers')[2] >= rect('review')[2] - 48\" \"expr:all(rect(e['key'])[2] >= 24 and rect(e['key'])[3] >= 24 for e in keys('review-todo:*:done'))\" 'count:review-todo:*:ref=2' 'text:review-todo:2:ref~no file reference' 'text:review-todo:1:ref~t-0001'"),
    ("R5.no-text-glyph-visuals", R5, "V5", "Hard rule holds with the redesigned tiles and the Saved marks", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("R5.lint", R5, "V5", "Truncation lint holds with the banner's reference slot and the Settings fields", "cmd", "python3 scripts/check_truncation.py"),
    ("R5.scene.overview-states", R5, "V5", "Scene: the Overview rail with all seven display states", "scene", "overview-states"),
    ("R5.scene.sidebar-icons-all", R5, "V5", "Scene: every built-in icon in the sidebar", "scene", "sidebar-icons-all"),
    ("R5.banner-says-once", R5, "V5", "The merge-refused banner gives the count and what to do; each blocking todo is named once, by its row", "cmd", "python3 scripts/scene_assert.py review-blocked --name r5-review-blocked 'says:Do the whole sum in integer cents=1' 'text:review-todo-refusal~2 blocking todos are unchecked. Check them off'"),
    # ---- R5 language, settings, icons, light (V5): end ----
    ("R6.rail-unit", R6, "V6", "Pane widths at a window width: at 1280 every pane keeps its width (rail 440); the coordinator yields first to its minimum (316), then the rail to its minimum (384), then the sidebar; the empty-project rule (hide once per entry, restore what it hid, a first thread opens the rail unless it was closed by hand, the saved layout keeps the user's open rail)", "test", "-p loom-app --lib rail::"),
    ("R6.prose-unit", R6, "V6", "Inline code wraps whole: every break opportunity inside a code span is closed (word joiners, no-break spaces), prose and fenced code are untouched, copying gives back exactly what was written", "test", "-p loom-app --lib prose::"),
    ("R6.chars-per-line", R6, "V6", "UI: in thread-open at 1280x800 every full line of a known paragraph of thread prose holds at least 45 characters (the panel opens at 440 pt); narrowed by hand to its minimum it still averages 44 or more", "test", "-p loom-app --test ui_phase4 the_thread_panel_holds_about_45_characters_per_line"),
    ("R6.yield-order", R6, "V6", "UI: at 1000x700 the coordinator pane is at its minimum and the thread panel has given only the rest; at 900x560 the panel is at its minimum, the coordinator at its own and the sidebar has given the remainder", "test", "-p loom-app --test ui_phase4 the_coordinator_yields_before_the_thread_panel"),
    ("R6.code-whole", R6, "V6", "UI: in code-wrap the inline code span that falls at a line end is one fragment, one line tall, starting a line (it moved down whole)", "test", "-p loom-app --test ui_phase4 inline_code_moves_to_the_next_line_whole"),
    ("R6.code-whole-scene", R6, "V6", "code-wrap at 1280x800: the code span is one mark, one line tall, inside the thread panel", "cmd", "python3 scripts/scene_assert.py code-wrap 'count:item:2:code:0=1' \"expr:rect('item:2:code:0')[3] < 30\" 'inside:item:2:code:0<inspector-pane'"),
    ("R6.no-overflow-900", R6, "V6", "UI: at 900x560 (the app's minimum) no element crosses its container horizontally in fifteen main scenes (conversation, thread open, Overview, permission, composers mid-turn, Context, Scheduled, long values, code-wrap, both empty-rail scenes, Compare, Review, Settings, the crowded strip); the composer's action row fits", "test", "-p loom-app --test ui_phase4 nothing_overflows_its_container_at_the_minimum_window"),
    ("R6.composer-900", R6, "V6", "thread-open at 900x560: the coordinator composer's actions lie inside the composer (failed before R6) and the thread panel is at its 384 pt minimum", "cmd", "python3 scripts/scene_assert.py thread-open --size 900x560 --name r6-thread-open-900x560 'inside:composer-send<composer' 'inside:composer-actions<composer' 'inside:thread-composer-send<thread-composer' \"expr:abs(rect('inspector-pane')[2] - 384) < 0.5\""),
    ("R6.rail-empty", R6, "V6", "rail-empty: a fresh project with no threads has the rail hidden and the conversation using the width; the toggle is there", "cmd", "python3 scripts/scene_assert.py rail-empty \"expr:rect('inspector-pane')[2] < 1\" \"expr:rect('main-pane')[2] >= vw - 248 - 8.5\" has:overview-toggle"),
    ("R6.rail-empty-opened", R6, "V6", "rail-empty-opened: opened by hand, the rail shows the empty Threads tab with Context and Scheduled beside it", "cmd", "python3 scripts/scene_assert.py rail-empty-opened \"expr:rect('inspector-pane')[2] >= 384\" 'text:overview-tabs~Context' 'text:overview-tabs~Scheduled' has:overview-empty"),
    ("R6.ui-rail", R6, "V6", "UI: a fresh project opens with the rail hidden and the width given to the conversation; the toggle still opens it; untouched, the first thread opens it by itself; closed by hand in the session, it stays closed (fake CLI)", "test", "-p loom-app --test ui_phase4 a_fresh_project_opens_with_the_rail_hidden"),
    ("R6.chrome", R6, "V6", "UI: Compare, Review and Settings keep the main screen's titlebar row (no key in it the main screen lacks; the project's name in the middle; no Back); Back and the surface's title share the content header below it; Escape goes back from each", "test", "-p loom-app --test ui_phase4 full_window_surfaces_keep_the_main_titlebar_row"),
    ("R6.chrome-scenes", R6, "V6", "compare, review and settings-general: Back is below the titlebar inset, inside the page header with the title, and the toolbar's title is the project's name", "cmd", "python3 scripts/scene_assert.py compare --name r6-compare \"expr:rect('compare-back')[1] >= 56\" 'inside:compare-back<page-header' 'inside:page-title<page-header' 'text:title~Checkout redesign' && python3 scripts/scene_assert.py review --name r6-review \"expr:rect('review-back')[1] >= 56\" 'inside:review-back<page-header' 'inside:page-title<page-header' 'text:title~Checkout redesign' && python3 scripts/scene_assert.py settings-general --name r6-settings-general \"expr:rect('settings-back')[1] >= 56\" 'inside:settings-back<page-header' 'inside:page-title<page-header' 'text:title~Checkout redesign'"),
    ("R6.no-text-glyph-visuals", R6, "V6", "Hard rule holds with the page header and the code chips", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
    ("R6.lint", R6, "V6", "Truncation lint holds with the page header's title", "cmd", "python3 scripts/check_truncation.py"),
    ("R6.tooltips", R6, "V6", "Tooltip lint holds", "cmd", "python3 scripts/check_tooltips.py"),
    ("R6.scene.rail-empty", R6, "V6", "Scene: a fresh project, rail hidden", "scene", "rail-empty"),
    ("R6.scene.rail-empty-opened", R6, "V6", "Scene: a fresh project, rail opened by hand", "scene", "rail-empty-opened"),
    ("R6.scene.code-wrap", R6, "V6", "Scene: inline code at a line end in the thread panel", "scene", "code-wrap"),
    ("R6.windowed.fresh-project", R6, "V6", "Windowed screenshot of a fresh project using the width the hidden rail gives back is in evidence/phase4/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase4/windowed/r6-fresh-project.png"),
    ("R6.windowed.panel-chrome", R6, "V6", "Windowed screenshots of the wider thread panel (standard and 900 px) and of Compare and Settings with Back in the content header are in evidence/phase4/windowed (recorded; not re-run here)", "cmd", "test -s evidence/phase4/windowed/r6-thread-panel.png -a -s evidence/phase4/windowed/r6-thread-panel-900.png -a -s evidence/phase4/windowed/r6-compare-chrome.png -a -s evidence/phase4/windowed/r6-settings-chrome.png"),
    # ---- R6 space and navigation (V6): end ----
]

# Keys each scene must contain (flat, stable; see docs/keys.md).
SCENE_KEYS = {
    "empty": ["sidebar-new", "empty-new", "sidebar-providers"],
    "new-project": ["np-name", "np-goal", "np-create", "np-add-repo", "np-disclosure"],
    "conversation": ["composer-input", "composer-send", "conv-list", "entry:1", "entry:2", "thread-card:t-0001", "sidebar-new", "project:checkout-redesign", "overview-toggle"],
    "suggestions": ["suggest:3:start:1", "suggest:3:start-all", "proposal:4:apply", "proposal:4:dismiss"],
    "overview-groups": ["limits", "limits-5h", "limits-7d", "overview-tabs", "group:ready_for_review", "group:waiting_on_you", "group:working", "group:queued", "group:merging", "group:done", "thread:t-0001"],
    "thread-open": ["thread-tabs", "thread-back", "thread-menu", "thread-composer-input", "thread-list", "item:1", "thread-review", "thread-state"],
    "permission": ["perm:req-1:allow", "perm:req-1:allow-session", "perm:req-1:deny", "thread-reason"],
    "context": ["context-add", "context-add-folder", "context-item:f-1", "context-item:f-3"],
    "scheduled": ["sched-new", "sched:s-001", "sched-toggle:s-001"],
    "review": ["review-comments-count", "review-send-comments", "review-merge", "review-copy", "review-back", "review-summary", "review-diff"],
    "settings-general": ["settings-tabs", "settings-name", "settings-coord-model", "settings-thread-model", "settings-instructions-input", "settings-goal", "settings-instructions-count", "settings-disclosure"],
    "settings-memory": ["settings-memory-enabled", "settings-memory-file:decisions.md", "settings-memory-input", "settings-memory-undo", "settings-memory-index"],
    "settings-usage": ["settings-usage-row:coordinator", "settings-usage-row:t-0001", "settings-usage-row:total", "settings-usage-5h"],
    "settings-advanced": ["settings-pause", "settings-restart", "settings-archive", "settings-delete", "settings-cli"],
    "paused": ["banner-paused", "banner-resume"],
    "cli-missing": ["banner-cli-missing", "banner-recheck"],
    "route-choice": ["route:9:answer", "route:9:new", "route:9:existing", "banner-restart"],
    "strip-quiet": ["strip", "strip-field", "strip-quiet"],
    "strip-thinking": ["strip", "strip-field", "strip-coordinator", "conv-list"],
    "strip-tool": ["strip", "strip-field", "strip-chip:t-0002", "strip-chip:t-0004"],
    "strip-waiting": ["strip", "strip-field", "strip-waiting", "approvals", "mirror:req-1"],
    "strip-parked": ["strip", "strip-field", "strip-chip:t-0002", "limits", "limits-5h", "limits-7d", "limits-5h-reset"],
    "composer-queue": ["composer-queue", "cqueue:1", "cqueue:1:remove", "cqueue:2", "composer-send", "composer-stop", "thread-queue", "tqueue:5", "tqueue:5:remove", "tqueue:5:send", "thread-composer-send"],
    "thread-checkpoints": ["thread-tabs", "checkpoints", "checkpoints-blocked", "checkpoints-blocked-details", "checkpoint:4", "checkpoint:3", "checkpoint:3:revert", "checkpoint:5:revert"],
    "review-comments": ["review-comments-count", "review-send-comments", "comment:1", "comment:1:resolve", "comment:1:delete", "comment:2", "review-adrift", "comment:3", "comment-draft", "comment-draft-input", "comment-draft-save", "comment-draft-cancel"],
    "thread-parked": ["thread-park", "thread-continue", "thread-state", "strip-chip:t-0002"],
    "strip-finished": ["strip", "strip-field", "strip-chip:t-0001"],
    # ---- Phase 3: each milestone's scenes go directly above its own "end" line. ----
    "handoff-packet": ["thread-trail", "handoff:8", "handoff:8:toggle", "handoff:8:packet", "thread-menu", "strip-chip:t-0001"],
    "handoff-preparing": ["handoff:8", "strip-chip:t-0001"],
    "parked-handoff": ["thread-park", "thread-continue", "thread-handoff", "thread-handoff-reason"],
    "handoff-unavailable": ["thread-handoff", "thread-handoff-reason", "thread-continue"],
    "handoff-suggestion": ["hsuggest:10", "hsuggest:10:continue", "hsuggest:10:dismiss"],
    # ---- Q1 scenes: end ----
    "compare": ["compare", "compare-back", "compare-refresh", "compare-summary", "compare-close", "compare-card:t-0007", "compare-card:t-0007:stat", "compare-card:t-0007:files", "compare-card:t-0007:summary", "compare-card:t-0007:elapsed", "compare-card:t-0007:cost", "compare-card:t-0007:diff", "compare-card:t-0007:pick", "compare-card:t-0008", "compare-card:t-0009:merge-note"],
    "fanout-dialog": ["fanout-prompt", "fanout-count", "fanout-ceiling", "fanout-dirty", "fanout-start", "fanout-cancel"],
    "compare-picked": ["compare-card:t-0007:state", "compare-card:t-0008:reopen", "compare-card:t-0009:reopen", "compare-card:t-0009:note"],
    "fanout-overview": ["overview-fanouts", "fanout:f-001", "fanout:f-001:compare", "fanout-card:f-001", "fanout-card:f-001:compare", "fanout-open"],
    "fanout-suggestion": ["fsuggest:10", "fsuggest:10:start", "fsuggest:10:dismiss"],
    # ---- Q2 scenes: end ----
    "import-list": ["import-list", "import-row:7f3c9a20-5b1e-4c62-9d0a-3e8f1b2c4d51", "import-row:7f3c9a20-5b1e-4c62-9d0a-3e8f1b2c4d51:import", "import-row:019a7c33-2f10-7a4e-8b91-55c0d2e4f6a7:differs", "import-row:0199e4b2-77c1-7d05-a3f8-1c6b9e0d2a44:kind", "import-note", "import-close", "overview-import"],
    "import-thread": ["thread-imported", "thread-imported-where", "thread-imported-rules", "thread-review", "item:7"],
    "import-readonly": ["thread-readonly", "thread-continue-import", "thread-imported-rules", "thread-composer-input"],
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
    # ---- Phase 4: each milestone's new scenes go directly above its own "end" line. ----
    "permission-two": ["approvals", "mirror:req-1", "mirror:req-2", "perm:req-1:allow", "perm:req-1:rule", "thread"],
    "compare-todos": ["compare-card:t-0007:merge-note", "compare-card:t-0007:pick", "compare-card:t-0007:actions", "compare-card:t-0007:diff-summary"],
    "strip-crowded": ["strip-line", "strip-waiting", "strip-more", "strip-chip:t-0005"],
    # ---- R1 scenes: end ----
    "long-values": ["thread-title", "thread-meta", "thread-meta-id", "thread-meta-model", "thread-meta-place", "item:9:detail", "item:10:detail", "picker", "title"],
    "long-values-dialog": ["np-repo:0", "np-repo:0:path", "np-repo:0-remove", "np-file:0:path", "np-file:1:path", "np-file:1-remove"],
    # ---- R2 scenes: end ----
    "say-once": ["strip", "strip-field", "strip-coordinator", "project:checkout-redesign:goal", "project:design-system:paused", "project:search-ranking:goal", "thread-working"],
    "dispatch-records": ["thread-card:t-0001", "thread-card:t-0002", "thread-card:t-0002:asked", "thread:t-0002", "fanout-card:f-001", "fanout-card:f-001:record", "fanout-card:f-001:compare"],
    "handoff-card": ["handoff:8", "handoff:8:title", "handoff:8:subline", "handoff:8:toggle", "thread-trail"],
    "handoff-continued": ["handoff:8", "handoff:8:title", "handoff:8:subline", "handoff:8:toggle", "thread-trail"],
    # ---- R3 scenes: end ----
    "composer-idle": ["composer", "composer-send", "composer-library", "thread-composer", "thread-composer-send", "thread-composer-library"],
    "composer-midturn": ["composer-send", "composer-stop", "thread-composer-send", "thread-stop"],
    "checkpoints-menu": ["checkpoint:3:revert", "checkpoint:3:files", "checkpoint:3:chat", "checkpoint:3:both", "checkpoint:5:revert"],
    "checkpoints-details": ["checkpoints-blocked", "checkpoints-blocked-details", "checkpoints-blocked-more"],
    "picker-composer": ["picker", "picker-search", "composer", "composer-library"],
    "picker-thread-composer": ["picker", "picker-search", "thread-composer", "thread-composer-library"],
    # ---- R4 scenes: end ----
    "overview-states": ["group:waiting_on_you", "group:ready_for_review", "group:parked_on_limit", "group:working", "group:queued", "group:merging", "group:done", "thread:t-0008", "thread:t-0007"],
    "sidebar-icons-all": ["project-icon:checkout-redesign", "project-icon:telemetry", "project-icon:support-macros", "project-icon:weave", "project-icon:twill", "project-icon:dusk", "project-icon:halo"],
    # ---- R5 scenes: end ----
    "rail-empty": ["composer-input", "conv-list", "entry:2", "overview-toggle", "title", "settings-open"],
    "rail-empty-opened": ["overview-tabs", "overview-empty", "overview-toggle", "composer-input"],
    "code-wrap": ["thread-list", "item:2", "item:2:code:0", "thread-composer-input"],
    # ---- R6 scenes: end ----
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
    upto = 99 if want == "all" else (20 + int(want[1:]) if want.startswith("r") else 15 + int(want[1:]) if want.startswith("q") else 10 + int(want[1:]) if want.startswith("p") else int(want.lstrip("m")))
    label = want if want == "all" or want[0] in "pqr" else f"m{upto}"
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
        elif kind == "alias":
            # Resolved after the loop, once the check it points at has run.
            status, detail = "DEFERRED", f"closed by {arg}, a later milestone that is not part of this run"
        elif kind == "note":
            status, detail = "FAIL", "a note check needs an entry in scripts/deferred.json"
        else:
            status, detail = "FAIL", f"unknown check kind {kind}"
        regression = status == "FAIL" and cid in baseline
        results[cid] = {"status": status, "milestone": ms, "feature": feature, "title": title, "detail": detail, "secs": round(time.time() - t0, 1), "regression": regression}
        print(f"{status:<8} {cid:<26} {title}" + (f"\n         -> {detail}" if status != "PASS" else "") + ("\n         -> REGRESSION: passed at an earlier milestone" if regression else ""), flush=True)

    for cid, ms, feature, title, kind, arg in CHECKS:
        if kind == "alias" and cid in results and arg in results:
            results[cid]["status"] = results[arg]["status"]
            results[cid]["detail"] = f"same verdict as {arg}: {results[arg]['detail']}"
            results[cid]["regression"] = results[cid]["status"] == "FAIL" and cid in baseline
            print(f"{results[cid]['status']:<8} {cid:<26} (takes the verdict of {arg})", flush=True)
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
