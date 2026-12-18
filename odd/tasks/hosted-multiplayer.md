# Low-latency hosted multiplayer

Goal: one emulator host, separate controllers for N remote guests, one video encode fanned out to all. Only hosted play.
Baseline: d034534 on feat/low-latency-1n. No changes from the unrelated nightly branch. Current video work blocks the next controller poll, and replacing a pad snapshot can erase a received tap.
Scope: apps/overlan-play shared-screen runtime and targeted offline tests. Exclude updates, release scripts, UI and rollback. Preserve existing protocol compatibility. Keep the current player limit and both integrated and external hosts.
Delivery: single-pr strategy, local only. Revised forecast 2,200 authored lines, 2,448 code and test lines before tracking notes. One coherent scheduling change with its tests and measurement harness. Estimate 12 rounds.
Recovery: odd/tasks/hosted-multiplayer.md, Engram odd/hosted-multiplayer/tasks.

- [x] M1. Keep host input processing independent of a slow video encoder and preserve received digital taps per seat.
  - Delegated direct: cross-file host scheduling and controller state. One writer. Preserve P1, sequence ordering, newest analog values and release semantics. Keep audio independent.
  - One bounded replaceable raw video frame, no arbitrary drops of encoded deltas. Preserve key requests, retransmission, viewer joins/leaves, error reporting and clean shutdown.
  - Test the real input path and bounded scheduling, including delayed work, concurrent guests, stale packets and short taps. Measure UDP loopback send-to-sample p50/p95/p99 with and without artificial media work. Report synthetic conditions; no physical latency claim.
  - Check formatting, diff, focused Cargo share tests if available, standalone Rust harness otherwise. Offline dependency cache lacks snow, and mGBA is not initialized. No remote execution or release. Real hardware, emulator and WAN measurements remain separate.
  - Revert the isolated multiplayer work unit to undo. Never merge release-channel changes here.

  - Offline proof: 18 tests passed. Two guests, 200 taps, controlled 4 ms encode delay, send-to-sample p50/p95/p99 inline 4105/4140/4161 us and worker 50/80/105 us; no lost or crossed taps. Not glass-to-glass. Formatting and structural gate passed. Cargo blocked on snow. External short taps and same-address reseating covered by M2.

- [x] M2. Preserve source clarity under a low-latency budget. This updates the original acceptance criteria: real pixel fidelity matters as much as the input path. Keep both parts together before freezing the multiplayer candidate.
  - Delegated direct: one video path across sender, feedback, wire and viewer. No updater or release changes.
  - Try independently decodable exact RGB for compressible game frames, bound bytes and work, retain H.264 for hard content and legacy clients. Validate malformed input, capability, loss and fallback transition safety. Avoid extra delay on receiver.
  - Measure exact pixel error, bytes, latency and fallback rate for crisp pixel art, motion, and difficult content. Include high-detail fallback evidence if available. Measure actual paths, distinguish synthetic inputs, test doubles and real codec output. Never infer physical latency or universal quality from loopback.
  - Check same-address seat safety on upgraded peers and keep external short taps visible across host polls. Do not claim legacy or external guarantees unsupported by evidence.
  - No WAN transfers or publication. Real emulator and display measurements remain pending.

Combined local slice M1 + M2: one worker and one shared test harness across the two requirements. The extra lines include 1,230 lines of offline fixtures, doubles and tests. Keep them with the behavior.
- Implemented a raw-frame mailbox with one pending slot and an encoder thread. Upgraded clients bind their input to a seat challenge. Legacy clients retain the old protocol. External digital pulses last at least 17 ms. Legacy inputs cannot guarantee seat identity.
- Exact RGB uses at most 31 colors and 921,600 pixels. It probes for at most approximately 1.25 ms with periodic checks. Mixed rooms use H.264. Returning to H.264 requires a key picture. RGB misses initiate a 30-frame cooldown.
- Fixed delayed Bye removing a replacement guest before binding. New test failed before the fix and passed after. Final local optimized run: 33 host tests and 3 fidelity tests passed. Format, diff and structural gates passed. Local loopback and FFmpeg require this machine. Two UDP guests and 200 taps per mode with 4 ms synthetic video delay: p50/95/99 inline 4087/4111/4117 us; worker 36/52/70 us, 0 lost or crossed. Both use corrected input; measured to sampling, not display.
- 640x480 synthetic fixtures: all 120 moving tile and 120 text frames round-tripped with zero RGB differences, max 649/1130 bytes respectively against a 2421-byte limit. All 120 high-color frames required fallback. Isolated probes exclude cooldown and network. FFmpeg libx264 is a reference only, not the actual production encoder.
- Offline Cargo resolution failed on snow. Missing mGBA, actual H.264/Windows, emulator-side input, mixed real devices, high-motion quality, WAN and glass-to-glass latency still need integration testing. No remote operation or publication.
M1 and M2: local work unit 86f9b49, 2,479 authored changes including this tracker. Native assessment: medium, review_due=false (under_budget), deferred, no approval claimed. No PR.

- [x] M3. Validate the real Linux player after authorized anonymous dependency downloads.
  - Pinned mGBA 26b7884bc25a5933960f3cdcd98bac1ae14d42e2 and locked crates now available. Debug build succeeded, --help confirmed; 146 tests passed and 3 were ignored. This supersedes the initial missing-dependencies block.
  - Inline mechanical correction of Linux-only lint failures: gate imports used by Windows x64 and NV12 used by Windows and tests. No behavior change.
  - Delegated direct for codec integration and measurement: real OpenH264 fallback after exact RGB, real decoded-frame counts, motion quality and encode/decode latency. Reuse the existing measurement, no new dependencies. Estimated 4 rounds, 180 authored lines.
  - Verify offline build, full player tests, Clippy with warnings denied, formatting and optimized procedural codec measurements locally. Keep display, WAN and real-game claims separate.
  - Local single-pr strategy unchanged. Revert M3 independently for measurement or platform-gating regressions.
  - Linux: real build, format, diff and all-target player Clippy with warnings denied passed. Tests: 111 unit + 3 fidelity + 33 loopback passed. Three ignored by default; encode_speed passed separately in release mode. The optional lockstep and external encode-cost measurements were not run.
  - Two loopback guests decoded identical seven-picture streams across H.264, exact RGB, H.264 fallback, deltas and key recovery. Full-size UDP buffers fixed test-only packet truncation. No game, display, Windows or WAN exercise.
  - CPU OpenH264 release benchmark: 240/240 pictures decoded per case. Times below are p50/p95/p99 ms. Payload rates assume 60 fps, excluding headers, redundancy and retransmission. Frame skipping is disabled; rates can exceed targets.
    - 256x224 1x: encode 0.42/0.65/1.20, decode 0.15/0.39/0.89, 1221 kbit/s, RGB PSNR 22.77 dB.
    - 1280x720 1x: encode 5.81/10.19/11.91, decode 2.13/4.89/5.83, 7998 kbit/s, RGB PSNR 21.15 dB.
    - 1280x720 High: encode 5.50/9.87/10.78, decode 2.08/4.97/6.56, 9137 kbit/s, RGB PSNR 21.43 dB.
Next: measure high-motion gameplay on real devices. These synthetic results do not prove near-native motion quality or input-to-display timing.

- [x] M4. Correct the review findings on the multiplayer candidate before further optimization.
  - Recoverable seat handshake: the viewer keeps a provisional challenge distinct from the host's `Confirmed` seat; `Bound` carries the client nonce and the seat; the host redirects stale bound controls with its current challenge and confirms only its own seat; a bounded 100 ms offer retry runs while unconfirmed. Regressions cover stale-challenge recovery through the host and a real viewer after same-address reseating.
  - Legacy controls are rejected and latched input cleared once an upgraded offer starts negotiation; the regression samples between the delayed legacy press and the bound response.
  - External sharing status restores sent frames per second, encode-and-send and capture-to-sent from worker completion statistics correlated with the capture instant, while retaining pickup. External release stamps wait until the published button actually clears.
  - The exact RGB probe budget is injectable; deterministic codec, transition and host tests pass an unlimited budget, while deadline behavior is checked with an explicit zero budget.
  - Retransmission cache entries are keyed by the original seat generation as well as codec capability, so a replacement viewer cannot request pictures captured before its seat.
  - Video worker shutdown waits at most 500 ms; an in-flight encode that exceeds it is detached, checked before publishing and exits when the codec returns.
  - Local verification: `cargo test -p overlan-play` passed 111 unit, 4 fidelity and 41 loopback tests; `cargo clippy -p overlan-play --all-targets -- -D warnings` and formatting are clean. Windows cross-checking was unavailable here because the build script needs `lib.exe`; the Windows-only external status path was not compiled locally.
- [x] M5. Merge upstream v0.16.0.
  - Upstream's synchronous two-stream pipeline (lower stream for weak viewers, long-term reference repair, native encoders) is the base. The video worker (`sender.rs`), its media report and the `nightly-streaming` per-viewer congestion policy were dropped; their worker-only loopback tests went with them.
  - Kept on top: the seat handshake, legacy rejection after an offer, the roster relay, seat input pulses, per-seat resend cache, and exact RGB on the main stream when every viewer of it confirmed its seat (forcing an H.264 key afterwards, 30-picture cooldown after a failed probe).
  - Nightly wire kinds moved to 0x80..0x84; upstream's 11..15 (Opus, LTR, recovery, quality) are released in v0.16.0.
