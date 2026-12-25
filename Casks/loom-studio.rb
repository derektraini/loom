cask "loom-studio" do
  # Source of truth lives in derektraini/loom (Casks/loom-studio.rb).
  # `version`, `sha256`, and the asset id in `url` are rewritten by
  # `scripts/update-cask.sh <tag> --sync-tap <tap-path>`. Never hand-edit those three.
  version "0.14.0"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"

  # The asset API endpoint: `scripts/update-cask.sh` rewrites the asset id on each release.
  url "https://api.github.com/repos/derektraini/loom/releases/assets/0",
      header: ["Accept: application/octet-stream"]
  name "Loom"
  desc "Local desktop project coordinator and parallel pi agent threads"
  homepage "https://github.com/derektraini/loom"

  livecheck do
    url "https://api.github.com/repos/derektraini/loom/releases?per_page=20",
        header: ["Accept: application/vnd.github+json"]
    strategy :json do |json|
      json.reject { |release| release["draft"] || release["prerelease"] }
          .filter_map { |release| release["tag_name"]&.delete_prefix("v") }
    end
  end

  depends_on arch: :arm64
  depends_on formula: "pi-coding-agent"
  depends_on macos: :ventura

  app "Loom.app"
  binary "#{appdir}/Loom.app/Contents/MacOS/loomctl"

  postflight_steps do
    # Remove the quarantine flag: the app is not notarized.
    run "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "{{appdir}}/Loom.app"]
  end

  uninstall quit: "dev.loom.app"

  # Never touch ~/.pi, ~/.agents, ~/.claude, or ~/.omp.
  zap trash: [
    "~/Library/Application Support/Loom",
    "~/Library/Caches/dev.loom.app",
    "~/Library/Preferences/dev.loom.app.plist",
    "~/Library/Saved Application State/dev.loom.app.savedState",
  ]
end
