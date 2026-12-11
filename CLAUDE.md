# Lumenix: instructions for Claude

Lumenix is a Rust + Slint Windows **display control app** (tray app) that supports monitors of any brand. The app is English only.

All project rules for AI agents are in [AGENTS.md](AGENTS.md). Follow them: architecture, quality gates, monitor safety, and what is forbidden.

When reviewing pull requests:
- Check the PR against its linked issue's scope and acceptance criteria.
- Check the AGENTS.md rules: no `unwrap()` outside tests, no UI-thread blocking, DDC writes clamped, no factory reset, no unexplained new dependencies, no edits to `.github/`.
- Flag missing tests or docs.

@CLAUDE.local.md
