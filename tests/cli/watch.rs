use crate::common::Home;

#[test]
fn a_watch_ends_at_its_time_and_says_what_it_watches() {
    let run = Home::new().run(&["watch", "--for", "1", "--rescan", "1"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stderr.starts_with("watching "), "{}", run.stderr);
    for line in run.stdout.lines() {
        assert!(
            line.contains("plugged")
                || line.contains("unplugged")
                || line.contains("not readable")
                || line.contains("unreadable"),
            "{line}"
        );
    }
}

#[test]
fn list_says_when_there_is_nothing() {
    let run = Home::new().run(&["list"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    if run.stdout.is_empty() {
        assert!(run.stderr.contains("no USB devices"), "{}", run.stderr);
    }
}
