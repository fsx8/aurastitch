# Homebrew tap

[Panobella](https://github.com/fsx8/panobella) stitches overlapping photos
into panoramas. This tap installs the desktop app on Macs with Apple Silicon
and macOS 13 or newer, and the command-line tool on macOS (Apple Silicon) and
Linux (x86_64 and arm64).

## Before you install

Panobella is not notarized. Notarization is Apple's automatic malware check; it
needs a paid developer membership, which this project does not have. macOS
normally blocks such an app after a download.

**This tap removes the download mark (`com.apple.quarantine`) from the app, on
every install and upgrade. macOS then opens it without its Gatekeeper check:
nobody at Apple has looked at the app, and macOS will not tell you so.** You
trust this tap and the project's releases instead. The command-line tool never
gets the mark, because Homebrew only marks apps; Apple has not checked it either.

If you would rather have macOS ask you, do not use the cask. Take the `.zip` from
the [releases](https://github.com/fsx8/panobella/releases), open the app, click
**Done** in the warning, and then **Open Anyway** under **System Settings >
Privacy & Security**. Apple describes this in
[Safely open apps on your Mac](https://support.apple.com/102445).

## Install

```sh
brew install --cask fsx8/tap/panobella    # desktop app
brew install fsx8/tap/panobella-cli       # command-line tool
```

The full name tells Homebrew that you trust this one package. The two are
independent; install either or both.

## Check a download

Homebrew compares every download with the checksum in this tap. You can also
check that GitHub built it from the public source, with the
[GitHub CLI](https://cli.github.com):

```sh
brew fetch --cask fsx8/tap/panobella
gh attestation verify "$(brew --cache --cask fsx8/tap/panobella)" --repo fsx8/panobella
```

For the command-line tool, use `--formula fsx8/tap/panobella-cli` instead of
`--cask fsx8/tap/panobella` in both lines.

## Update and remove

```sh
brew upgrade --cask panobella
brew uninstall --cask panobella        # add --zap to remove its settings and caches too

brew upgrade panobella-cli
brew uninstall panobella-cli
```

During an upgrade of the app Homebrew may warn that its signer changed. The app
has no developer signature, so every version looks like a new signer.
