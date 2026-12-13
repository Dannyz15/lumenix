# Contributing to Lumenix

Thanks for helping! This guide covers setup, the quality checks every change must pass, and how pull requests flow.

## Setup

1. Install [Rust](https://rustup.rs) (stable, `x86_64-pc-windows-msvc`).
2. Clone the repo and run `cargo run`.

## Quality gates

Every pull request must pass these checks, locally and in CI:

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

- No `unwrap()` outside tests. Handle errors properly.
- Keep changes focused on one issue. Update the docs in the same PR as the feature they describe.
- **Hardware changes:** any PR that touches `src/monitors/` must also be tested on real screens with `cargo test -- --ignored`. Say which monitors you tested in the PR.

## Pull request flow

1. Every change starts from an issue. Work on a branch named `issue-<number>`.
2. Open a PR that says `Closes #<number>`, and fill in the PR template.
3. CI must pass, and the PR needs a review. `main` is protected: nobody pushes to it directly.
4. The maintainer squash-merges.

## Release notes

Release notes live in [`CHANGELOG.md`](CHANGELOG.md), written in plain language for users. The maintainer adds the new version's section in the version bump PR; the release workflow publishes that section as the release text and stops if it is missing. PRs don't need to edit it.

## Dependencies

Adding a new crate needs a short justification in the PR (what it does, why it's needed, licence) and the `new-dependency` label. Licences must be compatible with `MIT OR Apache-2.0` (checked by `cargo deny`).

## Monitor support

Not working well with your monitor? Open a [monitor report](https://github.com/Dannyz15/lumenix/issues/new?template=monitor-report.yml). Fixes for specific models go in `quirks/` (coming in a later milestone).

## Licence

Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in Lumenix is dual-licensed as `MIT OR Apache-2.0`, without any additional terms or conditions.
