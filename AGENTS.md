# AGENTS.md: rules for AI coding agents

These rules apply to every AI agent working in this repository, whichever tool it runs in and whoever started it. Read them fully before you start.

## What this project is

**Lumenix** is a Windows display control app written in **Rust** with a **Slint** UI. It controls brightness, colour, input and HDR for monitors of any brand, through backends: DDC/CI, WMI (laptop), USB HID, and software dimming. It is a tray app with a Windows 11 style flyout. The app is English only.

## Your job

You are given **one GitHub issue**. Implement exactly that issue, nothing more.

1. Read the issue: `gh issue view <number>`.
2. Work only on your branch, `issue-<number>`. **Never commit or push to `main`. Never merge any PR.**
3. Implement the scope and acceptance criteria. If the issue is unclear, implement the clearest reasonable reading and explain your assumption in the PR description.
4. Add or update tests for your change. Update the docs in the same PR if behaviour changes.
5. Run all the quality gates (below) and fix every failure.
6. Commit with clear messages. Then push your branch and open a PR: `gh pr create --fill` with `Closes #<number>` in the body. Fill in the PR template.

## Quality gates (must all pass)

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Code rules

- No `unwrap()` outside tests (enforced by clippy). Return errors and handle them.
- Never block the UI thread. DDC/WMI/HID calls run on the worker thread.
- Monitors are identified by device ID, never by list order.
- Show only the controls a monitor actually supports.
- **Monitor safety:** never send factory reset (`0x04`) automatically. Clamp every DDC write to the allowed range. Probing may only write back the value it just read.
- Keep `unsafe` to small, documented blocks around Win32 calls.

## UI layout rules (every window: flyout, Settings, popup, dialogs)

- **Vertically centre** every row: icons, labels, controls and values share one centre line.
- **Line up columns:** on one card or page, labels start at the same x, controls start at the same x, and values end at the card's right padding.
- **No empty gaps inside a row:**
  - size controls to their content (a dropdown is as wide as its longest option plus the arrow, not the full row)
  - give the row's spare space to a flexible spacer before a right-aligned value, date or link
- **Headers are centred** (the flyout logo and name). Section titles and card content are left-aligned to the same edge.
- **Same spacing everywhere:** use the shared card/row components and spacing in `ui/settings/components.slint` and `ui/theme.slint`; don't invent new paddings.
- A window must fit its screen's work area. Long content scrolls inside a fixed header and footer.
- Check your UI change at 100% and 125% scaling, and with long names, before opening the PR.

## Forbidden

- Editing anything in `.github/` (workflows, CODEOWNERS, templates), `deny.toml` or `AGENTS.md`. Ask in the PR instead.
- Adding a dependency without explaining it in the PR (what, why, licence). Licences must be compatible with `MIT OR Apache-2.0`.
- Network calls in app code (the update check is the only one, and it lives in its own module).
- Disabling lints, tests or CI checks to make things pass.
- Committing secrets, tokens, personal paths or generated `target/` files.
- Touching files unrelated to your issue.

## Tests and hardware

- Logic tests use `FakeBackend` (once it exists). They must never touch real monitors.
- Real-hardware tests are `#[ignore]` and only run by the maintainer locally. Don't change `#[ignore]` on them.
