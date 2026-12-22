//! Runs the tests of the Linux management script with the rest of the suite.
#![cfg(target_os = "linux")]

use std::process::Command;

#[test]
fn the_management_script_never_leaves_the_server_stopped() {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packaging/linux/overlan-server.test.sh"
    );
    let output = Command::new("sh")
        .arg(script)
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
