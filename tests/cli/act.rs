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
    assert!(!home.state("state.json").exists());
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
    let state = fs::read_to_string(home.state("state.json")).unwrap();
    assert!(state.contains("\"pid\""), "{state}");
    assert!(
        fs::read_to_string(home.state("tripplug.log"))
            .unwrap()
            .contains("started, pid")
    );
    let status = home.run(&["status"]);
    assert_eq!(status.code, Some(1), "{}", status.stdout);
    assert!(status.stdout.contains("not running"), "{}", status.stdout);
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
fn a_pause_has_an_end_and_status_says_so() {
    let home = Home::new();
    assert!(home.run(&["pause"]).stderr.contains("not paused"));
    let run = home.run(&["pause", "10m"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stderr.contains("paused until"), "{}", run.stderr);
    assert!(home.run(&["pause"]).stderr.contains("paused until"));
    assert!(home.run(&["status"]).stdout.contains("paused until"));
    assert!(home.run(&["pause", "--end"]).stderr.contains("over"));
    assert!(home.run(&["pause"]).stderr.contains("not paused"));
}

#[test]
fn status_asks_the_system_and_says_what_it_found() {
    let home = Home::new();
    let none = home.run(&["status"]);
    assert_eq!(none.code, Some(1));
    assert!(
        none.stdout.contains("not running: on has not been started"),
        "{}",
        none.stdout
    );
    let state = home.state("state.json");
    fs::create_dir_all(state.parent().unwrap()).unwrap();
    let dead = u32::MAX - 1;
    fs::write(
        &state,
        format!(r#"{{"pid":{dead},"started":1,"seen":1,"blind":false,"rescan":10,"rules":"x"}}"#),
    )
    .unwrap();
    let gone = home.run(&["status", "--json"]);
    assert_eq!(gone.code, Some(1), "{}", gone.stdout);
    let value: serde_json::Value = serde_json::from_str(gone.stdout.trim()).unwrap();
    assert_eq!(value["running"], false);
    assert!(
        value["status"].as_str().unwrap().contains("no process"),
        "{value}"
    );
    fs::write(&state, "damaged").unwrap();
    assert_eq!(home.run(&["status"]).code, Some(1));
}
