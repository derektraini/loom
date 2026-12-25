# Install Loom

This page tells you how to install pi and Loom on your Mac, what macOS asks on first open, and
how to remove Loom. If something does not work, see [troubleshooting.md](troubleshooting.md).
To build Loom from source, see [CONTRIBUTING.md](../CONTRIBUTING.md#set-up).

**You need:**

- A Mac with Apple silicon running macOS 13 (Ventura) or later. Loom has no Intel build.
- The `pi` CLI, installed and signed in (see [Install pi](#install-pi)).
  Loom uses your own pi sign-in and holds no credentials.
- `gh` signed in to `github.com` (needed by the one-line installer, the Homebrew cask,
  and in-app Open PR).

## One-line install (recommended)

Run the installer script from `github.com`:

```bash
bash <(gh api repos/derektraini/loom/contents/scripts/install.sh -H "Accept: application/vnd.github.raw")
```

To install a specific release, pass the version or tag:

```bash
bash <(gh api repos/derektraini/loom/contents/scripts/install.sh -H "Accept: application/vnd.github.raw") v0.14.0
```

The script checks for Apple silicon and installs `pi-coding-agent` via Homebrew if `pi` is missing.
It downloads `Loom-<version>.dmg` and its `.sha256` via `gh release download` and checks the
SHA-256 checksum. It refuses to overwrite a `Loom.app` that has another bundle identifier, and
atomically installs `/Applications/Loom.app`. Finally, it
clears `com.apple.quarantine` (the app is not notarized) and symlinks `/opt/homebrew/bin/loomctl`.

If this is your first time using pi, run `pi` once in Terminal and use `/login` to sign in, then
open `/Applications/Loom.app`.

To update Loom later from the terminal in one command:

```bash
loomctl update
```

Pass `--check` to see whether a newer release is available without downloading. Pass a version or
tag (for example `loomctl update v0.14.0`) to install a specific release. `loomctl update`
downloads the release DMG with a live progress bar and checks its SHA-256 checksum before touching
`/Applications/Loom.app`. It then swaps the app bundle and relaunches Loom if it was running.

## Install with Homebrew (personal tap)

Loom is also packaged as a Homebrew cask (`loom-studio`) in
[`derektraini/homebrew-tap`](https://github.com/derektraini/homebrew-tap) (source of
truth: `Casks/loom-studio.rb` in this repo). It installs `pi-coding-agent`, `/Applications/Loom.app`,
and `loomctl` on your `PATH`.

1. Tap and trust the cask once:

   ```bash
   brew tap derektraini/tap
   brew trust --cask derektraini/tap/loom-studio
   ```

2. Install the cask:

   ```bash
   brew install --cask loom-studio
   ```

To upgrade later:

```bash
brew upgrade --cask loom-studio
```

## Install pi

Loom runs every coordinator and thread on the [`pi`](https://pi.dev) CLI.

1. Install pi with [Homebrew](https://brew.sh) or npm:

   ```bash
   brew install pi-coding-agent
   # or: npm install -g --ignore-scripts @earendil-works/pi-coding-agent
   ```

2. Run `pi` once in Terminal, then run `/login` inside pi to connect a subscription or an API key.
   Quit pi with Ctrl+C.
3. Check it. `pi --list-models` must list models for your provider:

   ```bash
   pi --version
   pi --list-models
   ```

**How Loom finds pi.** Loom looks at `LOOM_PI_BIN`, then the program path in Loom Settings >
Advanced (`pi_bin` in `config.json`), then your `PATH`, your login shell's `PATH`, and the usual
install folders, including `/opt/homebrew/bin`. So it finds a Homebrew install when you open it
from Finder. `/Applications/Loom.app/Contents/MacOS/loomctl doctor` and Loom Settings > Advanced
show what it found.

**Models.** The default models are `google/gemini-4-argon` for the conversation and
`anthropic/claude-opus-5-5` for threads and the pre-land Advisor. If your pi does not list them,
pick models from your pi's list in Loom Settings > Agents before you open a project.

## Install from the DMG (manual)

If you prefer not to use the one-line installer or Homebrew, get `Loom-<version>.dmg` and its
`.dmg.sha256` from the repo's
[GitHub Releases](https://github.com/derektraini/loom/releases) page. Each release's
notes list its known issues.

Check `pi --list-models` in Terminal first so you know pi works and is signed in.

**Steps:**

1. Download `Loom-<version>.dmg` and `Loom-<version>.dmg.sha256` from the latest release into
   `~/Downloads`. Check the image against the checksum. Replace `VERSION` with the release's
   version, for example `0.14.0`:

   ```bash
   cd ~/Downloads && shasum -a 256 -c Loom-VERSION.dmg.sha256
   ```

   The result must be `Loom-VERSION.dmg: OK`.
2. Open the DMG and drag **Loom** to **Applications**.
3. Open **Loom** once. The app has a local signature but is **not notarized**, so macOS blocks
   the first open with "Apple could not verify…":
   - **macOS 15 (Sequoia) and later:** double-click **Loom** in Applications and click **Done**
     on the dialog (do not click Move to Trash). Open **System Settings > Privacy & Security**,
     scroll to **Security**, find the message about Loom, and choose **Open Anyway**. Approve with
     Touch ID or your password.
   - **macOS 13–14 (Ventura / Sonoma):** right-click **Loom** in Applications and choose **Open**,
     then choose **Open** in the dialog.
   You do this once.
4. Choose **New project**, give it a name, and add a git repository. With **Look at the repository
   and suggest starting threads** checked (the default), the coordinator inspects the repository
   and proposes starting threads. Nothing runs until you press **Start**.

## On first open

Expect these. Each one shows only once.

- **pi check.** If pi is missing or not signed in, the empty screen shows a setup card with the
  exact command (`brew install pi-coding-agent` or `pi`). The card includes **Run in Terminal**,
  **Copy command**, and **Recheck**. Loom also rechecks automatically when its window regains focus
  after you finish in Terminal.
- **`loomctl` on PATH.** If you installed manually from the DMG and want `loomctl` in your shell,
  open Loom Settings (Cmd+,) > General. Choose **Install** on the **Command-line tool** row to
  symlink the bundled `loomctl` into `/opt/homebrew/bin/loomctl` (or `~/.local/bin/loomctl`).
  Loom never overwrites an existing foreign binary.
- **Removable volume.** The first time Loom touches a repository or worktree on an external
  drive, macOS asks whether Loom may access files on a removable volume. Choose **Allow**.
  Loom waits on this prompt, so a thread looks stuck until you answer it.
- **Notifications.** Open Loom Settings (Cmd+,), go to General, and choose **Send test
  notification**. macOS then asks whether Loom may send notifications. Choose **Allow**. The
  same pane shows what macOS allows, and **Open System Settings** opens the Notifications pane
  if they are off or quiet.

## Remove Loom

Your data goes in `~/Library/Application Support/Loom`. To remove Loom:

1. Quit Loom.
2. If you installed via Homebrew, run `brew uninstall --cask loom-studio` (or
   `brew uninstall --zap --cask loom-studio` to also remove
   `~/Library/Application Support/Loom`).
3. Otherwise, remove `/Applications/Loom.app`, remove the `/opt/homebrew/bin/loomctl` symlink if
   the installer created it, and remove `~/Library/Application Support/Loom`.
