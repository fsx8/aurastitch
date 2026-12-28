# Contributing

This page covers the setup, the tests and what a pull request needs. If something
here does not work, please
[open an issue](https://github.com/fsx8/panobella/issues/new/choose).

- [Ways to help](#ways-to-help)
- [Set up](#set-up)
- [Find your way](#find-your-way)
- [Make a change](#make-a-change)
- [Which tests to run](#which-tests-to-run)
- [Changes to the picture](#changes-to-the-picture)
- [Style](#style)
- [Open a pull request](#open-a-pull-request)
- [AI-assisted contributions](#ai-assisted-contributions)
- [What not to submit](#what-not-to-submit)
- [Licence](#licence)

## Ways to help

- Send a photo set that goes wrong, with the "bad stitch" form.
- Translate the app. It has English, Spanish and French texts so far, see
  [LOCALIZATION.md](crates/panobella-tauri/LOCALIZATION.md).
- Work on an issue with the label `good first issue`, or on something from the
  [roadmap](ROADMAP.md).

For a larger change, open an issue first and say what you plan, so that you do not
build something that will not be merged.

## Set up

You need [Rust](https://rustup.rs) and a C compiler. The desktop app also needs
Node 26 and pnpm 12.

```bash
git clone https://github.com/fsx8/panobella.git
cd panobella
cargo run -p panobella-cli --release -- stitch -i crates/panobella-tests/datasets/real-boat/*.jpg --out boat.png
```

`boat.png` should show a wide river with ice and an old sailing ship. The packages
for Linux and macOS are listed in [developer setup](docs/dev.md).

## Find your way

[Architecture](docs/architecture.md) follows a photo through the program and has a
table that says where to start for which change. In short:

| Folder | What is in it |
| --- | --- |
| `crates/panobella-core` | The stitching itself. |
| `crates/panobella-pipeline` | Runs the stages and stores their results. |
| `crates/panobella-cli` | The command line tool. |
| `crates/panobella-tauri` | The desktop app: React in `src/`, Rust in `src-tauri/`. |
| `crates/panobella-tests` | Test photos and reference panoramas. |

[DECISIONS.md](DECISIONS.md) explains why things are the way they are. Search it
before you change how something works.

`AGENTS.md` is written for coding agents, but its list of known traps is useful to read
as well.

## Make a change

1. Create a branch.
2. Edit, and check only the crate you work on:

   ```bash
   cargo check-core     # about 2 seconds after a small edit on an Apple M1
   cargo test-core seam # only the tests with "seam" in their name
   ```

3. For the interface, start it in a browser with a simulated backend:

   ```bash
   cd crates/panobella-tauri
   pnpm install
   pnpm run browser:dev
   ```

4. Add a test that fails without your change.
5. Run the tests from the next section and open a pull request.

## Which tests to run

| You changed | Run |
| --- | --- |
| Any Rust code | `cargo fmt` and `cargo clippy --workspace --all-targets -- -D warnings` |
| The core library | `cargo test-core` |
| Alignment, seams, blending or exposure | The same, and `cargo run -p panobella-tests --release` |
| The command line tool | `cargo test-cli` |
| The interface | `pnpm run check` and `pnpm test` in `crates/panobella-tauri/` |
| The app's backend, or anything in `docs/` | `PANOBELLA_SIDECAR_STUB=1 cargo test -p panobella-tauri` |
| Only Markdown in the root folder | Nothing |

Before you open the pull request, `cargo test --workspace` should pass. It builds
the desktop app too. If you cannot build that, run
`cargo test --workspace --exclude panobella-tauri` and say so. CI runs the rest
on Linux and macOS.

## Changes to the picture

Many tests stitch a small set of photos and compare the result with a stored
panorama.

1. Run the sets: `cargo run -p panobella-tests --release`, or one of them with
   `-- --dataset real-boat`.
2. If a set fails and you did not mean to change the picture, look for the bug.
3. If you did mean to, compare both pictures at full size. The new render is in
   `target/panobella-tests/`, the stored one in
   `crates/panobella-tests/baseline/`.
4. If the new one is better or equal everywhere, store it:

   ```bash
   cargo run -p panobella-tests --release -- --dataset real-boat --update-baseline
   ```

5. In the pull request, say why the picture changes and show a detail before and
   after.

An improvement for one set often makes another one worse. Please run all sets, not
only the one you worked on.

The maintainer also checks larger changes on a private collection of full-size
photos. You do not need it. If your change fails there, you will get a description
of the problem.

## Style

- Rust is formatted by `cargo fmt`, TypeScript by `pnpm run format`.
- Prefer the smallest change that solves the problem. Leave unrelated clean-ups
  for another pull request.
- A comment says why, not what.
- The same input must give the same picture: no unseeded random numbers, and no
  result that depends on thread order or tile size.
- The CPU result is the reference. A GPU version comes with a test against it.
- A speed claim comes with a measurement: the machine, the command, and the times
  before and after.
- Write in plain English. Many readers have another first language.
- Commit messages start with the area: `core:`, `ui:`, `docs:` or `chore:`, for
  example `core: keep the crop when the horizon changes`.

## Open a pull request

Say what changes and why, and how you tested it. Open a draft if you want
early feedback.

One person maintains this project, so an answer can take some days. Expect
questions about edge cases, and a request for a test. Small pull requests with
a test are the quickest to review.

## AI-assisted contributions

Panobella is built with AI assistance. The maintainer decides what goes in,
reviews the code, and tests the result.

You may use AI tools when contributing. You are responsible for every line you
submit, must be able to explain it, and must test it like any other change.
Please disclose significant AI assistance in the pull request description.
Do not open pull requests you have not read and checked yourself.

## What not to submit

Do not submit code, assets or internals taken from closed-source programs, or
photos you may not publish.

Also please leave out:

- photos with recognisable people, number plates or private homes, and photos that
  still contain a location;
- comparisons that describe how a closed program works inside. Its published file
  formats, and measurements of its output, are fine;
- new dependencies without a word on why they are needed. `cargo deny` checks their
  licences;
- mass reformatting or renaming.

Report security problems [privately](SECURITY.md), not in an issue.

Everyone here follows the [code of conduct](CODE_OF_CONDUCT.md).

## Licence

Panobella is licensed under the GNU Affero General Public License, version
3 or later. Contributions are accepted under the same licence.

By opening a pull request you confirm that:

- you wrote the change, or may submit it under AGPL-3.0-or-later, and you name
  the source of any code you took from elsewhere;
- the project owner may also offer your contribution under other licence terms.
  You keep your copyright.
