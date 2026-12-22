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

# Fourth change: `SessionBuilder::with_never_rewind`

A lockstep game never runs a frame on a guess, so it cannot rewind, yet
dropping a player (by this PC or, through the shared connection status, by
another PC) asks GGRS to rewind to the frame after the player's last input.
With `with_never_rewind(true)` the session never does: Overlan Play's DS link
decides itself from which frame a dropped player's buttons are neutral
(`apps/overlan-play/src/session/rollback/drops.rs`), the same on every PC.

# Fifth change: only the handshake counts while synchronizing

`UdpProtocol::handle_message` ignores everything but sync requests and replies
until the handshake ends. A session that starts again on the same socket (see
the third change) still gets what the other players' earlier session sends, and
the magic number that tells the two apart is only known once the handshake is
over. An old input packet, say for frame 3000, was taken as the first one of the
new game: the input queue filled the gap from frame 0, went over its 128 entries
and failed an assert, which ended the game. A peer whose handshake ends first
sends its inputs again until they are answered, so nothing is lost.
