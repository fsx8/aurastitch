# Homebrew tap

[AuraStitch](https://github.com/fsx8/aurastitch) stitches overlapping photos
into panoramas. This tap installs it on Macs with Apple Silicon and macOS 13 or
newer.

## Before you install

AuraStitch is not notarized. Notarization is Apple's automatic malware check; it
needs a paid developer membership, which this project does not have. macOS
normally blocks such an app after a download.

**This tap removes the download mark (`com.apple.quarantine`) from the app, on
every install and upgrade. macOS then opens it without its Gatekeeper check:
nobody at Apple has looked at the app, and macOS will not tell you so.** You
trust this tap and the project's releases instead. The command-line tool never
gets the mark, because Homebrew only marks apps; Apple has not checked it either.

If you would rather have macOS ask you, do not use the cask. Take the `.zip` from
the [releases](https://github.com/fsx8/aurastitch/releases), open the app, click
**Done** in the warning, and then **Open Anyway** under **System Settings >
Privacy & Security**. Apple describes this in
[Safely open apps on your Mac](https://support.apple.com/102445).

## Install

```sh
brew install --cask fsx8/tap/aurastitch    # desktop app
brew install fsx8/tap/aurastitch-cli       # command-line tool
```

The full name tells Homebrew that you trust this one package. The two are
independent; install either or both.

## Check a download

Homebrew compares every download with the checksum in this tap. You can also
check that GitHub built it from the public source, with the
[GitHub CLI](https://cli.github.com):

```sh
brew fetch --cask fsx8/tap/aurastitch
gh attestation verify "$(brew --cache --cask fsx8/tap/aurastitch)" --repo fsx8/aurastitch
```

For the command-line tool, use `--formula fsx8/tap/aurastitch-cli` instead of
`--cask fsx8/tap/aurastitch` in both lines.

## Update and remove

```sh
brew upgrade --cask aurastitch
brew uninstall --cask aurastitch        # add --zap to remove its settings and caches too

brew upgrade aurastitch-cli
brew uninstall aurastitch-cli
```

During an upgrade of the app Homebrew may warn that its signer changed. The app
has no developer signature, so every version looks like a new signer.
