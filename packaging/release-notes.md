<!-- Say here what changed. -->

## Install on a Mac

For Apple Silicon and macOS 13 or newer.

The app is not notarized: Apple has not checked it. The Homebrew cask removes the
download mark from the app, so macOS opens it without its Gatekeeper check. You
trust this project instead.

```sh
brew install --cask fsx8/tap/aurastitch    # desktop app
brew install fsx8/tap/aurastitch-cli       # command-line tool
```

If you would rather have macOS ask you, or do not use Homebrew, download the
`.zip` and move the app to Applications. macOS blocks it the first time: open it,
click **Done**, then allow it under **System Settings > Privacy & Security >
Open Anyway**.

`gh attestation verify <file> --repo fsx8/aurastitch` checks that a download was
built by GitHub from this repository.
