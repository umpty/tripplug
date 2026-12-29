use crate::common::Home;

fn refused(arguments: &[&str], message: &str) {
    let run = Home::new().run(arguments);
    assert_eq!(run.code, Some(2), "{arguments:?}: {}", run.stderr);
    assert!(
        run.stderr.contains(message),
        "{arguments:?}: {}",
        run.stderr
    );
    assert_eq!(run.stdout, "");
}

#[test]
fn a_guard_needs_something_to_guard() {
    refused(&["test"], "nothing to guard");
    refused(&["on", "--for", "1"], "nothing to guard");
}

#[test]
fn an_action_is_lock_or_off() {
    refused(&["test", "--unknown", "halt"], "write lock or off");
    refused(&["test", "--unknown", "Lock"], "write lock or off");
    refused(&["test", "--cord", "1:2#s", "sleep"], "write lock or off");
}

#[test]
fn a_cord_is_a_device_and_an_action() {
    refused(&["test", "--cord", "1:2#s"], "2 values required");
    refused(&["test", "--cord", "mouse", "off"], "is not a device");
    refused(&["test", "--cord", "1:2#", "off"], "is not a device");
    refused(&["test", "--cord", "10000:2#s", "off"], "is not a device");
}

#[test]
fn a_hostile_name_is_not_repeated_as_it_is() {
    let run = Home::new().run(&["test", "--cord", "\u{1b}[2J\u{202e}x", "off"]);
    assert_eq!(run.code, Some(2));
    assert!(!run.stderr.contains('\u{1b}') && !run.stderr.contains('\u{202e}'));
}

#[test]
fn times_are_whole_seconds_within_limits() {
    for bad in ["0", "1.5", "abc", "99999999999"] {
        refused(&["watch", "--for", bad], "--for");
    }
    refused(&["watch", "--for", "-1"], "unexpected argument");
    for bad in ["0", "3601", "x"] {
        refused(&["watch", "--rescan", bad], "--rescan");
    }
}

#[test]
fn options_and_commands_are_not_matched_by_prefix() {
    refused(&["wat"], "unrecognized subcommand");
    refused(&["watch", "--f", "1"], "unexpected argument");
    refused(&["list", "--js"], "unexpected argument");
}

#[test]
fn there_is_no_command_that_deletes_wipes_or_restarts() {
    for name in [
        "wipe", "delete", "erase", "shred", "restart", "off", "lock", "sleep",
    ] {
        refused(&[name], "unrecognized subcommand");
    }
}

#[test]
fn a_pause_is_a_length_of_time_within_the_limit() {
    for bad in ["0m", "13h", "x", "10", "1.5h"] {
        refused(&["pause", bad], "is not a length of time");
    }
    refused(&["pause", "10m", "--end"], "cannot be used with");
}
