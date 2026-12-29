use std::fs;

use crate::common::{ENTRY, Home};

fn both(home: &Home, arguments: &[&str]) -> (crate::common::Run, crate::common::Run) {
    let mut test = vec!["test"];
    test.extend(arguments);
    test.extend(["--for", "1"]);
    let mut on = vec!["on"];
    on.extend(arguments);
    on.extend(["--for", "1"]);
    (home.run(&test), home.run(&on))
}

fn refused_alike(home: &Home, arguments: &[&str], message: &str) {
    let (test, on) = both(home, arguments);
    for run in [&test, &on] {
        assert_eq!(run.code, Some(1), "{arguments:?}: {}", run.stderr);
        assert!(
            run.stderr.contains(message),
            "{arguments:?}: {}",
            run.stderr
        );
        assert_eq!(run.stdout, "");
    }
    assert_eq!(
        test.stderr, on.stderr,
        "test shows what on does, also when on refuses"
    );
}

#[test]
fn nothing_starts_without_a_list_of_known_devices() {
    let home = Home::new();
    refused_alike(&home, &["--unknown", "lock"], "run tripplug learn first");
    home.write_known(&[]);
    refused_alike(&home, &["--unknown", "lock"], "is empty");
    assert!(!home.state("control.json").exists());
}

#[cfg(unix)]
#[test]
fn nothing_starts_when_others_can_write_to_the_list() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    home.write_known(&[ENTRY]);
    fs::set_permissions(home.known(), fs::Permissions::from_mode(0o666)).unwrap();
    refused_alike(&home, &["--unknown", "lock"], "others can write");
}

#[cfg(not(windows))]
#[test]
fn switching_off_needs_the_settings() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    refused_alike(&home, &["--unknown", "off"], "switching off is not allowed");
    refused_alike(
        &home,
        &["--cord", "1234:5678#HOME-1", "off"],
        "switching off is not allowed",
    );
    let settings = home.path("cfg/tripplug/settings.json");
    fs::write(&settings, r#"{"off":{"allowed":true,"confirmed":null}}"#).unwrap();
    refused_alike(&home, &["--unknown", "off"], "switching off is not allowed");
    fs::write(&settings, "damaged").unwrap();
    refused_alike(&home, &["--unknown", "lock"], "settings.json");
}

#[test]
fn a_cord_that_is_not_plugged_in_or_cannot_be_told_apart_is_refused_with_the_reason() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    refused_alike(
        &home,
        &["--cord", "1234:5678#HOME-1", "lock"],
        "is not plugged in",
    );
    refused_alike(&home, &["--cord", "1234:5678", "lock"], "no serial number");
    refused_alike(
        &home,
        &["--cord", "9:9#other", "lock"],
        "not on the list of known devices",
    );
    let twice = ENTRY.replace("\"copies\":1", "\"copies\":2");
    home.write_known(&[&twice]);
    refused_alike(
        &home,
        &["--cord", "1234:5678#HOME-1", "lock"],
        "look the same",
    );
}

#[test]
fn on_with_a_good_list_says_what_it_does_and_what_is_not_safe_and_leaves_signs() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let run = home.run(&["on", "--unknown", "lock", "--for", "1"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    for text in [
        "on: guarding this computer",
        "when a device that is not known, or cannot be read, appears: lock",
        "command: none: the commands of the system are refused here",
        "not safe on this machine",
    ] {
        assert!(run.stderr.contains(text), "{text}: {}", run.stderr);
    }
    assert!(
        !run.stderr.contains("switching off waits"),
        "{}",
        run.stderr
    );
    assert!(
        fs::read_to_string(home.state("tripplug.log"))
            .unwrap()
            .contains("started, pid")
    );
    assert!(
        !home.state("control.json").exists(),
        "nothing answers after it ends"
    );
    let status = home.run(&["status"]);
    assert_eq!(status.code, Some(1), "{}", status.stdout);
    assert!(status.stdout.contains("not guarding"), "{}", status.stdout);
}

#[test]
fn test_does_not_write_a_log_or_a_sign_of_life() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let run = home.run(&["test", "--unknown", "lock", "--for", "1"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(
        run.stderr
            .contains("testing: nothing is locked or switched off"),
        "{}",
        run.stderr
    );
    assert!(!home.state("tripplug.log").exists());
}

#[cfg(not(windows))]
#[test]
fn the_settings_allow_off_and_say_what_waits() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let denied = home.run(&["allow-off"]);
    assert_eq!(denied.code, Some(2), "{}", denied.stderr);
    let allowed = home.run(&["allow-off", "--yes"]);
    assert_eq!(allowed.code, Some(0), "{}", allowed.stderr);
    let run = home.run(&["on", "--unknown", "off", "--for", "1"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(
        run.stderr
            .contains("switching off waits 300 s after the start and after waking up"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("10 s before it happens"),
        "{}",
        run.stderr
    );
    let revoked = home.run(&["allow-off", "--revoke"]);
    assert_eq!(revoked.code, Some(0));
    refused_alike(&home, &["--unknown", "off"], "switching off is not allowed");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(home.path("cfg/tripplug/settings.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn status_and_pause_reach_the_on_that_runs_and_say_what_is_true() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let mut on = home.spawn_on(&["--unknown", "lock", "--for", "20"]);
    let status = home.run(&["status"]);
    assert_eq!(status.code, Some(0), "{}", status.stdout);
    assert!(status.stdout.starts_with("guarding\n"), "{}", status.stdout);
    assert!(
        status.stdout.contains(&format!("pid {}", on.id())),
        "{}",
        status.stdout
    );
    let paused = home.run(&["pause", "10m"]);
    assert_eq!(paused.code, Some(0), "{}", paused.stderr);
    assert!(paused.stderr.contains("paused until"), "{}", paused.stderr);
    let status = home.run(&["status"]);
    assert_eq!(
        status.code,
        Some(3),
        "paused is a state of its own: {}",
        status.stdout
    );
    assert!(status.stdout.starts_with("paused\n"), "{}", status.stdout);
    assert!(status.stdout.contains("paused until"), "{}", status.stdout);
    let json = home.run(&["status", "--json"]);
    let value: serde_json::Value = serde_json::from_str(json.stdout.trim()).unwrap();
    assert_eq!(
        (value["phase"].as_str(), value["guarding"].as_bool()),
        (Some("paused"), Some(false))
    );
    assert_eq!(json.code, Some(3));
    assert!(home.run(&["pause", "--end"]).stderr.contains("over"));
    assert_eq!(home.run(&["status"]).code, Some(0));
    assert!(home.run(&["pause"]).stderr.contains("not paused"));
    on.kill().unwrap();
    on.wait().unwrap();
    let after = home.run(&["status"]);
    assert_eq!(
        after.code,
        Some(1),
        "a killed on does not answer: {}",
        after.stdout
    );
    assert!(after.stdout.starts_with("not guarding"), "{}", after.stdout);
}

#[test]
fn nothing_is_paused_when_nothing_answers() {
    let home = Home::new();
    let run = home.run(&["pause", "10m"]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains("nothing was paused"), "{}", run.stderr);
    let none = home.run(&["status"]);
    assert_eq!(none.code, Some(1));
    assert!(
        none.stdout.starts_with("not guarding: nothing answers"),
        "{}",
        none.stdout
    );
}

#[cfg(not(windows))]
#[test]
fn taking_back_the_permission_reaches_the_on_that_runs() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    assert_eq!(home.run(&["allow-off", "--yes"]).code, Some(0));
    let mut on = home.spawn_on(&["--unknown", "off", "--for", "20"]);
    let before = home.run(&["status"]);
    assert!(
        before.stdout.contains("switching off is allowed"),
        "{}",
        before.stdout
    );
    let revoked = home.run(&["allow-off", "--revoke"]);
    assert_eq!(revoked.code, Some(0), "{}", revoked.stderr);
    assert!(
        revoked.stderr.contains("also for the on that runs"),
        "{}",
        revoked.stderr
    );
    let after = home.run(&["status"]);
    assert!(
        after.stdout.contains("switching off is not allowed"),
        "{}",
        after.stdout
    );
    on.kill().unwrap();
    on.wait().unwrap();
    let alone = home.run(&["allow-off", "--revoke"]);
    assert!(alone.stderr.contains("No on answered"), "{}", alone.stderr);
}

#[test]
fn a_status_that_cannot_be_trusted_is_never_taken_from_a_file() {
    let home = Home::new();
    let dir = home.state("control.json");
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    fs::write(&dir, r#"{"port":1,"token":"x"}"#).unwrap();
    let run = home.run(&["status"]);
    assert_eq!(run.code, Some(1), "{}", run.stdout);
    assert!(run.stdout.starts_with("not guarding"), "{}", run.stdout);
    fs::write(&dir, "damaged").unwrap();
    assert_eq!(home.run(&["status"]).code, Some(1));
}

#[test]
fn the_service_is_planned_and_refused_like_on() {
    let home = Home::new();
    let run = home.run(&["service", "install", "--unknown", "lock", "--dry-run"]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(
        run.stderr.contains("run tripplug learn first"),
        "{}",
        run.stderr
    );
    home.write_known(&[ENTRY]);
    let run = home.run(&[
        "service",
        "install",
        "--unknown",
        "lock",
        "--cord",
        "1234:5678",
        "lock",
        "--dry-run",
    ]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains("no serial number"), "{}", run.stderr);
    let run = home.run(&[
        "service",
        "install",
        "--unknown",
        "lock",
        "--cord",
        "1234:5678#HOME-1",
        "lock",
        "--dry-run",
    ]);
    assert_eq!(
        run.code,
        Some(0),
        "a cord that is not plugged in yet is not armed: {}",
        run.stderr
    );
    assert!(run.stdout.contains("--service"), "{}", run.stdout);
    assert!(run.stdout.contains("HOME-1"), "{}", run.stdout);
    assert!(run.stdout.contains("would run"), "{}", run.stdout);
    assert_eq!(
        run.stdout.contains("bootout"),
        cfg!(target_os = "macos"),
        "the old agent is stopped first: {}",
        run.stdout
    );
    let remove = home.run(&["service", "remove", "--dry-run"]);
    assert_eq!(remove.code, Some(0), "{}", remove.stderr);
    assert!(remove.stdout.contains("would run"), "{}", remove.stdout);
    assert!(
        remove.stdout.contains("stays:") && remove.stdout.contains("known.json"),
        "{}",
        remove.stdout
    );
    assert!(remove.stdout.contains("control.json"), "{}", remove.stdout);
    let all = home.run(&["service", "remove", "--dry-run", "--all"]);
    assert!(
        all.stdout.contains("would remove") && all.stdout.contains("known.json"),
        "{}",
        all.stdout
    );
    assert!(!all.stdout.contains("stays:"), "{}", all.stdout);
    assert!(home.known().exists(), "a dry run removes nothing");
    assert!(
        !home.path("cfg/systemd").exists() && !home.path("Library").exists(),
        "a dry run writes nothing"
    );
}

#[test]
fn a_cord_that_is_not_plugged_in_is_waited_for_by_a_service_and_refused_by_on() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let refused = home.run(&["on", "--cord", "1234:5678#HOME-1", "lock", "--for", "1"]);
    assert_eq!(refused.code, Some(1), "{}", refused.stderr);
    assert!(
        refused.stderr.contains("is not plugged in"),
        "{}",
        refused.stderr
    );
    let service = home.run(&[
        "on",
        "--service",
        "--cord",
        "1234:5678#HOME-1",
        "lock",
        "--for",
        "1",
    ]);
    assert_eq!(service.code, Some(0), "{}", service.stderr);
    assert!(
        service.stderr.contains("it is not armed until it is seen"),
        "{}",
        service.stderr
    );
}

#[test]
fn nothing_acts_when_the_lock_opens_at_once_unless_it_is_accepted() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    for arguments in [
        vec!["on", "--unknown", "lock", "--for", "1"],
        vec!["service", "install", "--unknown", "lock", "--dry-run"],
    ] {
        let run = home.run_when_the_lock_opens_at_once(&arguments);
        assert_eq!(run.code, Some(1));
        assert!(run.stderr.contains("Lock Screen"));
        assert!(
            run.stderr
                .contains("Require password after screen saver begins")
        );
        assert!(run.stderr.contains("--accept-no-password"));
    }
    let accepted = home.run_when_the_lock_opens_at_once(&[
        "on",
        "--unknown",
        "lock",
        "--for",
        "1",
        "--accept-no-password",
    ]);
    assert_eq!(accepted.code, Some(0));
    let plan = home.run_when_the_lock_opens_at_once(&[
        "service",
        "install",
        "--unknown",
        "lock",
        "--accept-no-password",
        "--dry-run",
    ]);
    assert_eq!(plan.code, Some(0));
    assert!(plan.stdout.contains("--accept-no-password"));
    let test = home.run_when_the_lock_opens_at_once(&["test", "--unknown", "lock", "--for", "1"]);
    assert_eq!(test.code, Some(0), "test never refuses for this");
    assert!(test.stderr.contains("on would refuse to start"));
    let quiet = home.run(&["test", "--unknown", "lock", "--for", "1"]);
    assert!(!quiet.stderr.contains("on would refuse"));
}

#[cfg(windows)]
#[test]
fn switching_off_is_not_offered_on_windows() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let allow = home.run(&["allow-off", "--yes"]);
    assert_eq!(allow.code, Some(1));
    assert!(allow.stderr.contains("not offered on Windows"));
    let on = home.run(&["on", "--cord", "1234:5678#HOME-1", "off", "--for", "1"]);
    assert_eq!(on.code, Some(1));
    assert!(on.stderr.contains("not offered on Windows"));
}

#[cfg(unix)]
#[test]
fn status_says_when_the_program_of_the_service_is_gone() {
    let home = Home::new();
    let (file, text) = if cfg!(target_os = "macos") {
        (
            home.path("Library/LaunchAgents/org.umpty.tripplug.plist"),
            "<plist><dict><key>ProgramArguments</key><array>\n<string>/gone/v0.1/tripplug</string>\n</array></dict></plist>\n",
        )
    } else {
        (
            home.path("cfg/systemd/user/tripplug.service"),
            "[Service]\nExecStart=\"/gone/v0.1/tripplug\" \"on\"\n",
        )
    };
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, text).unwrap();
    let status = home.run(&["status"]);
    assert_eq!(status.code, Some(1));
    assert!(status.stdout.starts_with("not guarding"));
    assert!(
        status.stdout.contains("/gone/v0.1/tripplug"),
        "{}",
        status.stdout
    );
    assert!(status.stdout.contains("is gone"), "{}", status.stdout);
    assert!(
        status.stdout.contains("tripplug service install"),
        "{}",
        status.stdout
    );
}
