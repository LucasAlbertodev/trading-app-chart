//! Runs `bridge.test.mjs` (the bridge script against a fake Tauri) when Node is installed, and
//! checks the capability covers exactly the commands the build allows.

use std::process::Command;

#[test]
fn the_bridge_script_calls_the_commands_with_the_expected_arguments() {
    let dir = env!("CARGO_MANIFEST_DIR");
    match Command::new("node").arg(format!("{dir}/tests/bridge.test.mjs")).output() {
        Ok(out) => assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        Err(_) => eprintln!("node is not installed: bridge script test skipped"),
    }
}

#[test]
fn the_capability_grants_the_app_commands_to_the_local_address_only() {
    let cap: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{}/capabilities/bridge.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap();
    assert_eq!(cap["remote"]["urls"], serde_json::json!(["http://127.0.0.1:*/*"]));
    assert_eq!(cap["windows"], serde_json::json!(["main"]));
    let mut granted: Vec<String> = cap["permissions"].as_array().unwrap().iter().filter_map(|p| p.as_str()?.strip_prefix("allow-").map(str::to_string)).collect();
    let mut commands: Vec<String> = albertoscharts::bridge::COMMANDS.iter().map(|c| c.replace('_', "-")).collect();
    granted.sort();
    commands.sort();
    assert_eq!(granted, commands);
    assert!(cap["permissions"].as_array().unwrap().iter().all(|p| p.as_str().unwrap().starts_with("allow-") || p.as_str().unwrap().starts_with("core:event:allow-")), "no other permission");
}
