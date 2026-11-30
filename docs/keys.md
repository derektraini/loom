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
| Thread | `thread-back`, `thread-menu`, `thread-menu-resolve`, `thread-menu-reopen`, `thread-menu-review`, `thread-menu-reveal`, `thread-stop`, `thread-review`, `thread-state`, `thread-reason`, `thread-continue`, `thread-list`, `item:<n>`, `thread-stream`, `perm:<req>:allow`, `perm:<req>:allow-session`, `perm:<req>:deny`, `thread-composer-input`, `thread-composer-send` |
| Context | `context-add`, `context-add-folder`, `context-item:<id>`, `context-open:<id>`, `context-reveal:<id>`, `context-remove:<id>` |
| Scheduled | `sched-new`, `sched-form`, `sched-title`, `sched-prompt`, `sched-cron`, `sched-add`, `sched:<id>`, `sched-run:<id>`, `sched-toggle:<id>`, `sched-delete:<id>` |
| Review | `review-back`, `review-refresh`, `review-fix`, `review-copy`, `review-merge`, `review-summary`, `review-blocker`, `review-conflict`, `review-diff`, `review-empty` |
| New project | `np-name`, `np-goal`, `np-add-repo`, `np-add-files`, `np-add-folder`, `np-explore`, `np-disclosure`, `np-cancel`, `np-create` |
| Settings | `settings-back`, `settings-tabs`, `settings-name`, `settings-goal`, `settings-meta-save`, `settings-coord-model`, `settings-coord-effort`, `settings-thread-provider`, `settings-thread-model`, `settings-thread-effort`, `settings-permission-mode`, `settings-max-parallel`, `settings-go-ahead`, `settings-auto-continue`, `settings-notifications`, `settings-instructions-input`, `settings-instructions-count`, `settings-instructions-save`, `settings-instructions-discard`, `settings-memory-enabled`, `settings-memory-undo`, `settings-memory-file:<name>`, `settings-memory-input`, `settings-memory-save`, `settings-memory-delete`, `settings-repo-add`, `settings-setup`, `settings-env`, `settings-env-save`, `settings-usage-row:<tid\|coordinator\|total>`, `settings-usage-5h`, `settings-usage-7d`, `settings-pause`, `settings-restart`, `settings-archive`, `settings-delete`, `settings-recheck` |
| Activity strip | `strip`, `strip-field`, `strip-line`, `strip-quiet`, `strip-waiting`, `strip-coordinator`, `strip-chip:<tid>` |
| Approvals above the composer | `approvals`, `approval:<req>`, `cperm:<req>:allow`, `cperm:<req>:allow-session`, `cperm:<req>:deny` |
| Limits and parks | `limits`, `limits-5h`, `limits-7d`, `limits-5h-reset`, `limits-7d-reset`, `limits-seen`, `limits-none`, `limits-pi`, `thread-park`, `thread-continue` (Resume now) |
| Checkpoints | `thread-tabs`, `checkpoints`, `checkpoints-scroll`, `checkpoint:<id>`, `checkpoint:<id>:files`, `checkpoint:<id>:chat`, `checkpoint:<id>:both`, `checkpoints-note`, `checkpoints-blocked`, `checkpoints-empty` |
| Diff comments (Review) | `review-comments`, `review-comments-count`, `review-send-comments`, `review-adrift`, `comment:<id>`, `comment:<id>:resolve`, `comment:<id>:delete`, `comment-draft`, `comment-draft-input`, `comment-draft-save`, `comment-draft-cancel`; the diff's own "+" is `…/<line>/gutter/plus` |
| Moments | `launch` (the launch letter-mark), `conv-welcome-name`, `conv-welcome-veil`, `empty-art`, `thread-working` |
| Dialogs | `confirm-cancel`, `confirm-delete`, `confirm-replace`, `confirm-worktrees`, `toast:<id>` |

<!-- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line -->

| Prompt library (Q4) | `composer-library`, `thread-composer-library` (Cmd+P opens the picker from either composer), `picker`, `picker-search`, `picker-new`, `picker-list`, `picker-item:<id>`, `picker-edit:<id>`, `picker-delete:<id>`, `picker-empty`, `picker-count`, `prompt-form`, `prompt-form-name`, `prompt-form-desc`, `prompt-form-body`, `prompt-form-scope`, `prompt-form-save`, `prompt-form-cancel`, `settings-prompts`, `settings-prompts-project`, `settings-prompts-global`, `settings-prompt-new`, `settings-prompt:<id>`, `settings-prompt-edit:<id>`, `settings-prompt-delete:<id>`; prompt ids are `pr-NNN` (project) and `g-NNN` (global) |
| Todos (Q4) | `todos`, `todos-count`, `todos-empty`, `todo-input`, `todo-blocks`, `todo-add`, `todo-list`, `todo:<id>`, `todo:<id>:done`, `todo:<id>:blocks`, `todo:<id>:delete`, `todo:<id>:ref`; Review: `review-todo-blockers`, `review-todo-refusal`, `review-todo:<id>`, `review-todo:<id>:done`, `review-todo:<id>:ref`, `comment:<id>:todo` (Make todo); suggested todos: `todosug:<n>:item:<i>`, `todosug:<n>:accept:<i>`, `todosug:<n>:accept-all`, `todosug:<n>:dismiss` |

| Project icons (Q5) | `project-icon:<slug>` (the drawn icon in a sidebar row, active or archived; labelled with its spoken name, hidden from screen readers), `overview-icon` (leads the Overview's tab row, "<project> icon: <name>"), `settings-icon` (the picker, a radio group), `settings-icon:<id>` (one choice; ids `letter-indigo`, `letter-teal`, `letter-green`, `letter-amber`, `letter-rose`, `letter-slate`, `tile-weave`, `tile-twill`, `tile-dusk`, `tile-halo`), `settings-icon-current` |
| Notifications (Q5) | `settings-notifications` (per-project policy), `settings-notify` (the test row), `settings-notify-test` (Send test notification), `settings-notify-result` (what it did, in words) |

<!-- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line -->
