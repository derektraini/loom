# Element keys

Stable keys are a contract between the views, the driven tests (`crates/loom-app/tests`) and
`scripts/verify.py` (`SCENE_KEYS`). They are flat and unique on screen (`composer-input`, not a
`composer/input` path): Rune resolves a key containing `/` as a path suffix, so flat keys keep
`rt.find`, `Tx::focus` and script taps unambiguous. This is the one deliberate change from the
key list in `docs/design/PLAN-loom-fable.md` §2.7.

| Area | Keys |
|---|---|
| Sidebar | `sidebar-new`, `project:<slug>`, `archived:<slug>`, `sidebar-archived`, `sidebar-providers` |
| Conversation | `conv`, `conv-list`, `entry:<n>`, `conv-stream`, `thread-card:<tid>`, `suggest:<n>:start:<i>`, `suggest:<n>:start-all`, `proposal:<n>:apply`, `proposal:<n>:dismiss`, `route:<n>:answer`, `route:<n>:new`, `route:<n>:existing`, `route:<n>:thread:<tid>` |
| Composer | `composer`, `composer-input`, `composer-send`, `composer-stop`, `composer-hint`, `composer-queue`, `cqueue:<id>`, `cqueue:<id>:remove` |
| Thread composer | `thread-composer-input`, `thread-composer-send`, `thread-composer-hint`, `thread-queue`, `tqueue:<n>`, `tqueue:<n>:send`, `tqueue:<n>:remove` |
| Banners | `banner-paused`, `banner-resume`, `banner-restart`, `banner-restart-btn`, `banner-cli-missing`, `banner-recheck` |
| Toolbar | `overview-toggle`, `overview-dot`, `settings-open` |
| Overview | `overview-tabs`, `group:<state>`, `thread:<tid>`, `overview-empty` |
| Thread | `thread-back`, `thread-menu`, `thread-menu-resolve`, `thread-menu-reopen`, `thread-menu-review`, `thread-menu-reveal`, `thread-stop`, `thread-review`, `thread-state`, `thread-reason`, `thread-continue`, `thread-list`, `item:<n>`, `thread-stream`, `perm:<req>:allow`, `perm:<req>:allow-session`, `perm:<req>:deny`, `perm:<req>:rule`, `thread-composer-input`, `thread-composer-send` |
| Context | `context-add`, `context-add-folder`, `context-item:<id>`, `context-open:<id>`, `context-reveal:<id>`, `context-remove:<id>` |
| Scheduled | `sched-new`, `sched-form`, `sched-title`, `sched-prompt`, `sched-cron`, `sched-add`, `sched:<id>`, `sched-run:<id>`, `sched-toggle:<id>`, `sched-delete:<id>` |
| Review | `review-back`, `review-refresh`, `review-fix`, `review-copy`, `review-merge`, `review-summary`, `review-blocker`, `review-conflict`, `review-diff`, `review-empty` |
| New project | `np-name`, `np-goal`, `np-add-repo`, `np-add-files`, `np-add-folder`, `np-explore`, `np-disclosure`, `np-cancel`, `np-create` |
| Settings | `settings-back`, `settings-tabs`, `settings-name`, `settings-goal`, `settings-meta-save`, `settings-coord-model`, `settings-coord-effort`, `settings-thread-provider`, `settings-thread-model`, `settings-thread-effort`, `settings-permission-mode`, `settings-max-parallel`, `settings-go-ahead`, `settings-auto-continue`, `settings-notifications`, `settings-instructions-input`, `settings-instructions-count`, `settings-instructions-save`, `settings-instructions-discard`, `settings-memory-enabled`, `settings-memory-undo`, `settings-memory-file:<name>`, `settings-memory-input`, `settings-memory-save`, `settings-memory-delete`, `settings-repo-add`, `settings-setup`, `settings-env`, `settings-env-save`, `settings-usage-row:<tid\|coordinator\|total>`, `settings-usage-5h`, `settings-usage-7d`, `settings-pause`, `settings-restart`, `settings-archive`, `settings-delete`, `settings-recheck` |
| Activity strip | `strip`, `strip-field`, `strip-line`, `strip-quiet`, `strip-waiting`, `strip-coordinator`, `strip-chip:<tid>`, `strip-more` |
| Mirror lines above the composer | `approvals` (the list), `mirror:<req>` (see Phase 4) |
| Limits and parks | `limits`, `limits-5h`, `limits-7d`, `limits-5h-reset`, `limits-7d-reset`, `limits-seen`, `limits-none`, `limits-pi`, `thread-park`, `thread-continue` (Resume now) |
| Checkpoints | `thread-tabs`, `checkpoints`, `checkpoints-scroll`, `checkpoint:<id>`, `checkpoint:<id>:files`, `checkpoint:<id>:chat`, `checkpoint:<id>:both`, `checkpoints-note`, `checkpoints-blocked`, `checkpoints-empty` |
| Diff comments (Review) | `review-comments`, `review-comments-count`, `review-send-comments`, `review-adrift`, `comment:<id>`, `comment:<id>:resolve`, `comment:<id>:delete`, `comment-draft`, `comment-draft-input`, `comment-draft-save`, `comment-draft-cancel`; the diff's own "+" is `…/<line>/gutter/plus` |
| Moments | `launch` (the launch letter-mark), `conv-welcome-name`, `conv-welcome-veil`, `empty-art`, `thread-working` |
| Dialogs | `confirm-cancel`, `confirm-delete`, `confirm-replace`, `confirm-worktrees`, `toast:<id>` |
| Handoff (Q1) | `thread-menu-handoff` (Continue on the other provider), `thread-handoff` (on a parked thread, beside Resume now), `thread-handoff-reason`, `thread-trail` (provider trail in the header), `handoff:<n>` (the event in the transcript), `handoff:<n>:toggle` (Show packet), `handoff:<n>:packet`, `hsuggest:<n>`, `hsuggest:<n>:continue`, `hsuggest:<n>:dismiss`, `hsuggest:<n>:reason` |
| Fan-out (Q2) | `fanout-open` (by the composer), `fanout-prompt`, `fanout-count`, `fanout-repo`, `fanout-ceiling`, `fanout-dirty`, `fanout-blocked`, `fanout-start`, `fanout-cancel`; Overview `overview-fanouts`, `fanout:<group>`, `fanout:<group>:compare`; conversation `fanout-card:<group>`, `fanout-card:<group>:compare`, `fsuggest:<n>`, `fsuggest:<n>:start`, `fsuggest:<n>:dismiss`, `fsuggest:<n>:reason`; compare page `compare`, `compare-back`, `compare-refresh`, `compare-summary`, `compare-prompt`, `compare-close`, `compare-cards`, `compare-card:<tid>` with `:state`, `:stat`, `:files`, `:summary`, `:elapsed`, `:cost`, `:diff-summary`, `:merge-note`, `:actions`, `:note`, `:diff`, `:pick`, `:reopen`; archived thread `thread-archived`, `thread-archived-reopen` |
| Import (Q3) | `overview-import` (Import session, Overview), `import-list`, `import-row:<session id>` with `:import`, `:prompt`, `:provider`, `:kind`, `:active`, `:dir`, `:differs`; `import-loading`, `import-empty`, `import-reading`, `import-note`, `import-close`; on an imported thread `thread-imported`, `thread-imported-where`, `thread-imported-rules`, `thread-readonly`, `thread-continue-import` |
| Prompt library (Q4) | `composer-library`, `thread-composer-library` (Cmd+P opens the picker from either composer), `picker`, `picker-search`, `picker-new`, `picker-list`, `picker-item:<id>`, `picker-edit:<id>`, `picker-delete:<id>`, `picker-empty`, `picker-count`, `prompt-form`, `prompt-form-name`, `prompt-form-desc`, `prompt-form-body`, `prompt-form-scope`, `prompt-form-save`, `prompt-form-cancel`, `settings-prompts`, `settings-prompts-project`, `settings-prompts-global`, `settings-prompt-new`, `settings-prompt:<id>`, `settings-prompt-edit:<id>`, `settings-prompt-delete:<id>`; prompt ids are `pr-NNN` (project) and `g-NNN` (global) |
| Todos (Q4) | `todos`, `todos-count`, `todos-empty`, `todo-input`, `todo-blocks`, `todo-add`, `todo-list`, `todo:<id>`, `todo:<id>:done`, `todo:<id>:blocks`, `todo:<id>:delete`, `todo:<id>:ref`; Review: `review-todo-blockers`, `review-todo-refusal`, `review-todo:<id>`, `review-todo:<id>:done`, `review-todo:<id>:ref`, `comment:<id>:todo` (Make todo); suggested todos: `todosug:<n>:item:<i>`, `todosug:<n>:accept:<i>`, `todosug:<n>:accept-all`, `todosug:<n>:dismiss` |
| Project icons (Q5) | `project-icon:<slug>` (the drawn icon in a sidebar row, active or archived; labelled with its spoken name, hidden from screen readers), `overview-icon` (leads the Overview's tab row, "<project> icon: <name>"), `settings-icon` (the picker, a radio group), `settings-icon:<id>` (one choice; ids `letter-indigo`, `letter-teal`, `letter-green`, `letter-amber`, `letter-rose`, `letter-slate`, `tile-weave`, `tile-twill`, `tile-dusk`, `tile-halo`), `settings-icon-current` |
| Notifications (Q5) | `settings-notifications` (per-project policy), `settings-notify` (the test row), `settings-notify-test` (Send test notification), `settings-notify-result` (what it did, in words) |

<!-- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line -->
<!-- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line -->

## Phase 4

| Area | Keys |
|---|---|
| R1 one live permission card | Removed: `approval:<req>`, `cperm:<req>:allow`, `cperm:<req>:allow-session`, `cperm:<req>:deny` (a request is answered only in the thread). `approvals` stays as the list of mirror lines above the coordinator composer; `mirror:<req>` is one read-only line ("<tool> wants permission in <thread>: waiting on your answer in the thread") that opens the thread. In the thread the live card keeps `perm:<req>:allow`, `perm:<req>:allow-session`, `perm:<req>:deny` and gains `perm:<req>:rule` (its solid warning rule on the leading edge). |
| R1 compare | `compare-card:<tid>:diff-summary` (the one-line diff summary under the stat line), `compare-card:<tid>:actions` (the button group); `compare-card:<tid>:merge-note` is now the one refusal prediction's reason, directly above a disabled `:pick` inside `:actions` (absent when the pick would go through) |
| R1 strip | `strip-more` ("+N more": the segments that did not fit; opens the Overview, its tooltip and label list them). Segments are drawn in priority order. |

<!-- phase 4: add above this line -->
