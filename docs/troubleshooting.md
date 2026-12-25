# Troubleshooting

Find the symptom, then follow its steps. Quoted text is what Loom shows. To install Loom or pi,
see [install.md](install.md). For the settings named here, see
[configuration.md](configuration.md).

## Loom cannot find pi

**Symptom:** the empty screen and Loom Settings > Advanced say that Loom needs the pi CLI. The
banner says "Loom cannot reach pi (...)" and the empty screen shows a setup card naming what is missing.

1. In Terminal, run `pi --list-models`. If the command is not found, install pi:

   ```bash
   brew install pi-coding-agent
   ```

2. Run `pi` once, run `/login` to sign in, then quit pi with Ctrl+C.
3. In Loom, open Loom Settings (Cmd+,) > Advanced and choose **Recheck**.

If pi works in Terminal but Loom still cannot find it, set its full path in Loom Settings > Advanced
(`pi_bin` in `config.json`). `/Applications/Loom.app/Contents/MacOS/loomctl doctor` shows where
Loom looked and what it found.

## macOS will not open Loom

**Symptom:** opening Loom shows "Apple could not verify…". The app has a local signature but is
not notarized.

- **macOS 15 (Sequoia) and later:** click **Done** on the dialog (do not click Move to Trash).
  Open **System Settings > Privacy & Security**, scroll to **Security**, find the message about
  Loom, and choose **Open Anyway**. Approve with Touch ID or your password.
- **macOS 13–14 (Ventura / Sonoma):** in Applications, right-click **Loom** and choose **Open**,
  then choose **Open** in the dialog.

You do this once.

## A thread looks stuck

Find the line the thread shows in the Needs you queue or in its header.

| What the thread shows | Cause | What to do |
|---|---|---|
| Working, and nothing happens, on a repository on an external drive | macOS asks whether Loom may access a removable volume, and Loom waits on that prompt. | Find the macOS prompt and choose **Allow**. It shows once. |
| "No progress", with a time | The thread made no forward progress for 20 minutes (`stall_after_secs`). | On the stall card, choose **Stop turn**, **Restart agent**, or **Open thread**. |
| "Wait ran over" | A wait that the thread announced ran past its expected end. | Choose **Open thread** and inspect the command it waits on. |
| "Parked on limit" | The model's service reported a usage limit. | Wait: the thread resumes 30 seconds after the reported reset, when the service sends a reset time. Or choose **Resume now**, or **Switch model** to carry on with another model. |
| Queued, with a reason such as "pi was busy. Loom tries again at 16:54." | A temporary service error stopped the turn. | Nothing. Loom tries again once, after 60 seconds. A second error in a row fails the thread and tells the coordinator. |
| A stall card that says "pi cannot reach the API and tries again." | pi keeps retrying a failed API call, and the thread makes no progress. Retries do not count as progress. | Wait if the service is down for a short time. Otherwise, choose **Stop turn** on the card. |
| A stall card that says "Its agent is not running." | The thread's pi process is gone. | Choose **Restart agent**. It starts pi again on the same session. |

## Merge is not available

The Review page says why. Fix the repository, then return to Review.

| Review says | What to do |
|---|---|
| "The repository is on `BRANCH`, not `BASE`." | In the main checkout, switch to the base branch (`git switch BASE`). |
| "The repository has uncommitted changes." | Commit or stash the changes in the main checkout. |
| "The thread has uncommitted changes. Ask it to commit first." | Send the thread a message that asks it to commit. |
| "Merge conflict" | Loom aborted the merge, and nothing changed. Choose **Ask thread to rebase**: the thread rebases onto the local base, resolves the conflicts, and runs the tests again. |
| "Land TITLE first. Merge opens when it lands." | This thread must land after TITLE. Land TITLE first, or press **Remove link** if the order does not matter. |
| "Waiting on TITLE to answer." | This thread asked TITLE a question. Wait for the answer, or press **Stop waiting**. |
| Unsettled Safeguards (Open, Stale, Failed, or Needs you) | Safeguards hard-gate landing with no bypass. Press **Ask to verify** (or **Re-run** on a HostCheck row, or approve a Needs you row). Open PR stays ungated. |

The amber facts on a **Ready to land** card in the right rail ("safeguards 1 of 3",
"uncommitted changes", "merge conflict") are the same causes. Open **Details** on the card to
fix them in place.

Review and the right rail name the exact destination before you click: **Merge PR #N**, **Open
PR**, or **Merge locally**. Local merges never push. When local `main` (or the base branch) is
ahead of `origin/<base>`, Loom shows a **Push `<base>`** cue for a fast-forward push. With
**Pull requests** on and an open PR, **Merge PR #N** signs unsigned commits once on the host
when `commit.gpgsign=true` (approve Touch ID if prompted). It then pushes with
`--force-with-lease` and merges on GitHub pinned to the verified head.

When Review shows **Mark merged**, the thread's pull request is already merged on GitHub. Press it
to mark the thread merged without a second, local merge.

With **Pull requests** on, Merge on any other thread first asks GitHub about the thread's branch:

| The thread says | What to do |
|---|---|
| "Pull request #N was already merged on GitHub. Loom made no merge commit and fast-forwarded your local main." | Nothing. The thread is merged, and local main has GitHub's merge. |
| "Pull request #N was already merged on GitHub. Loom made no merge commit." and a reason | The thread is merged, but local main does not have the merge yet. Fix what the reason names (for example, commit or stash in the main checkout), then run `git pull --ff-only` there. |
| "Pull request #N is open on GitHub, so Loom did not merge this branch locally." | Press **Merge PR #N** to merge it on GitHub. |
| "Pull request #N was merged on GitHub without some of this branch's commits" | The newer commits are in no pull request. Ask the thread to open a new pull request for them. |
| "Merge not started: Loom could not query GitHub for a pull request of this branch" | Fix what the message names (for example, `gh auth login`), then press Merge again. Nothing was merged. |

## A thread's `target` or `node_modules` is gone

Loom removes the git-ignored build output of a merged or done thread one day later. The worktree,
branch, and tracked files stay. Build again to recreate it. To keep build folders longer, set Loom
Settings > General > Build cleanup to After 7 days or Never. `LOOM_HOME/run/builds.jsonl` lists
what each sweep removed and why. See [Build folders](configuration.md#build-folders).

## A model is missing from the picker

It is hidden. Open Loom Settings > Agents > Models and turn it on, or press **Show all models**.
The composer Model picker footer also has **Manage models…**, which opens the same list. If the
model is not in that list either, pi does not list it. Run `pi --list-models` to inspect the list.

## Open PR is missing or fails

- **No Open PR button:** turn on **Pull requests** in the project's Settings. It is off by
  default.
- **"The GitHub CLI (gh) is not installed."** Run `brew install gh`, then `gh auth login`.
- **"The GitHub CLI is not signed in."** Run `gh auth login` in Terminal. For a GitHub
  Enterprise host, run `gh auth login --hostname HOST`.

## Notifications do not arrive

1. Open Loom Settings (Cmd+,) > General and choose **Send test notification**. The first time,
   macOS asks whether Loom may send notifications. Choose **Allow**.
2. If the pane says that notifications are off or quiet, choose **Open System Settings** and
   turn them on for Loom.

A build that runs outside a `.app` bundle (`cargo run`) cannot post notifications. The General
pane then says "This build cannot send notifications. Only the bundled Loom.app can." Use
`scripts/dev.sh` (Loom Dev) to test notifications from a build.

## A message says "delivery uncertain, not re-sent"

The thread's worker stopped, or Loom quit, while the message was on its way. So Loom cannot tell
whether pi received it. Loom never sends a message twice by itself. Open the thread, inspect its
last turn, and send the message again if the thread did not act on it.

## Still stuck

- Run `/Applications/Loom.app/Contents/MacOS/loomctl doctor` and read what it reports about pi.
- Each thread keeps the raw output of its pi process in
  `LOOM_HOME/projects/PROJECT/threads/THREAD/raw.jsonl`.
- Bundled runs append uncaught window panics to `LOOM_HOME/logs/panic.log`.
- [STATUS.md](../STATUS.md) lists the known gaps and rare races.
