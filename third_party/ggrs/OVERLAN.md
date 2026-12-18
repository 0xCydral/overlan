# GGRS 0.13.0, patched

The crates.io release of GGRS 0.13.0 with one change in
`src/sessions/p2p_session.rs` (`disconnect_player_at_frame`):

```diff
-if self.sync_layer.current_frame() > last_frame {
+if self.sync_layer.current_frame() > last_frame + 1 {
```

When a player is dropped, GGRS rewinds to the frame after their last input
to replay the frames that ran on a guess of their buttons. When the game
stands exactly at that frame (always so in Overlan Play's lockstep mode,
which never runs a frame early), no frame ran on a guess, but the old
condition still asked to rewind to the current frame, which fails an assert
in `SyncLayer::load_frame` and crashes the game (seen with the DS pair when
the other PC went silent for 8 s).

Examples, docs and the logo were left out. Drop this copy once a GGRS
release carries the fix.

# Second change: `UdpNonBlockingSocket::socket`

A getter for the underlying `UdpSocket`, so Overlan Play can set the DSCP of
the game inputs it sends (`apps/overlan-play/src/net_priority.rs`).

# Third change: `UdpNonBlockingSocket::from_socket`

Wraps an already bound `UdpSocket` (a `try_clone` of an earlier session's), so
a session that starts again from a saved state (a player came back, see
`apps/overlan-play/src/session/rollback/resume.rs`) keeps the UDP port the
other players know.
