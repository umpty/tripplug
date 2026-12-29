use crate::common::Home;

#[test]
fn prints_the_version() {
    let run = Home::new().run(&["--version"]);
    assert_eq!(
        run.stdout,
        format!("tripplug {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(run.code, Some(0));
}

#[test]
fn help_names_the_exit_codes_and_an_example() {
    let home = Home::new();
    let program = home.run(&["--help"]);
    assert_eq!(program.code, Some(0));
    for text in [
        "Exit codes:",
        "  0 ",
        "  1 ",
        "  2 ",
        "Examples:",
        "tripplug learn",
        "Nothing is ever deleted, wiped or overwritten",
    ] {
        assert!(program.stdout.contains(text), "{text}: {}", program.stdout);
    }
    for command in ["list", "learn", "watch", "test"] {
        let run = home.run(&[command, "--help"]);
        assert_eq!(run.code, Some(0), "{command}");
        assert!(run.stdout.contains("Example:"), "{command}: {}", run.stdout);
        assert!(run.stdout.contains("Usage:"), "{command}");
    }
}

#[test]
fn help_text_does_not_run_over_the_width() {
    let home = Home::new();
    for command in ["list", "learn", "watch", "test"] {
        let run = home.run(&[command, "--help"]);
        for line in run.stdout.lines() {
            assert!(line.chars().count() <= 80, "{command}: {line}");
        }
    }
}

#[test]
fn the_test_command_says_it_does_nothing() {
    let test = Home::new().run(&["test", "--help"]);
    assert!(
        test.stdout
            .contains("Nothing is\nlocked, switched off or changed."),
        "{}",
        test.stdout
    );
}

#[test]
fn no_arguments_is_a_usage_error_with_the_usage_line() {
    let run = Home::new().run(&[]);
    assert_eq!(run.code, Some(2));
    assert!(run.stderr.contains("Usage:"), "{}", run.stderr);
}

#[test]
fn prints_completions_and_a_manual_page() {
    let home = Home::new();
    for (arguments, expected) in [
        (&["completions", "bash"][..], "--cord"),
        (&["completions", "zsh"], "--cord"),
        (&["completions", "fish"], "cord"),
        (&["man"], "tripplug"),
    ] {
        let run = home.run(arguments);
        assert_eq!((run.code, run.stderr.as_str()), (Some(0), ""));
        assert!(run.stdout.contains(expected), "{arguments:?}");
    }
}

#[test]
fn the_help_command_of_the_readme_describes_a_command() {
    let run = Home::new().run(&["help", "list"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(run.stdout.contains("known"), "{}", run.stdout);
}
