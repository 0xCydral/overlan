# overlan-tun

Virtual network devices for the Overlan engine: the `TunDevice` trait, the
operating system backends (Wintun, Linux TUN, macOS utun) and `MemoryTun`,
an in-memory device for tests. See the crate documentation (`cargo doc -p
overlan-tun --open`) for the API, threading and cancellation contract.

## Wintun on Windows

The Windows backend needs `wintun.dll`, the user-mode library of the
[Wintun](https://www.wintun.net) driver. It is **not committed** to this
repository.

1. Download the official release from <https://www.wintun.net>
   (for example `wintun-0.14.1.zip`).
2. Take `wintun/bin/amd64/wintun.dll`. It is signed by WireGuard LLC; verify
   the signature (`Get-AuthenticodeSignature wintun.dll`) before shipping.
3. Place it **next to the executable** that calls `overlan_tun::open`. The
   installer does this for `overlan-service`. The DLL is loaded from that exact
   path and never searched on `PATH` or in the working directory.

For development, set `OVERLAN_WINTUN_DLL` when running the manual tests, or
call `overlan_tun::open_with_wintun_dll`.

Creating the adapter requires administrator rights. Without them `open` fails
with `TunError::PermissionDenied`.

## Tests

```text
cargo test -p overlan-tun
```

runs the unit tests and the tests that need no privileges. Tests that create a
real interface are `#[ignore]`d; run them from an elevated shell (Windows) or
as root / with `CAP_NET_ADMIN` (Linux):

```text
cargo test -p overlan-tun --test native -- --ignored --test-threads=1
```

On Windows, `OVERLAN_WINTUN_DLL` must point at the DLL unless it sits next to
the test executable. `unprivileged_open_reports_permission_denied` must be
run from a **non-elevated** shell.
