# Source this: picks the build folder for the cargo on PATH. Nothing here touches ~/.cargo,
# ~/.rustup or a shell profile, and nothing here installs a toolchain.
# The cargo on PATH is the only toolchain. Plain `cargo`, agents in thread worktrees and Loom's
# reuse of recent builds all use it, so one build folder never holds builds from two compilers.
# (With rustup's cargo on PATH, rust-toolchain.toml picks the version, everywhere alike.)
# Builds go to `<checkout>/target`. LOOM_TARGET_DIR, or an untracked `.loom-target` file, names
# another folder. LOOM_BUILD_ROOT is where the scripts put bundles, disk images and scratch
# output (`<checkout>/target` unless set).
# When sccache is installed, every checkout and worktree shares its compile cache, so a new
# worktree does not rebuild all dependencies from scratch Set RUSTC_WRAPPER= (empty)
# to opt out.
_loom_root="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
if [ -z "${LOOM_BUILD_ROOT:-}" ]; then
  export LOOM_BUILD_ROOT="$_loom_root/target"
fi

if [ -n "${LOOM_TARGET_DIR:-}" ]; then
  export CARGO_TARGET_DIR="$LOOM_TARGET_DIR"
elif [ -f "$_loom_root/.loom-target" ]; then
  export CARGO_TARGET_DIR="$(cat "$_loom_root/.loom-target")"
else
  export CARGO_TARGET_DIR="$_loom_root/target"
fi

# macOS `/usr/bin/git` is a shim: each call asks xcrun where the real git is, which costs more than
# git itself (about 10 ms against 3 ms). The tests start git thousands of times, so put the folder
# that holds the real binary first. It contains only git programs, so it hides no other tool. A git
# from Homebrew or elsewhere is not a shim and stays as it is. GIT_EXEC_PATH names another folder of
# git programs, so `git --exec-path` would not answer with the real one. Set LOOM_GIT_SHIM=1 to opt out.
if [ "${LOOM_GIT_SHIM:-0}" != 1 ] && [ -z "${GIT_EXEC_PATH:-}" ] && [ "$(command -v git)" = /usr/bin/git ]; then
  _loom_git_dir="$(git --exec-path 2>/dev/null)"
  if [ "$(uname -s)" = Darwin ] && [ -x "$_loom_git_dir/git" ]; then
    export PATH="$_loom_git_dir:$PATH"
  fi
  unset _loom_git_dir
fi

if ! command -v cargo >/dev/null 2>&1; then
  echo "env.sh: no cargo on PATH. Install Rust (Homebrew or rustup), then source this again." >&2
fi
if [ -z "${RUSTC_WRAPPER+x}" ] && command -v sccache >/dev/null 2>&1; then
  export RUSTC_WRAPPER=sccache
fi
# Allow Cargo's incremental compilation for workspace crates while sccache keeps caching all
# non-incremental external dependencies across checkouts and worktrees (4x faster 1-line edits
# in loom-core and loom-app). Set SCCACHE_ALLOW_INCREMENTAL or CARGO_INCREMENTAL yourself to opt out.
case "${RUSTC_WRAPPER:-}" in
  *sccache)
    if [ -z "${SCCACHE_ALLOW_INCREMENTAL+x}" ]; then
      export SCCACHE_ALLOW_INCREMENTAL=1
    fi
    ;;
esac

# A new linked worktree has no build folder. Clone a finished `target/debug` into it, so the first
# build does not compile every dependency again. APFS `clonefile` shares disk blocks, so the clone
# is fast and takes almost no space. The helper skips a source that has a build running, that was
# built by a different `rustc`, or that is on another volume. It never fails this script.
# Set LOOM_SEED_TARGET=0 to opt out.
if [ "${LOOM_SEED_TARGET:-1}" != 0 ] && [ -f "$_loom_root/.git" ] && [ ! -e "$CARGO_TARGET_DIR/debug" ] \
  && command -v python3 >/dev/null 2>&1 && command -v rustc >/dev/null 2>&1; then
  python3 - "$_loom_root" "$CARGO_TARGET_DIR" <<'LOOM_SEED_PY' || true
import ctypes
import errno
import fcntl
import glob
import os
import shutil
import subprocess
import sys
import time

LOCKS = (".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock")
SKIP = frozenset(("incremental",) + LOCKS)
CLONE_NOFOLLOW = 1
STALE_STAGING_SECS = 300


class Unsupported(Exception):
    """The volume or the OS has no clonefile. Trying another source cannot help."""


def current_rustc(root):
    try:
        p = subprocess.run(["rustc", "--version"], cwd=root, capture_output=True, text=True,
                           stdin=subprocess.DEVNULL, timeout=30)
    except (OSError, subprocess.SubprocessError):
        return None
    line = (p.stdout.splitlines() or [""])[0].strip()
    return line if p.returncode == 0 and line.startswith("rustc ") else None


def rmeta_rustc(path):
    """The rustc version line at the start of a .rmeta (same 256-byte scan as builds.rs)."""
    try:
        with open(path, "rb") as f:
            head = f.read(256)
    except OSError:
        return None
    if not head.startswith(b"rust"):
        return None
    at = head.find(b"rustc ")
    if at < 0:
        return None
    printable = 0
    for b in head[at:]:
        if not 0x20 <= b < 0x7F:
            break
        printable += 1
    length = head[at - 1] if at >= 1 else 0
    if not 6 <= length <= printable:
        length = printable
    try:
        return head[at:at + length].decode("utf-8")
    except UnicodeDecodeError:
        return None


def rmeta_files(debug):
    """Cargo's old layout (deps/) and its new one (build/<package>/<hash>/out/)."""
    return glob.glob(os.path.join(debug, "deps", "*.rmeta")) + glob.glob(os.path.join(debug, "build", "*", "*", "out", "*.rmeta"))


def header_check(debug, rustc):
    """(ok, why). Needs one .rmeta from this rustc and none from any other rustc."""
    seen = {}
    for f in rmeta_files(debug):
        v = rmeta_rustc(f)
        if v:
            seen[v] = seen.get(v, 0) + 1
    if not seen:
        return False, "no .rmeta file"
    others = sorted(v for v in seen if v != rustc)
    if others:
        return False, "built with " + ", ".join(others)
    return True, ""


def lock_all(debug):
    """Take every Cargo lock in debug without waiting. Returns the held fds, or None when one is busy."""
    fds = []
    for name in LOCKS:
        p = os.path.join(debug, name)
        if not os.path.exists(p):
            continue
        try:
            fd = os.open(p, os.O_RDONLY)
        except OSError:
            release(fds)
            return None
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            os.close(fd)
            release(fds)
            return None
        fds.append(fd)
    return fds


def release(fds):
    for fd in fds:
        try:
            fcntl.flock(fd, fcntl.LOCK_UN)
        except OSError:
            pass
        try:
            os.close(fd)
        except OSError:
            pass


def clone_entries(src_debug, staging):
    try:
        libc = ctypes.CDLL(None, use_errno=True)
        clonefile = libc.clonefile
    except (OSError, AttributeError):
        raise Unsupported("no clonefile")
    clonefile.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint32]
    clonefile.restype = ctypes.c_int
    for name in sorted(os.listdir(src_debug)):
        if name in SKIP:
            continue
        rc = clonefile(os.fsencode(os.path.join(src_debug, name)), os.fsencode(os.path.join(staging, name)), CLONE_NOFOLLOW)
        if rc != 0:
            e = ctypes.get_errno()
            if e in (errno.ENOTSUP, errno.ENOSYS):
                raise Unsupported(os.strerror(e))
            raise OSError(e, os.strerror(e), name)


def candidates(root, target):
    """Source target/debug folders, best first: main checkout, newest sibling worktree, Loom's seed."""
    out = []
    main = None
    try:
        p = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=root,
                           capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=30)
        common = p.stdout.strip()
        if p.returncode == 0 and common:
            main = os.path.dirname(common.rstrip("/"))
    except (OSError, subprocess.SubprocessError):
        pass
    if main:
        out.append(os.path.join(main, "target", "debug"))
        sibs = glob.glob(os.path.join(main, ".worktrees", "*", "target", "debug"))
        sibs.sort(key=lambda d: os.stat(d).st_mtime if os.path.isdir(d) else 0, reverse=True)
        out.extend(sibs)
    dev_home = os.path.expanduser(os.environ.get("LOOM_DEV_HOME") or "~/Library/Application Support/Loom Dev")
    out.append(os.path.join(dev_home, "worktrees", ".loom", "seeds", "loom", "loom", "target", "debug"))
    own = os.path.realpath(os.path.join(target, "debug"))
    seen = set()
    result = []
    for d in out:
        real = os.path.realpath(d)
        if real != own and real not in seen and os.path.isdir(d):
            seen.add(real)
            result.append(d)
    return result


def clean_stale_staging(target):
    now = time.time()
    for p in glob.glob(os.path.join(target, ".seed-staging-*")):
        try:
            if now - os.stat(p).st_mtime > STALE_STAGING_SECS:
                shutil.rmtree(p, ignore_errors=True)
        except OSError:
            pass


def existing_ancestor(path):
    cur = os.path.abspath(path)
    while cur and not os.path.exists(cur):
        parent = os.path.dirname(cur)
        if parent == cur:
            break
        cur = parent
    return cur


def seed(root, target, rustc=None, cands=None, clone=None):
    """Clone the first safe candidate into target/debug. Returns the source used, or None."""
    dst = os.path.join(target, "debug")
    if os.path.exists(dst):
        return None
    rustc = rustc or current_rustc(root)
    if not rustc:
        return None
    cands = candidates(root, target) if cands is None else cands
    clone = clone or clone_entries
    target_dev = os.stat(existing_ancestor(target)).st_dev
    clean_stale_staging(target)
    for src in cands:
        if not os.path.isdir(src):
            continue
        if os.stat(src).st_dev != target_dev:
            continue
        fds = lock_all(src)
        if fds is None:
            continue
        staging = os.path.join(target, ".seed-staging-%d" % os.getpid())
        try:
            ok, _why = header_check(src, rustc)
            if not ok:
                continue
            os.makedirs(target, exist_ok=True)
            shutil.rmtree(staging, ignore_errors=True)
            os.mkdir(staging)
            clone(src, staging)
            if os.path.exists(dst):
                return None
            os.rename(staging, dst)
            return src
        except Unsupported:
            return None
        except OSError:
            continue
        finally:
            release(fds)
            shutil.rmtree(staging, ignore_errors=True)
    return None


def main(argv):
    if len(argv) != 3:
        return
    try:
        src = seed(argv[1], argv[2])
    except Exception:
        return
    if src:
        sys.stderr.write("env.sh: seeded %s/debug from %s (clonefile)\n" % (argv[2], src))


if __name__ == "__main__":
    main(sys.argv)
LOOM_SEED_PY
fi
unset _loom_root
