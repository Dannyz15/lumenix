# Contributing to Lumenix

Thanks for helping! This guide covers setup, the quality checks every change must pass, and how pull requests flow.

## Setup

Lumenix is a Windows 10 or 11 app.

1. Install [Rust](https://rustup.rs) (stable, `x86_64-pc-windows-msvc`).
2. Clone the repo and run `cargo run`. Use `cargo run -- --fake --show` to try the UI with simulated monitors.

## Architecture

See [`docs/architecture.md`](docs/architecture.md) for the module map, threads, slider flow, brightness arbiter, monitor discovery, probe and quirks, update check, config save and monitor safety rules.

## Quality gates

Every pull request must pass these checks, locally and in CI:

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo deny check
```

`cargo deny check` checks advisories, licences, bans and sources against `deny.toml`; install it with `cargo install cargo-deny --locked`.

CI also checks the Microsoft Store version, which is built with `--features store`. If you change code that uses `STORE_BUILD`, run clippy and the tests with that feature too:

```powershell
cargo clippy --all-targets --features store -- -D warnings
cargo test --features store
```

- No `unwrap()` outside tests. Handle errors properly.
- Keep changes focused on one issue. Update the docs in the same PR as the feature they describe.
- **Hardware changes:** any PR that touches `src/monitors/` must also be tested on real screens with `cargo test -- --ignored`. Say which monitors you tested in the PR.

## Pull request flow

1. Every change starts from an issue. Work on a branch named `issue-<number>`.
2. Open a pull request that says `Closes #<number>`, and fill in the PR template. Draft pull requests are welcome while work is in progress; mark the PR ready for review when it is complete.
3. CI must pass, and the PR needs a review. `main` is protected: nobody pushes to it directly.
4. The maintainer squash-merges.

## Release notes

Release notes are written by the maintainer in [`CHANGELOG.md`](CHANGELOG.md), in plain language for users. The maintainer adds the new version's section, and a row in the README's **What's new** table, in the version bump PR; the release workflow publishes that section as the release text and stops if it is missing. PRs don't need to edit it.

## Dependencies

Adding a new crate needs a short justification in the PR (what it does, why it's needed, licence) and the `new-dependency` label. Licences must be compatible with `MIT OR Apache-2.0` (checked by `cargo deny`).

## Monitor support

Not working well with your monitor? Open a [monitor report](https://github.com/Dannyz15/lumenix/issues/new?template=monitor-report.yml). Fixes for specific models go in `quirks/`.

## Licence

Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in Lumenix is dual-licensed as `MIT OR Apache-2.0`, without any additional terms or conditions.
