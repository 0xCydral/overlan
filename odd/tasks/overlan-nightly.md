# Overlan Nightly

Goal: give Windows testers a signed, opt-in Nightly feed with a real hosted-play experiment. Protect Stable and input-only rollback.
Baseline: d034534 (v0.14.1), local nightly. The existing host encodes once, but viewers share congestion history. The service owns installer trust.
Scope: one end-to-end vertical slice, including tests, release tooling and documentation. No publishing, signing with real keys, new network protocol or automatic downgrade.
Route: delegated direct, one writer for linked changes across Rust crates and release packaging. Estimate 12 rounds including checks. Delivery: single-pr strategy, local only, no publishing. Forecast 700 authored lines; 1,350 authored lines including tracking notes, excluding the generated lockfile. Keep the trust and release path coherent even if above 400 lines.
Recovery: odd/tasks/overlan-nightly.md; Engram odd/overlan-nightly/tasks.

- [ ] N1. Deliver a selectable, signed Nightly build.
  - Changed 2026-12-18: our per-viewer congestion control and its build-time player feature were dropped, because upstream v0.16.0 gives a weak viewer its own lighter stream. Do not rebuild them; the lines below about them are history.
  - Stable default, preserve old manifest signatures. Reject cross-feed installs, invalid URLs and non-newer versions. Persist in service; invalidate incompatible staged data even on restart.
  - Settings in existing locales and IPC; do not offer an unsupported switch. Nightly release procedure must not publish to Stable or push main.
  - Build-time Nightly player feature only. Separate viewer congestion histories, ignore expired samples, protect healthy repairs while keeping one shared encoder. No rollback or wire changes.
  - Verify: focused updater, signing, IPC, service and app tests; player share tests with feature off/on, interleaving, expiry and recovery; formatting and diff checks. Use targeted standalone Rust tests if workspace dependencies are unavailable. Inspect release path without publishing. Record skipped Windows UI, hardware, WAN and signing checks explicitly.
  - Rollback: revert this work unit. Switching back selects the next newer Stable update, never a downgrade.

Progress: implementation present. One local slice to keep feed verification, installer tooling, and the corresponding player build in sync.
- Structural gate: RESULT pass. Parent reran target/update-rules (19 passed), target/quality-false (4 passed), target/quality-true (7 passed). These isolated offline checks are not a complete Cargo run. A stale feedback clock regression went from one failure to none.
- Offline Cargo cannot resolve snow. The mGBA submodule is absent. Service, IPC, app, Ed25519 integration, Windows UI, emulator, WAN latency, and real publication remain unverified. No signing credentials used.
- Independent offline verification found two issues: ctl update used legacy blind apply, and mock Leave reset the feed. Both fixed. The app and ctl now share Snapshot::install_request; mock Leave preserves machine update state. Regression coverage added. An isolated Rust harness with minimal types and the actual request and reset bodies passed both cases; it does not exercise live IPC.
- Formatting, actionlint, diff checks and the structural gate passed. Workflow selection tested on both branches, both tags and an invalid tag. Windows UI sizes and themes, PowerShell packaging and full Cargo tests remain pending. Native assessment initially required declaring untracked docs; include them in the work unit before reassessing. Staged assessment: high (workflow and snapshot process signals).
- Next: native review and an integrated build with dependencies. No release created.
