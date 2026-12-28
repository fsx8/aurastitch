class AurastitchCli < Formula
  desc "Panorama stitcher for the command-line"
  homepage "https://github.com/fsx8/aurastitch"
  url "https://github.com/fsx8/aurastitch/releases/download/v0.0.0/aurastitch-cli-0.0.0-macos-arm64.tar.gz"
  version "0.0.0" # Homebrew would read 64 from "arm64"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"
  license "AGPL-3.0-or-later"

  livecheck do
    url :stable
    strategy :github_latest
  end

  depends_on arch: :arm64
  depends_on macos: :ventura

  def install
    bin.install "aurastitch-cli"
    prefix.install "THIRD_PARTY_LICENSES.txt"
  end

  test do
    assert_match "stitch", shell_output("#{bin}/aurastitch-cli --help")
  end
end
