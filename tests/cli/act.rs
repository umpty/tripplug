use crate::common::{ENTRY, Home};

fn refused(home: &Home, arguments: &[&str], message: &str) {
    let mut test = vec!["test"];
    test.extend(arguments);
    test.extend(["--for", "1"]);
    let run = home.run(&test);
    assert_eq!(run.code, Some(1), "{arguments:?}: {}", run.stderr);
    assert!(
        run.stderr.contains(message),
        "{arguments:?}: {}",
        run.stderr
    );
    assert_eq!(run.stdout, "");
}

#[test]
fn nothing_starts_without_a_list_of_known_devices() {
    let home = Home::new();
    refused(&home, &["--unknown", "lock"], "run tripplug learn first");
    home.write_known(&[]);
    refused(&home, &["--unknown", "lock"], "is empty");
}

#[cfg(unix)]
#[test]
fn nothing_starts_when_others_can_write_to_the_list() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    home.write_known(&[ENTRY]);
    fs::set_permissions(home.known(), fs::Permissions::from_mode(0o666)).unwrap();
    refused(&home, &["--unknown", "lock"], "others can write");
}

#[test]
fn a_cord_that_is_not_plugged_in_or_cannot_be_told_apart_is_refused_with_the_reason() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    refused(
        &home,
        &["--cord", "1234:5678#HOME-1", "lock"],
        "is not plugged in",
    );
    refused(&home, &["--cord", "1234:5678", "lock"], "no serial number");
    refused(
        &home,
        &["--cord", "9:9#other", "lock"],
        "not on the list of known devices",
    );
    let twice = ENTRY.replace("\"copies\":1", "\"copies\":2");
    home.write_known(&[&twice]);
    refused(
        &home,
        &["--cord", "1234:5678#HOME-1", "lock"],
        "look the same",
    );
}

#[test]
fn a_test_with_a_good_list_says_what_it_would_do_and_does_nothing() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let run = home.run(&["test", "--unknown", "lock", "--for", "1"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    for text in [
        "testing: nothing is locked or switched off",
        "when a device that is not known, or cannot be read, appears: lock",
    ] {
        assert!(run.stderr.contains(text), "{text}: {}", run.stderr);
    }
    let off = home.run(&["test", "--unknown", "off", "--for", "1"]);
    assert!(
        off.stderr
            .contains("switching off waits 300 s after the start and after waking up"),
        "{}",
        off.stderr
    );
}
