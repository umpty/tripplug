use std::fs;

use crate::common::{ENTRY, Home};

fn lines(text: &str) -> Vec<serde_json::Value> {
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn learn_makes_every_device_that_is_plugged_in_known() {
    let home = Home::new();
    let learned = home.run(&["learn", "--json"]);
    assert_eq!(learned.code, Some(0), "{}", learned.stderr);
    assert!(learned.stderr.contains("known now"), "{}", learned.stderr);
    let listed = home.run(&["list", "--json"]);
    assert_eq!(listed.code, Some(0), "{}", listed.stderr);
    let (learned, listed) = (lines(&learned.stdout), lines(&listed.stdout));
    assert_eq!(learned.len(), listed.len());
    for device in listed.iter().filter(|device| device["readable"] != false) {
        let own_controller = device["role"] == "controller";
        assert_eq!(device["known"], !own_controller, "{device}");
    }
}

#[test]
fn the_list_is_in_the_standard_place_and_private() {
    let home = Home::new();
    assert_eq!(home.run(&["learn"]).code, Some(0));
    let path = home.known();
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
        if device["readable"] != false {
            assert_eq!(device["known"], serde_json::Value::Null);
        }
    }
}

#[test]
fn learn_replaces_the_list_names_what_falls_out_and_keeps_the_old_one() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let before = fs::read_to_string(home.known()).unwrap();
    let run = home.run(&["learn", "--json"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(
        run.stderr.contains("no longer known: 1234:5678#HOME-1"),
        "{}",
        run.stderr
    );
    let old = home.known().with_file_name("known.json.old");
    assert_eq!(fs::read_to_string(old).unwrap(), before);
    assert!(!fs::read_to_string(home.known()).unwrap().contains("HOME-1"));
}

#[test]
fn learn_add_keeps_what_was_there() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let run = home.run(&["learn", "--add"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stderr.contains("of them new"), "{}", run.stderr);
    assert!(!run.stderr.contains("no longer known"), "{}", run.stderr);
    assert!(fs::read_to_string(home.known()).unwrap().contains("HOME-1"));
}

#[test]
fn learn_checks_a_cord_and_writes_nothing_when_it_is_no_good() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let before = fs::read_to_string(home.known()).unwrap();
    for cord in ["1234:5678", "1234:5678#HOME-1", "9:9#nothing"] {
        let run = home.run(&["learn", "--add", "--cord", cord]);
        assert_eq!(run.code, Some(1), "{cord}: {}", run.stderr);
        assert!(run.stderr.contains("Nothing was written"), "{}", run.stderr);
        assert_eq!(fs::read_to_string(home.known()).unwrap(), before);
    }
    let run = home.run(&["learn", "--cord", "zz"]);
    assert_eq!(run.code, Some(2));
}

#[cfg(unix)]
#[test]
fn learn_through_a_link_keeps_the_link() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let real = home.path("real.json");
    fs::rename(home.known(), &real).unwrap();
    std::os::unix::fs::symlink(&real, home.known()).unwrap();
    let run = home.run(&["learn", "--add"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(
        fs::symlink_metadata(home.known())
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(fs::read_to_string(&real).unwrap().contains("HOME-1"));
}

#[test]
fn a_list_that_cannot_be_used_stops_every_command_and_is_not_written_over() {
    let home = Home::new();
    let path = home.known();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let entry_with = |old: &str, new: &str| ENTRY.replace(old, new);
    let bad: Vec<Vec<u8>> = vec![
        b"not json".to_vec(),
        b"{\"version\":9,\"devices\":[]}".to_vec(),
        b"\xff\xfe".to_vec(),
        format!(
            "{{\"version\":1,\"devices\":[{}]}}",
            entry_with("serial", "Serial")
        )
        .into_bytes(),
        format!(
            "{{\"version\":1,\"devices\":[{}]}}",
            entry_with("\"HOME-1\"", "\"\"")
        )
        .into_bytes(),
        format!("{{\"version\":1,\"unknown\":\"off\",\"devices\":[{ENTRY}]}}").into_bytes(),
    ];
    for content in bad {
        fs::write(&path, &content).unwrap();
        let known = path.to_str().unwrap();
        for arguments in [
            vec!["list", "--known", known],
            vec!["learn", "--known", known],
            vec!["watch", "--for", "1", "--known", known],
            vec!["test", "--unknown", "lock", "--for", "1", "--known", known],
            vec!["on", "--unknown", "lock", "--for", "1", "--known", known],
        ] {
            let run = home.run(&arguments);
            assert_eq!(run.code, Some(1), "{arguments:?}: {}", run.stderr);
            assert!(run.stderr.contains("known.json"), "{}", run.stderr);
        }
        assert_eq!(fs::read(&path).unwrap(), content);
    }
}

#[test]
fn a_list_that_cannot_be_kept_is_an_error_and_learn_does_not_say_it_is_done() {
    let home = Home::new();
    home.write_known(&[ENTRY]);
    fs::create_dir(home.known().with_file_name("known.json.old")).unwrap();
    let run = home.run(&["learn"]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains("known.json"), "{}", run.stderr);
    assert!(!run.stderr.contains("known now"), "{}", run.stderr);
    assert!(fs::read_to_string(home.known()).unwrap().contains("HOME-1"));
}

#[cfg(unix)]
#[test]
fn a_list_that_cannot_be_written_is_an_error_and_learn_does_not_say_it_is_done() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    home.write_known(&[ENTRY]);
    let directory = home.known().parent().unwrap().to_path_buf();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o500)).unwrap();
    let cannot = fs::File::create(directory.join("probe")).is_err();
    let run = home.run(&["learn"]);
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    if cannot {
        assert_eq!(run.code, Some(1), "{}", run.stderr);
        assert!(run.stderr.contains("known.json"), "{}", run.stderr);
        assert!(!run.stderr.contains("known now"), "{}", run.stderr);
    }
}
