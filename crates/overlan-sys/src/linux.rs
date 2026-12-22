//! Linux backend: routes through `ip` and, when it is active, `ufw`.
//!
//! The commands are started directly (never through a shell) from fixed
//! system paths, with arguments that are typed values or validated interface
//! names, so nothing a peer or a user controls can reach a command line.
//! Linux has no stable, dependency-free API for these two jobs; shelling out
//! to the distribution's tools keeps the crate free of `unsafe` and of a
//! netlink stack, and the service runs as root anyway.

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use crate::plan::{
    OVERLAY_ROUTES, UfwRule, parse_route_metric, ufw_rules, ufw_skipped_existing_rule, ufw_status_is_active,
};
use crate::settings::{Subnet, validate_linux_ifname};
use crate::{AppliedReport, NetworkSettings, Outcome, Step, SysError};

/// Where `ip` is looked for, in order.
const IP_PATHS: [&str; 4] = ["/usr/sbin/ip", "/sbin/ip", "/usr/bin/ip", "/bin/ip"];
/// Where `ufw` is looked for, in order.
const UFW_PATHS: [&str; 2] = ["/usr/sbin/ufw", "/sbin/ufw"];
/// The longest stretch of a tool's error output kept in an error message.
const MAX_MESSAGE_LEN: usize = 300;

/// Starts a tool and returns what it printed: [`run`], or a fake in tests.
type Runner<'a> = &'a dyn Fn(&str, &[String]) -> Result<Output, SysError>;

/// Applies the Linux configuration. See the crate documentation.
pub(crate) fn apply(settings: &NetworkSettings) -> Result<AppliedReport, SysError> {
    let interface = check_interface(settings)?;
    configure(settings, interface, find(&UFW_PATHS), find(&IP_PATHS), &run)
}

/// [`apply`] once the interface is known to exist, with the tools found on
/// this system.
fn configure(
    settings: &NetworkSettings,
    interface: &str,
    ufw: Option<&str>,
    ip: Option<&str>,
    run: Runner<'_>,
) -> Result<AppliedReport, SysError> {
    let mut report = AppliedReport::default();

    let mut failed = None;

    // Rules first, for the same reason as on Windows.
    report.record(&mut failed, Step::Firewall, apply_firewall(settings, ufw, run));
    report.record(&mut failed, Step::Routes, apply_routes(interface, ip, run));
    if let Some(error) = failed {
        return Err(error);
    }

    tracing::info!(
        interface,
        changed = report.changed(),
        "applied Linux network configuration"
    );
    Ok(report)
}

/// The `ufw` rules are bound to the interface, so they cannot be removed
/// without [`NetworkSettings`]: use [`remove`].
#[allow(clippy::unnecessary_wraps)] // same signature as the real backends
pub(crate) fn remove_firewall_rules() -> Result<(), SysError> {
    Err(SysError::Unsupported)
}

/// Deletes the `ufw` rules and the routes that [`apply`] added. Missing rules
/// and routes are fine.
pub(crate) fn remove(settings: &NetworkSettings) -> Result<(), SysError> {
    validate_linux_ifname(&settings.interface_alias)?;
    let interface = settings.interface_alias.as_str();

    if let Some(ufw) = find(&UFW_PATHS) {
        for rule in ufw_rules(settings) {
            let output = run(ufw, &rule.delete_args())?;
            let text = text_of(&output);
            if !output.status.success() && !text.contains("Could not delete non-existent rule") {
                return Err(failure("ufw", &output));
            }
        }
    }
    if let Some(ip) = find(&IP_PATHS) {
        for prefix in OVERLAY_ROUTES {
            let args = route_args("del", prefix, interface);
            let output = run(ip, &args)?;
            let text = text_of(&output);
            let gone = text.contains("No such process")
                || text.contains("Cannot find device")
                || text.contains("No such device");
            if !output.status.success() && !gone {
                return Err(failure("ip", &output));
            }
        }
    }
    Ok(())
}

/// Validates the name and checks that the interface exists with the index
/// the caller expects. Returns the validated name.
fn check_interface(settings: &NetworkSettings) -> Result<&str, SysError> {
    let name = settings.interface_alias.as_str();
    validate_linux_ifname(name)?;
    let index = settings.interface_index;
    match fs::read_to_string(Path::new("/sys/class/net").join(name).join("ifindex")) {
        Ok(text) if text.trim().parse() == Ok(index) => Ok(name),
        Ok(_) => Err(match name_of_index(index) {
            Some(actual) => SysError::InterfaceNameMismatch {
                index,
                expected: name.to_owned(),
                actual,
            },
            None => SysError::InterfaceNotFound { index },
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(SysError::InterfaceNotFound { index }),
        Err(error) => Err(SysError::System {
            context: "reading the interface index",
            code: error.raw_os_error().unwrap_or(-1),
            message: error.to_string(),
        }),
    }
}

/// The name of the interface with the given index.
fn name_of_index(index: u32) -> Option<String> {
    fs::read_dir("/sys/class/net").ok()?.flatten().find_map(|entry| {
        let value = fs::read_to_string(entry.path().join("ifindex")).ok()?;
        (value.trim().parse() == Ok(index)).then(|| entry.file_name().to_string_lossy().into_owned())
    })
}

fn apply_firewall(
    settings: &NetworkSettings,
    ufw: Option<&str>,
    run: Runner<'_>,
) -> Result<Outcome, SysError> {
    let Some(ufw) = ufw else {
        return Ok(Outcome::Skipped("ufw is not installed".to_owned()));
    };
    let status = run(ufw, &["status".to_owned()])?;
    if !status.status.success() {
        return Err(failure("ufw", &status));
    }
    if !ufw_status_is_active(&String::from_utf8_lossy(&status.stdout)) {
        return Ok(Outcome::Skipped("ufw is not active".to_owned()));
    }
    let mut changed = false;
    for rule in ufw_rules(settings) {
        changed |= add_ufw_rule(ufw, &rule, run)?;
    }
    Ok(if changed {
        Outcome::Changed
    } else {
        Outcome::Unchanged
    })
}

/// Adds one `ufw` rule. Returns whether the rule was new.
fn add_ufw_rule(ufw: &str, rule: &UfwRule, run: Runner<'_>) -> Result<bool, SysError> {
    let mut output = run(ufw, &rule.add_args())?;
    if !output.status.success() && text_of(&output).contains("Invalid position") {
        // There is no rule to go before. `ufw prepend` covers both cases, but
        // only since ufw 0.36.
        output = run(ufw, &rule.words())?;
    }
    if !output.status.success() {
        return Err(failure("ufw", &output));
    }
    Ok(!ufw_skipped_existing_rule(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

fn apply_routes(interface: &str, ip: Option<&str>, run: Runner<'_>) -> Result<Outcome, SysError> {
    let ip = ip.ok_or_else(|| SysError::Spawn {
        program: "ip".to_owned(),
        source: io::Error::new(io::ErrorKind::NotFound, "iproute2 is not installed"),
    })?;
    let mut changed = false;
    for prefix in OVERLAY_ROUTES {
        let show = run(
            ip,
            &[
                "-4".to_owned(),
                "route".to_owned(),
                "show".to_owned(),
                "to".to_owned(),
                "exact".to_owned(),
                prefix.to_string(),
                "dev".to_owned(),
                interface.to_owned(),
            ],
        )?;
        if !show.status.success() {
            return Err(failure("ip", &show));
        }
        let present = String::from_utf8_lossy(&show.stdout)
            .lines()
            .any(|line| !line.trim().is_empty() && parse_route_metric(line) == 0);
        if present {
            continue;
        }
        // Not `replace`: it would delete the equal route of another interface.
        let output = run(ip, &route_args("prepend", prefix, interface))?;
        if !output.status.success() {
            return Err(failure("ip", &output));
        }
        changed = true;
    }
    Ok(if changed {
        Outcome::Changed
    } else {
        Outcome::Unchanged
    })
}

/// `ip -4 route <verb> <prefix> dev <interface> metric 0`.
fn route_args(verb: &str, prefix: Subnet, interface: &str) -> Vec<String> {
    vec![
        "-4".to_owned(),
        "route".to_owned(),
        verb.to_owned(),
        prefix.to_string(),
        "dev".to_owned(),
        interface.to_owned(),
        "metric".to_owned(),
        "0".to_owned(),
    ]
}

/// The first existing path of `candidates`.
fn find(candidates: &[&'static str]) -> Option<&'static str> {
    candidates.iter().copied().find(|path| Path::new(path).is_file())
}

/// Runs `program` with the given arguments, in the C locale so its messages
/// can be recognised, without a terminal and without a shell.
fn run(program: &str, args: &[String]) -> Result<Output, SysError> {
    Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|source| SysError::Spawn {
            program: program.to_owned(),
            source,
        })
}

/// Everything a tool printed, for matching known messages.
fn text_of(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Turns a failed tool run into an error.
fn failure(context: &'static str, output: &Output) -> SysError {
    let text = text_of(output);
    if text.contains("Operation not permitted")
        || text.contains("need to be root")
        || text.contains("Permission denied")
    {
        return SysError::PermissionDenied;
    }
    let message: String = text.trim().chars().take(MAX_MESSAGE_LEN).collect();
    SysError::System {
        context,
        code: output.status.code().unwrap_or(-1),
        message,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use std::cell::RefCell;
    use std::net::Ipv4Addr;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    use super::*;
    use crate::plan::{BROADCAST_ROUTE, MULTICAST_ROUTE};
    use crate::settings::OverlayNet;

    #[test]
    fn route_commands() {
        assert_eq!(
            route_args("prepend", BROADCAST_ROUTE, "overlan").join(" "),
            "-4 route prepend 255.255.255.255/32 dev overlan metric 0"
        );
        assert_eq!(
            route_args("del", MULTICAST_ROUTE, "tun0").join(" "),
            "-4 route del 224.0.0.0/4 dev tun0 metric 0"
        );
    }

    #[test]
    fn rejects_dangerous_interface_names_before_running_anything() {
        let overlay = OverlayNet::new(Ipv4Addr::new(10, 88, 0, 23), 16).unwrap();
        let settings = NetworkSettings::new(2, "--help", overlay).unwrap();
        assert!(matches!(apply(&settings), Err(SysError::InvalidSettings(_))));
        assert!(matches!(remove(&settings), Err(SysError::InvalidSettings(_))));
    }

    #[test]
    fn the_loopback_interface_is_found_by_index() {
        // `lo` is always interface 1 on Linux. Read-only.
        assert_eq!(name_of_index(1).as_deref(), Some("lo"));
        let overlay = OverlayNet::new(Ipv4Addr::new(10, 88, 0, 23), 16).unwrap();
        let wrong_index = NetworkSettings::new(7777, "lo", overlay).unwrap();
        assert!(matches!(
            check_interface(&wrong_index),
            Err(SysError::InterfaceNameMismatch { .. } | SysError::InterfaceNotFound { .. })
        ));
        let missing = NetworkSettings::new(1, "does-not-exist", overlay).unwrap();
        assert!(matches!(
            check_interface(&missing),
            Err(SysError::InterfaceNotFound { index: 1 })
        ));
        let right = NetworkSettings::new(1, "lo", overlay).unwrap();
        assert_eq!(check_interface(&right).unwrap(), "lo");
    }

    /// `ufw` and `ip` as `ufw` 0.36.2 and Linux 6.8 behave, on lists in memory.
    #[derive(Default)]
    struct FakeSystem {
        /// The `ufw` rules, first match first.
        rules: RefCell<Vec<String>>,
        /// The routes as `(prefix, device)`, best first; all have metric 0.
        routes: RefCell<Vec<(String, String)>>,
        /// `ufw` commands containing this text fail.
        broken_ufw: Option<&'static str>,
    }

    impl FakeSystem {
        fn apply(&self) -> Result<AppliedReport, SysError> {
            let overlay = OverlayNet::new(Ipv4Addr::new(10, 88, 0, 23), 16).unwrap();
            let settings = NetworkSettings::new(9, "Overlan", overlay).unwrap();
            configure(&settings, "Overlan", Some("ufw"), Some("ip"), &|program, args| {
                let (code, text) = match program {
                    "ufw" => self.ufw(args),
                    "ip" => self.ip(args),
                    other => panic!("unexpected program {other}"),
                };
                let (stdout, stderr) = if code == 0 { (text, "") } else { ("", text) };
                Ok(Output {
                    status: ExitStatus::from_raw(code << 8),
                    stdout: stdout.into(),
                    stderr: stderr.into(),
                })
            })
        }

        fn ufw(&self, args: &[String]) -> (i32, &'static str) {
            let command = args.join(" ");
            let mut rules = self.rules.borrow_mut();
            if command == "status" {
                return (0, "Status: active");
            }
            if self.broken_ufw.is_some_and(|text| command.contains(text)) {
                return (1, "ERROR: problem running ufw-init");
            }
            let (rule, at) = match command.strip_prefix("insert 1 ") {
                Some(_) if rules.is_empty() => return (1, "ERROR: Invalid position '1'"),
                Some(rule) => (rule.to_owned(), 0),
                None => (command, rules.len()),
            };
            if rules.contains(&rule) {
                return (0, "Skipping adding existing rule");
            }
            rules.insert(at, rule);
            (0, "Rule added")
        }

        fn ip(&self, args: &[String]) -> (i32, &'static str) {
            let args: Vec<_> = args.iter().map(String::as_str).collect();
            let mut routes = self.routes.borrow_mut();
            match args[..] {
                ["-4", "route", "show", "to", "exact", prefix, "dev", device] => {
                    let present = routes.iter().any(|(p, d)| p == prefix && d == device);
                    (0, if present { "route scope link" } else { "" })
                }
                ["-4", "route", verb, prefix, "dev", device, "metric", "0"] => {
                    let first = routes.iter().position(|(p, _)| p == prefix);
                    if let ("replace", Some(first)) = (verb, first) {
                        routes.remove(first);
                    } else {
                        assert!(matches!(verb, "replace" | "prepend"), "{verb}");
                    }
                    routes.insert(first.unwrap_or(0), (prefix.to_owned(), device.to_owned()));
                    (0, "")
                }
                _ => panic!("unexpected ip command {args:?}"),
            }
        }

        fn rules(&self) -> Vec<String> {
            self.rules.borrow().clone()
        }

        fn devices(&self, prefix: Subnet) -> Vec<String> {
            let routes = self.routes.borrow();
            let same = routes.iter().filter(|(p, _)| *p == prefix.to_string());
            same.map(|(_, device)| device.clone()).collect()
        }
    }

    const DENY_TCP: &str =
        "deny in on Overlan proto tcp from 10.88.0.0/16 to any port 22,135,139,445,3389,5985,5986";
    const DENY_UDP: &str = "deny in on Overlan proto udp from 10.88.0.0/16 to any port 137,138,3389";
    const ALLOW: &str = "allow in on Overlan from 10.88.0.0/16";

    #[test]
    fn ufw_without_any_rule_is_configured() {
        let system = FakeSystem::default();
        assert!(system.apply().unwrap().changed());
        assert_eq!(system.rules(), [DENY_UDP, DENY_TCP, ALLOW]);
        assert_eq!(system.devices(BROADCAST_ROUTE), ["Overlan"]);
        assert_eq!(system.devices(MULTICAST_ROUTE), ["Overlan"]);
        assert!(!system.apply().unwrap().changed());
        assert_eq!(system.rules().len(), 3);
    }

    #[test]
    fn denies_go_before_the_rules_the_user_already_has() {
        let system = FakeSystem::default();
        system.rules.borrow_mut().push("allow 22/tcp".to_owned());
        assert!(system.apply().unwrap().changed());
        assert_eq!(system.rules(), [DENY_UDP, DENY_TCP, "allow 22/tcp", ALLOW]);
    }

    #[test]
    fn a_failed_firewall_step_is_reported_and_leaves_the_routes_applied() {
        let system = FakeSystem {
            broken_ufw: Some("proto udp"),
            ..FakeSystem::default()
        };
        system.rules.borrow_mut().push("allow 22/tcp".to_owned());
        let error = system.apply().unwrap_err();
        assert!(
            matches!(error, SysError::System { context: "ufw", .. }),
            "{error}"
        );
        assert_eq!(system.devices(BROADCAST_ROUTE), ["Overlan"]);
        assert_eq!(system.devices(MULTICAST_ROUTE), ["Overlan"]);
        // Peers are never let in without every deny rule.
        assert_eq!(system.rules(), [DENY_TCP, "allow 22/tcp"]);
    }

    #[test]
    fn the_route_of_another_interface_survives() {
        let system = FakeSystem::default();
        let other = (MULTICAST_ROUTE.to_string(), "eth0".to_owned());
        system.rules.borrow_mut().push("allow 22/tcp".to_owned());
        system.routes.borrow_mut().push(other);
        system.apply().unwrap();
        assert_eq!(system.devices(MULTICAST_ROUTE), ["Overlan", "eth0"]);
    }

    /// Changes real routes and `ufw` rules: needs root and an existing
    /// interface. Run with `OVERLAN_TEST_IFNAME=<name> OVERLAN_TEST_IFINDEX=<index>`.
    #[test]
    #[ignore = "modifies the system: needs root and OVERLAN_TEST_IFNAME/OVERLAN_TEST_IFINDEX"]
    fn applies_and_removes_on_a_real_interface() {
        let name = std::env::var("OVERLAN_TEST_IFNAME").unwrap();
        let index: u32 = std::env::var("OVERLAN_TEST_IFINDEX").unwrap().parse().unwrap();
        let overlay = OverlayNet::new(Ipv4Addr::new(10, 88, 0, 23), 16).unwrap();
        let settings = NetworkSettings::new(index, name, overlay).unwrap();
        apply(&settings).unwrap();
        assert!(!apply(&settings).unwrap().changed());
        remove(&settings).unwrap();
        remove(&settings).unwrap();
    }
}
