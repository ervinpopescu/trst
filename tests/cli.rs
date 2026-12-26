use std::process::Command;

/// Runs the real program with an empty user profile and an unreachable keyring service.
/// Test only commands that exit while the arguments are parsed: later steps use the keyring,
/// and only D-Bus is blocked, not the other keyring backends. Test other commands in
/// `src/cli/tests.rs`, where the keyring is a fake.
fn trst(args: &[&str]) -> std::process::Output {
    let profile = tempfile::tempdir().expect("temporary user profile");
    Command::new(env!("CARGO_BIN_EXE_trst"))
        .args(args)
        .env("HOME", profile.path())
        .env("XDG_CONFIG_HOME", profile.path().join("config"))
        .env("XDG_DATA_HOME", profile.path().join("data"))
        .env("XDG_CACHE_HOME", profile.path().join("cache"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
        .output()
        .expect("run trst binary")
}

#[test]
fn help_is_a_successful_end_user_command() {
    let output = trst(&["--help"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("Transmission remote TUI"));
    assert!(stdout.contains("Usage: trst [HOST[:PORT]] [OPTIONS]"));
    assert!(stdout.contains("--clear-auth"));
}

#[test]
fn missing_url_value_reports_actionable_error() {
    let output = trst(&["--url"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        "error: --url requires a value"
    );
}

#[test]
fn missing_credential_value_reports_actionable_error() {
    for option in [
        "--username",
        "--password",
        "--username --clear-auth",
        "--password --clear-auth",
    ] {
        let args = option.split_whitespace().collect::<Vec<_>>();
        let output = trst(&args);
        assert_eq!(output.status.code(), Some(1), "args: {option}");
        assert!(output.stdout.is_empty(), "args: {option}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains("requires a value"),
            "args: {option}: {stderr}"
        );
    }
}

#[test]
fn unknown_option_reports_error_and_help_hint() {
    let output = trst(&["--definitely-unknown"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("unknown argument: \"--definitely-unknown\""));
    assert!(stderr.contains("try 'trst --help' for usage"));
}

#[test]
fn password_flag_warns_before_help_exits() {
    let output = trst(&["--password", "visible-secret", "--help"]);
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("passing password via -p is visible"));
}
