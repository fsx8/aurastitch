# Contributing

AuraStitch is licensed under the GNU General Public License, version 3 or
later. Contributions are accepted under the same licence.

By opening a pull request you confirm that:

- you wrote the change, or may submit it under GPL-3.0-or-later, and you name
  the source of any code you took from elsewhere;
- the project owner may also offer your contribution under other licence terms.
  You keep your copyright.

Before you open one:

- `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo test --workspace` pass; for the desktop app also `pnpm run check` and `pnpm test` in
  `crates/aurastitch-tauri/`.
- A change that moves pixels says why, and updates the affected baselines on
  purpose. `AGENTS.md` lists the suites.
- Do not submit code, assets or internals taken from closed-source programs, or
  photos you may not publish.
