# overlan-sys

Operating-system configuration that LAN games need on top of the virtual
adapter created by `overlan-tun`: interface metric, broadcast and multicast
routes, network category and firewall rules. It runs inside the privileged
service. See the crate documentation (`cargo doc -p overlan-sys --open`) for
what is changed, why, and the security reasoning.

```rust
let settings = NetworkSettings::new(tun.index().unwrap(), tun.name(), OverlayNet::new(address, 16)?)?;
let report = overlan_sys::apply(&settings)?;   // idempotent; run it after every overlan_tun::open
overlan_sys::remove(&settings)?;               // uninstall: deletes the "Overlan" firewall group
```

## Tests

```text
cargo test -p overlan-sys
```

runs the unit tests: the pure planning layer (rules, ports, subnets, diff of
the firewall state) and the parts that only read the machine (interface
lookup, routing table, firewall listing, COM rule marshalling on in-memory
rule objects). Nothing is modified.

Tests that change the system are `#[ignore]`d. Run them from an **elevated**
shell, on a machine you do not mind touching (they add and remove firewall
rules and routes):

```text
# Windows: put wintun.dll next to the test executable or set OVERLAN_WINTUN_DLL
cargo test -p overlan-sys --test system -- --ignored --nocapture

# Firewall rules only (adds then removes the real "Overlan" group)
cargo test -p overlan-sys --lib -- --ignored firewall

# Metric and routes of an existing adapter
$env:OVERLAN_TEST_IFINDEX = 12
cargo test -p overlan-sys --lib -- --ignored ip::
```

Useful checks by hand on Windows after `apply`:

```text
Get-NetFirewallRule -DisplayGroup Overlan | Format-Table DisplayName, Action, Direction
Get-NetIPInterface -InterfaceAlias Overlan -AddressFamily IPv4   # InterfaceMetric 1
Get-NetRoute -InterfaceAlias Overlan                              # 255.255.255.255/32, 224.0.0.0/4
Get-NetConnectionProfile -InterfaceAlias Overlan                  # NetworkCategory Private
```
