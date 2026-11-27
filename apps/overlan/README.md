# overlan

The Overlan desktop application, built with [iced](https://iced.rs) from the
components in `overlan-ui`.

The app is an unprivileged client. Everything it shows comes from the
background service (`overlan-service`) and every change it makes is a request
to that service, over the local protocol in `overlan-ipc`. It never touches
keys, sockets or the virtual adapter.

## Layout

| Path | Contents |
| --- | --- |
| `src/app.rs` | State, update loop and view dispatch |
| `src/action.rs` | What a screen can ask the application to do |
| `src/ipc.rs` | Service connection as an iced subscription: reconnection, request ids |
| `src/i18n.rs` | Typed English and Spanish catalog |
| `src/prefs.rs` | Interface preferences (language) in the user's config directory |
| `src/validate.rs`, `src/roster.rs`, `src/format.rs` | Pure helpers: input checks, member order, times and sizes |
| `src/screen/` | One module per screen |
| `examples/mock_service.rs` | A fake service for development |

Screens follow one shape: a `State`, a `Msg`, an `update` that returns an
optional `Action`, and a `view`. The application carries the `Action` out, so
screens stay plain state machines that are easy to test.

## Running against the mock service

The real service does not need to exist to work on the interface. Start the
mock in one terminal:

```text
cargo run -p overlan --example mock_service
```

It listens on `\\.\pipe\overlan-mock` on Windows and `/tmp/overlan-mock.sock`
elsewhere. Pass another endpoint as the last argument if you need one.
Then start the app in a second terminal and point it at the mock:

```powershell
$env:OVERLAN_IPC_ENDPOINT = '\\.\pipe\overlan-mock'
cargo run -p overlan
```

```sh
OVERLAN_IPC_ENDPOINT=/tmp/overlan-mock.sock cargo run -p overlan
```

The mock holds a network called "Friday LAN" with six members (online, offline,
direct, relayed, hosting), a chat history and a latency that changes every two
seconds. It answers every request: connect and disconnect, joining, hosting,
chat, and the owner tools (invites, removing members, statistics).

Pick the starting state with `--scenario`:

| Scenario | Starts as |
| --- | --- |
| `owner` (default) | Connected, as the network owner |
| `member` | Connected, as a regular member (no owner tools) |
| `disconnected` | Joined, but offline |
| `not-joined` | No network: shows the join screen |
| `removed` | Removed by the owner |
| `problem` | Connected, with a problem notice |

On the join screen, a code containing `REJECTED` or `UNREACHABLE` fails the way
the real service would; any other `OVL1-` code joins.

Without a mock (or when it stops) the app shows its "service not running" screen
and keeps retrying with a 1 to 5 second backoff.

## Environment variables

These are for development only.

| Variable | Effect |
| --- | --- |
| `OVERLAN_IPC_ENDPOINT` | Connect to this endpoint instead of the installed service |
| `OVERLAN_LANG` | Default language (`en` or `es`) when none has been chosen |
| `OVERLAN_CONFIG_DIR` | Directory for the preferences file |
| `RUST_LOG` | Log filter, for example `overlan=debug` |

The language is chosen in this order: the one picked in Settings (saved in
`ui.json` in the config directory), `OVERLAN_LANG`, the operating system
locale, English.

## Checks

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
