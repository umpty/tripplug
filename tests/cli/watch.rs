use crate::common::Home;

#[test]
fn a_watch_ends_at_its_time_and_says_what_it_watches() {
    let run = Home::new().run(&["watch", "--for", "1", "--rescan", "1"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stderr.starts_with("watching "), "{}", run.stderr);
    for line in run.stdout.lines() {
        assert!(
            line.contains("plugged") || line.contains("unplugged"),
            "{line}"
        );
    }
}

#[test]
fn a_test_says_that_it_does_nothing_and_what_it_would_do() {
    let home = Home::new();
    let known = home.known();
    let known = known.to_str().unwrap();
    assert_eq!(home.run(&["learn", "--known", known]).code, Some(0));
    let run = home.run(&[
        "test",
        "--known",
        known,
        "--unknown",
        "lock",
        "--cord",
        "ffff:fffe",
        "off",
        "--for",
        "1",
    ]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    for text in [
        "testing: nothing is locked or switched off",
        "an unknown device would: lock",
        "when ffff:fffe goes it would: off (it is not plugged in now)",
    ] {
        assert!(run.stderr.contains(text), "{text}: {}", run.stderr);
    }
}
