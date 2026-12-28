cask "aurastitch" do
  version "0.0.0"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"

  url "https://github.com/fsx8/aurastitch/releases/download/v#{version}/aurastitch-#{version}-macos-arm64.zip"
  name "AuraStitch"
  desc "Panorama stitcher"
  homepage "https://github.com/fsx8/aurastitch"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "AuraStitch.app"

  # Not notarized: without this macOS blocks the app. The caveats tell the user.
  # Done before the app is moved, because in /Applications macOS may refuse it.
  preflight_steps do
    run "/usr/bin/xattr", args: ["-drs", "com.apple.quarantine", "{{staged_path}}/AuraStitch.app"]
  end

  zap trash: [
    "~/Library/Application Support/dev.aurastitch.desktop",
    "~/Library/Caches/dev.aurastitch.desktop",
    "~/Library/Preferences/dev.aurastitch.desktop.plist",
    "~/Library/Saved Application State/dev.aurastitch.desktop.savedState",
    "~/Library/WebKit/dev.aurastitch.desktop",
  ]

  caveats <<~EOS
    AuraStitch is not notarized: Apple has not checked it. This cask removes the
    com.apple.quarantine mark from the app on every install and upgrade, so
    macOS opens it without its Gatekeeper check. You trust this tap and the
    AuraStitch release instead.

    If you would rather have macOS ask you, uninstall it and use the .zip from
      https://github.com/fsx8/aurastitch/releases
    How to check that a download was built from the public source:
      https://github.com/fsx8/homebrew-tap#check-a-download

    An upgrade may warn that the signer changed. The app has no developer
    signature, so every version looks like a new signer.
  EOS
end
