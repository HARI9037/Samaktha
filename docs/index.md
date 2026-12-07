# Samaktha Documentation Index

This index lists the project's user-facing and engineering documentation.

## Core docs

- [Architecture State](ARCHITECTURE_STATE.md) — maintained public architecture contract
- [Changelog](CHANGELOG.md) — release history (Keep a Changelog / SemVer)
- [Plugin Guide](PLUGINS.md)
- [Release Notes v0.2](RELEASE_NOTES_v0.2.md)
- [Release Notes v0.3](RELEASE_NOTES_v0.3.md)

## Pilot docs (docs/pilot/)

- [Pilot Scope](pilot/PILOT_SCOPE.md)
- [Pilot Installation](pilot/PILOT_INSTALLATION.md)
- [Pilot Runbook](pilot/PILOT_RUNBOOK.md)
- [Pilot Security and Privacy](pilot/PILOT_SECURITY_AND_PRIVACY.md)
- [Pilot Known Limitations](pilot/PILOT_KNOWN_LIMITATIONS.md)
- [Pilot Release Notes](pilot/PILOT_RELEASE_NOTES.md)
- [Pilot Core Reliability Convergence Report](pilot/PILOT_CORE_RELIABILITY_CONVERGENCE_REPORT.md)

## Engineering records

- [Search Synthesis Convergence Report](SEARCH_SYNTHESIS_CONVERGENCE_REPORT.md)
- [DuckDuckGo DDGS Backend Report](DUCKDUCKGO_DDGS_BACKEND_REPORT.md)
- [ARCH Tool Hardening Plan](ARCH_tool_hardening_plan.md)
- [TUI Approval Note](tui-approval-note.md)
- [Versioned phase documents](superpowers/plans/) — historical engineering records; they do not
  override the current architecture state or pilot capability contract.

## Rust TUI (in progress)

A Rust TUI client is under development on branch
`feature/rust-tui-protocol-migration`. It is **display-only**: rendering and
event display are being ported to Rust, while all logic (CAP policy, GAMBIT
planning, execution, tool dispatch) stays in Python. It is **not released** and
is not the default client — Textual remains the default TUI.

See the [Rust TUI migration plan](superpowers/plans/2026-11-24-rust-tui-migration.md)
for status, parity fixtures, and the rollback plan.

## Archived

M8 release gate and M7 parity records moved from the repo root and
`clients/rust-tui/` are kept in [docs/archive/](archive/) for reference.
