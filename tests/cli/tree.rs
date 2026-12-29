//! `on` through the real program, on Linux, in a tree of devices that a test makes up, with
//! a recorder in place of locking and switching off.

#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::common::{ENTRY, Home};

/// A device in the made up tree, complete as the kernel lists it.
fn plug(home: &Home, name: &str, vendor: &str, serial: &str) {
    let dir = home.usb().join(name);
    let function = dir.join(format!("{name}:1.0"));
    fs::create_dir_all(&function).unwrap();
    for (file, text) in [
        ("idVendor", vendor),
        ("idProduct", "0001"),
        ("bDeviceClass", "00"),
        ("serial", serial),
        ("manufacturer", "Maker"),
        ("product", "Thing"),
        ("bNumInterfaces", "1"),
    ] {
        fs::write(dir.join(file), format!("{text}\n")).unwrap();
    }
    fs::write(function.join("bInterfaceClass"), "03\n").unwrap();
}

fn unplug(home: &Home, name: &str) {
    fs::remove_dir_all(home.usb().join(name)).unwrap();
}

/// Settings whose commands only write what they were asked to do into a file.
fn recorder(home: &Home) -> (String, std::path::PathBuf) {
    let script = home.path("recorder.sh");
    let actions = home.path("actions.txt");
    fs::write(
        &script,
        format!("#!/bin/sh\necho \"$1\" >> '{}'\n", actions.display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let settings = home.path("settings.json");
    fs::write(
        &settings,
        format!(
            "{{\"commands\":{{\"lock\":[[\"{0}\",\"lock\"]],\"off\":[[\"{0}\",\"off\"]]}}}}",
            script.display()
        ),
    )
    .unwrap();
    (settings.display().to_string(), actions)
}

fn done(actions: &Path) -> Vec<String> {
    fs::read_to_string(actions).map_or_else(
        |_| Vec::new(),
        |text| text.lines().map(str::to_string).collect(),
    )
}

fn wait_for_an_action(actions: &Path, seconds: u64) -> bool {
    let limit = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < limit {
        if !done(actions).is_empty() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn finish(mut on: std::process::Child) {
    on.kill().unwrap();
    on.wait().unwrap();
}

#[test]
fn on_does_nothing_for_what_was_there_at_the_start_and_locks_for_a_stranger_that_comes() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let (settings, actions) = recorder(&home);
    plug(&home, "1-1", "0bda", "THERE");
    let on = home.spawn_on(&[
        "--unknown",
        "lock",
        "--rescan",
        "1",
        "--settings",
        &settings,
        "--for",
        "30",
    ]);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(done(&actions), Vec::<String>::new(), "nothing at the start");
    plug(&home, "1-2", "0bda", "NEW");
    assert!(wait_for_an_action(&actions, 10), "it did not lock");
    assert_eq!(done(&actions)[0], "lock");
    finish(on);
}

#[test]
fn on_does_nothing_during_a_pause_and_the_pause_is_the_users() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let (settings, actions) = recorder(&home);
    let on = home.spawn_on(&[
        "--unknown",
        "lock",
        "--rescan",
        "1",
        "--settings",
        &settings,
        "--for",
        "30",
    ]);
    assert_eq!(home.run(&["pause", "10m"]).code, Some(0));
    plug(&home, "1-2", "0bda", "NEW");
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(done(&actions), Vec::<String>::new(), "paused");
    finish(on);
}

#[test]
fn a_cord_that_goes_locks_and_the_first_five_minutes_do_not_switch_off() {
    let home = Home::new();
    plug(&home, "1-2", "4321", "CORD-1");
    home.write_known(&[
        ENTRY,
        r#"{"vendor":17185,"product":1,"serial":"CORD-1","name":null,"classes":[3],"hub":false,"copies":1}"#,
    ]);
    let (settings, actions) = recorder(&home);
    assert_eq!(
        home.run(&["allow-off", "--yes", "--settings", &settings])
            .code,
        Some(0)
    );
    let on = home.spawn_on(&[
        "--cord",
        "4321:0001#CORD-1",
        "off",
        "--rescan",
        "1",
        "--settings",
        &settings,
        "--for",
        "30",
    ]);
    std::thread::sleep(Duration::from_millis(1500));
    unplug(&home, "1-2");
    assert!(wait_for_an_action(&actions, 10), "it did not lock");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(done(&actions), ["lock"], "off is held back after the start");
    finish(on);
}

#[test]
fn status_says_not_guarding_when_no_device_can_be_read() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let (settings, _) = recorder(&home);
    let on = home.spawn_on(&[
        "--unknown",
        "lock",
        "--rescan",
        "1",
        "--settings",
        &settings,
        "--for",
        "30",
    ]);
    fs::remove_dir_all(home.usb()).unwrap();
    let limit = Instant::now() + Duration::from_secs(10);
    let mut status = home.run(&["status"]);
    while !status.stdout.starts_with("not guarding") && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(300));
        status = home.run(&["status"]);
    }
    assert!(
        status.stdout.starts_with("not guarding"),
        "{}",
        status.stdout
    );
    assert_eq!(status.code, Some(1));
    assert!(
        status.stdout.contains("cannot read the list"),
        "{}",
        status.stdout
    );
    finish(on);
}

#[test]
fn test_never_opens_the_door_that_status_and_pause_use() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let mut test = home.spawn(&["test", "--unknown", "lock", "--for", "3"]);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!home.state("control.json").exists());
    assert_eq!(home.run(&["status"]).code, Some(1));
    test.wait().unwrap();
}

#[test]
fn on_without_the_refusal_of_the_system_names_the_real_commands_and_runs_none_of_them() {
    let home = Home::new();
    plug(&home, "1-2", "4321", "CORD-1");
    home.write_known(&[
        ENTRY,
        r#"{"vendor":17185,"product":1,"serial":"CORD-1","name":null,"classes":[3],"hub":false,"copies":1}"#,
    ]);
    let (settings, actions) = recorder(&home);
    fs::write(
        &settings,
        format!(
            "{{\"commands\":{{\"lock\":[[\"{}\",\"lock\"]]}}}}",
            home.path("recorder.sh").display()
        ),
    )
    .unwrap();
    assert_eq!(
        home.run(&["allow-off", "--yes", "--settings", &settings])
            .code,
        Some(0)
    );
    let run = home.run_unguarded(&[
        "on",
        "--cord",
        "4321:0001#CORD-1",
        "off",
        "--rescan",
        "1",
        "--settings",
        &settings,
        "--for",
        "2",
    ]);
    let text = format!("{}{}", run.stdout, run.stderr);
    assert!(
        text.contains("poweroff"),
        "the real command of the system is named: {text}"
    );
    assert!(!text.contains("are refused here"), "{text}");
    assert_eq!(done(&actions), Vec::<String>::new(), "and nothing was done");
}
