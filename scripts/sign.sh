# Source this: `loom_sign <path>...` code-signs with a stable identity, so macOS keeps a bundle's
# permissions (removable volumes, notifications, Automation, Accessibility) across rebuilds.
#
# An ad-hoc signature (`--sign -`) has only the code hash as its designated requirement. That hash
# changes on every build, so macOS treats each rebuild as a new app and asks again. A certificate
# makes the requirement "this bundle id, signed by this certificate", which survives rebuilds.
#
# Identity, in order:
#   LOOM_SIGN_IDENTITY   a SHA-1 or name from `security find-identity -v -p codesigning`;
#                        "-" forces ad-hoc.
#   otherwise            the first valid, unrevoked "Apple Development" identity in the keychain.
#   otherwise            ad-hoc (as before), with a note on stderr.
# The first signing with a certificate may ask for keychain access; choose Always Allow.

loom_sign_identity() {
  if [ -n "${LOOM_SIGN_IDENTITY:-}" ]; then
    printf '%s\n' "$LOOM_SIGN_IDENTITY"
    return
  fi
  local id
  id="$(security find-identity -v -p codesigning 2>/dev/null \
    | grep '"Apple Development:' | grep -v 'CSSMERR_' | head -1 | awk '{print $2}')"
  printf '%s\n' "${id:--}"
}

loom_sign() {
  local id
  id="$(loom_sign_identity)"
  if [ "$id" = "-" ] && [ -z "${LOOM_SIGN_IDENTITY:-}" ]; then
    echo "sign: no Apple Development identity found; signing ad-hoc (macOS asks for permissions again after each rebuild)." >&2
  fi
  local p
  for p in "$@"; do
    if ! codesign --force --sign "$id" "$p" >/dev/null 2>&1; then
      if [ "$id" = "-" ]; then
        echo "sign: ad-hoc signing failed for $p" >&2
        return 1
      fi
      echo "sign: signing with $id failed for $p; falling back to ad-hoc." >&2
      codesign --force --sign - "$p" >/dev/null 2>&1 || return 1
    fi
  done
}
