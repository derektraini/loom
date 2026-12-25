<div align="center">

# Loom X.Y.Z

**One-line release theme naming the 2–4 biggest user-facing changes.**

`vX.Y.Z` · `YYYY-MM-DD` · `macOS 13+ (Apple silicon)` · `Built after #NNN`

[Highlights](#highlights) · [What changed](#what-changed) · [Install and upgrade](#install-and-upgrade) · [Assets and checksums](#assets-and-checksums) · [Known issues](#known-issues)

</div>

---

<!-- Optional: keep a single [!NOTE] or [!IMPORTANT] callout if there is a version skip, migration, or upgrade caveat. Delete this block otherwise.
> [!NOTE]
> Short upgrade or version note for anyone updating from the previous release.
-->

## Highlights

### 1. First headline feature

One or two plain sentences explaining what changed for the user and why it matters. Keep internal file paths, Rust structs, and command enum names in `CHANGELOG.md`.

### 2. Second headline feature

One or two plain sentences. Include keyboard shortcuts (like `⌘K` or `⇧⌘P`) or UI locations (like **Settings › General**) when they help a reader try it right away.

### 3. Third headline feature

One or two plain sentences.

---

## What changed

### Workspace and UI

- **Feature.** Short, user-facing description of what you can now do.
- **Feature.** Short, user-facing description.

### Review, Safeguards, and Auto-pilot

- **Feature.** Short, user-facing description.
- **Feature.** Short, user-facing description.

### Terminal, search, and CLI

- **Feature.** Short, user-facing description.

<details>
<summary><strong>Under the hood and engineering</strong></summary>

- **Refactor, lint, or infrastructure item.** Short summary of internal reliability, performance, or code-health work.
- **Full technical record.** See [CHANGELOG.md (X.Y.Z)](https://github.com/derektraini/loom/blob/vX.Y.Z/CHANGELOG.md#CHANGELOG_ANCHOR) or the [full commit diff (`vPREV...vX.Y.Z`)](https://github.com/derektraini/loom/compare/vPREV...vX.Y.Z).

</details>

---

## Install and upgrade

Requires **macOS 13 (Ventura) or later** on **Apple silicon** and `gh` signed in to GitHub.

### Upgrade an existing install (recommended)

```bash
loomctl update
```

### Fresh install (one-line installer)

```bash
bash <(gh api repos/derektraini/loom/contents/scripts/install.sh -H "Accept: application/vnd.github.raw") vX.Y.Z
```

### Homebrew cask

```bash
# Upgrade:
brew upgrade --cask loom-studio

# First-time install:
brew tap derektraini/tap
brew trust --cask derektraini/tap/loom-studio
brew install --cask loom-studio
```

> [!TIP]
> Both `loomctl update` and the Homebrew cask verify the SHA-256 checksum, clear macOS quarantine automatically, and keep `loomctl` on your `PATH`.

<details>
<summary><strong>Manual DMG download and Gatekeeper steps</strong></summary>

1. Download `Loom-X.Y.Z.dmg` and `Loom-X.Y.Z.dmg.sha256` from the Assets section below.
2. Verify the checksum:

```bash
cd ~/Downloads && shasum -a 256 -c Loom-X.Y.Z.dmg.sha256
```

3. Open the disk image and drag **Loom** to **Applications**.
4. Allow the app once in **System Settings › Privacy & Security › Open Anyway** (macOS 15+) or right-click › **Open** (macOS 13–14).

See [docs/install.md](https://github.com/derektraini/loom/blob/vX.Y.Z/docs/install.md) for full setup and removal instructions.

</details>

---

## Assets and checksums

| File | Description |
| --- | --- |
| `Loom-X.Y.Z.dmg` | Signed macOS disk image (Apple silicon) |
| `Loom-X.Y.Z.dmg.sha256` | SHA-256 checksum file |

```text
SHA256_PLACEHOLDER  Loom-X.Y.Z.dmg
```

---

## Known issues

- **Not notarized yet.** Manual DMG installs require one-time Gatekeeper approval until we configure a Developer ID Application certificate. Both `loomctl update`, `install.sh`, and the Homebrew cask clear quarantine automatically.
- **Short issue name.** One-line user impact and workaround, if any.

Full technical changelog: [CHANGELOG.md](https://github.com/derektraini/loom/blob/vX.Y.Z/CHANGELOG.md#CHANGELOG_ANCHOR) · Full diff: [`vPREV...vX.Y.Z`](https://github.com/derektraini/loom/compare/vPREV...vX.Y.Z) · Known gaps: [STATUS.md](https://github.com/derektraini/loom/blob/vX.Y.Z/STATUS.md)
