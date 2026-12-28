use std::fs;

use crate::common::Home;

fn lines(text: &str) -> Vec<serde_json::Value> {
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn learn_makes_every_device_that_is_plugged_in_known() {
    let home = Home::new();
    let known = home.known();
    let known = known.to_str().unwrap();
    let learned = home.run(&["learn", "--known", known, "--json"]);
    assert_eq!(learned.code, Some(0), "{}", learned.stderr);
    assert!(
        learned.stderr.contains("devices are known now"),
        "{}",
        learned.stderr
    );
    let listed = home.run(&["list", "--known", known, "--json"]);
    assert_eq!(listed.code, Some(0), "{}", listed.stderr);
    let (learned, listed) = (lines(&learned.stdout), lines(&listed.stdout));
    assert_eq!(learned.len(), listed.len());
    for device in &listed {
        assert_eq!(device["known"], true, "{device}");
    }
}

#[test]
fn the_list_is_in_the_standard_place_and_private() {
    let home = Home::new();
    assert_eq!(home.run(&["learn"]).code, Some(0));
    let path = home.path("tripplug/known.json");
    assert!(path.exists(), "{path:?}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn without_a_list_nothing_is_marked() {
    let run = Home::new().run(&["list", "--json"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    for device in lines(&run.stdout) {
        assert_eq!(device["known"], serde_json::Value::Null);
    }
}

#[test]
fn a_test_for_unknown_devices_needs_the_list() {
    let run = Home::new().run(&["test", "--unknown", "lock", "--for", "1"]);
    assert_eq!(run.code, Some(1));
    assert!(
        run.stderr.contains("run tripplug learn first"),
        "{}",
        run.stderr
    );
    assert_eq!(run.stdout, "");
}

#[test]
fn a_list_that_cannot_be_read_stops_every_command() {
    let home = Home::new();
    let path = home.known();
    for content in [
        &b"not json"[..],
        b"{\"version\":9,\"devices\":[]}",
        b"\xff\xfe",
    ] {
        fs::write(&path, content).unwrap();
        for command in [
            &["list"][..],
            &["watch", "--for", "1"],
            &["test", "--unknown", "lock"],
        ] {
            let mut arguments = command.to_vec();
            let known = path.to_str().unwrap();
            arguments.extend(["--known", known]);
            let run = home.run(&arguments);
            assert_eq!(run.code, Some(1), "{arguments:?}: {}", run.stderr);
            assert!(run.stderr.contains("known.json"), "{}", run.stderr);
        }
        assert_eq!(fs::read(&path).unwrap(), content);
    }
}

#[test]
fn learn_does_not_run_over_a_list_it_cannot_read() {
    let home = Home::new();
    let path = home.known();
    fs::write(&path, "damaged").unwrap();
    let run = home.run(&["learn", "--known", path.to_str().unwrap()]);
    assert_eq!(run.code, Some(1));
    assert_eq!(fs::read_to_string(&path).unwrap(), "damaged");
}

#[test]
fn learn_into_a_place_that_cannot_be_written_fails_and_leaves_nothing() {
    let home = Home::new();
    fs::write(home.path("file"), "").unwrap();
    let place = home.path("file/known.json");
    let run = home.run(&["learn", "--known", place.to_str().unwrap()]);
    assert_eq!(run.code, Some(1));
    assert!(run.stderr.contains("known.json"));
}
