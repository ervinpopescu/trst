use super::*;

fn args(slice: &[&str]) -> impl Iterator<Item = String> {
    slice
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>()
        .into_iter()
}

fn parse_args(slice: &[&str]) -> Args {
    parse_args_from(args(slice)).expect("valid test arguments")
}

/// No arguments → url is empty (run() will fall back to config / hardcoded default).
#[test]
fn test_parse_args_no_args_url_is_empty() {
    let a = parse_args(&[]);
    assert!(a.url.is_empty(), "url must be empty when no args are given");
    assert!(a.username.is_none());
    assert!(a.password.is_none());
}

/// Positional host argument → url is derived from the host.
#[test]
fn test_parse_args_positional_host_sets_url() {
    let a = parse_args(&["myserver"]);
    assert_eq!(a.url, "http://myserver:9091/transmission/rpc");
}

/// Positional host with explicit port.
#[test]
fn test_parse_args_positional_host_with_port_sets_url() {
    let a = parse_args(&["myserver:8080"]);
    assert_eq!(a.url, "http://myserver:8080/transmission/rpc");
}

/// Positional full HTTP URL is passed through unchanged.
#[test]
fn test_parse_args_positional_full_url_passthrough() {
    let a = parse_args(&["http://myserver/transmission/rpc"]);
    assert_eq!(a.url, "http://myserver/transmission/rpc");
}

/// --url flag sets the url.
#[test]
fn test_parse_args_url_flag_sets_url() {
    let a = parse_args(&["--url", "http://remotehost:9091/transmission/rpc"]);
    assert_eq!(a.url, "http://remotehost:9091/transmission/rpc");
}

/// -u short flag also sets the url.
#[test]
fn test_parse_args_url_short_flag_sets_url() {
    let a = parse_args(&["-u", "http://remotehost/transmission/rpc"]);
    assert_eq!(a.url, "http://remotehost/transmission/rpc");
}

/// --url flag takes precedence over a positional host.
#[test]
fn test_parse_args_url_flag_overrides_positional() {
    let a = parse_args(&["somehost", "--url", "http://explicit/transmission/rpc"]);
    assert_eq!(a.url, "http://explicit/transmission/rpc");
}

#[test]
fn test_parse_args_clear_auth_flag() {
    let a = parse_args(&["--clear-auth"]);
    assert!(a.clear_auth);
    assert!(a.url.is_empty());
}

#[test]
fn test_parse_args_clear_auth_with_host() {
    let a = parse_args(&["myserver:9092", "--clear-auth"]);
    assert!(a.clear_auth);
    assert_eq!(a.url, "http://myserver:9092/transmission/rpc");
}

#[test]
fn test_parse_args_flags_username_and_password() {
    let a = parse_args(&["-n", "myuser", "-p", "mypass"]);
    assert_eq!(a.username.as_deref(), Some("myuser"));
    assert_eq!(a.password.as_deref(), Some("mypass"));
}

#[test]
fn parse_args_rejects_missing_credential_values() {
    for (option, following) in [
        ("--username", None),
        ("-n", Some("--password")),
        ("--password", None),
        ("-p", Some("--clear-auth")),
    ] {
        let mut input = vec![option.to_string()];
        if let Some(next) = following {
            input.push(next.to_string());
        }
        let error = parse_args_from(input.into_iter())
            .err()
            .expect("missing credential value should fail");
        assert!(error.contains(option));
        assert!(error.contains("requires a value"));
    }
}

#[test]
fn test_init_keyring_backend_makes_entry_usable() {
    // After backend initialisation, Entry::new must succeed on this platform.
    // This exercises the fallback path on CI/systems without a secret-service daemon.
    init_keyring_backend();
    let entry = keyring::Entry::new("trst", "http://test-init-backend");
    assert!(
        entry.is_ok(),
        "Entry::new failed after init_keyring_backend: {:?}",
        entry.err()
    );
}

fn empty_args() -> Args {
    Args {
        url: String::new(),
        username: None,
        password: None,
        clear_auth: false,
    }
}

#[test]
fn parse_args_captures_credentials_and_https_urls() {
    let parsed = parse_args(&[
        "https://transmission.example/rpc",
        "--username",
        "alice",
        "--password",
        "secret",
    ]);

    assert_eq!(parsed.url, "https://transmission.example/rpc");
    assert_eq!(parsed.username.as_deref(), Some("alice"));
    assert_eq!(parsed.password.as_deref(), Some("secret"));
}

#[test]
fn resolve_url_obeys_cli_config_default_precedence() {
    let mut config = config::Config::default();
    config.connection.url = Some("https://configured.example/rpc".into());

    let mut cli = empty_args();
    cli.url = "https://cli.example/rpc".into();
    assert_eq!(
        resolve_url(&cli, &config),
        (
            "https://cli.example/rpc".into(),
            Some("https://cli.example/rpc".into())
        )
    );

    assert_eq!(
        resolve_url(&empty_args(), &config),
        ("https://configured.example/rpc".into(), None)
    );

    assert_eq!(
        resolve_url(&empty_args(), &config::Config::default()),
        ("http://localhost:9091/transmission/rpc".into(), None)
    );
}

#[test]
fn resolve_auth_saves_cli_credentials_and_clears_plaintext_config() {
    let mut cli = empty_args();
    cli.username = Some("cli-user".into());
    cli.password = Some("cli-pass".into());
    let mut config = config::Config::default();
    config.connection.url = Some("https://example.test/rpc".into());
    config.connection.username = Some("old-user".into());
    config.connection.password = Some("old-pass".into());
    let mut saved = None;

    let (auth, changed) = resolve_auth(
        &cli,
        &mut config,
        "https://example.test/rpc",
        |url, username, password| {
            saved = Some((url.to_string(), username.to_string(), password.to_string()));
            Ok(())
        },
        |_| panic!("stored credentials must not be loaded when CLI auth is complete"),
    );

    assert_eq!(auth, Some(("cli-user".into(), "cli-pass".into())));
    assert!(changed);
    assert_eq!(
        saved,
        Some((
            "https://example.test/rpc".into(),
            "cli-user".into(),
            "cli-pass".into()
        ))
    );
    assert_eq!(
        config.connection.url.as_deref(),
        Some("https://example.test/rpc")
    );
    assert!(config.connection.username.is_none());
    assert!(config.connection.password.is_none());
}

#[test]
fn resolve_auth_retains_plaintext_fallback_when_credential_store_fails() {
    let mut cli = empty_args();
    cli.username = Some("alice".into());
    cli.password = Some("secret".into());
    let mut config = config::Config::default();

    let (auth, changed) = resolve_auth(
        &cli,
        &mut config,
        "https://example.test/rpc",
        |_, _, _| Err("keyring unavailable".into()),
        |_| None,
    );

    assert_eq!(auth, Some(("alice".into(), "secret".into())));
    assert!(changed);
    assert_eq!(config.connection.username.as_deref(), Some("alice"));
    assert_eq!(config.connection.password.as_deref(), Some("secret"));
}

#[test]
fn resolve_auth_combines_cli_and_config_then_migrates_to_store() {
    let mut cli = empty_args();
    cli.username = Some("new-user".into());
    let mut config = config::Config::default();
    let configured_value = ["configured", "test", "value"].join("-");
    config.connection.url = Some("https://example.test/rpc".into());
    config.connection.username = Some("old-user".into());
    config.connection.password = Some(configured_value.clone());

    let (auth, changed) = resolve_auth(
        &cli,
        &mut config,
        "https://example.test/rpc",
        |_, username, password| {
            assert_eq!(username, "new-user");
            assert_eq!(password, configured_value);
            Ok(())
        },
        |_| None,
    );

    assert_eq!(auth, Some(("new-user".into(), configured_value)));
    assert!(changed);
    assert!(config.connection.username.is_none());
    assert!(config.connection.password.is_none());
}

#[test]
fn resolve_auth_loads_stored_credentials_when_inputs_are_incomplete() {
    let mut config = config::Config::default();
    config.connection.username = Some("orphaned-user".into());
    let mut loaded_url = None;

    let (auth, changed) = resolve_auth(
        &empty_args(),
        &mut config,
        "https://example.test/rpc",
        |_, _, _| panic!("incomplete credentials must not be saved"),
        |url| {
            loaded_url = Some(url.to_string());
            Some(("stored-user".into(), "stored-pass".into()))
        },
    );

    assert_eq!(loaded_url.as_deref(), Some("https://example.test/rpc"));
    assert_eq!(auth, Some(("stored-user".into(), "stored-pass".into())));
    assert!(!changed);
}

#[test]
fn resolve_auth_ignores_config_credentials_for_other_origins() {
    let mut config = config::Config::default();
    config.connection.url = Some("http://127.0.0.1:9091/transmission/rpc".into());
    config.connection.username = Some("alice".into());
    config.connection.password = Some("secret".into());

    // Different host, port, scheme, or missing config URL must not reuse config auth.
    for target in [
        "http://other.example:9091/transmission/rpc",
        "http://127.0.0.1:9092/transmission/rpc",
        "https://127.0.0.1:9091/transmission/rpc",
    ] {
        let mut loaded = None;
        let (auth, changed) = resolve_auth(
            &empty_args(),
            &mut config,
            target,
            |_, _, _| panic!("config auth must not be saved for another origin"),
            |url| {
                loaded = Some(url.to_string());
                None
            },
        );
        assert_eq!(loaded.as_deref(), Some(target));
        assert!(auth.is_none(), "must not send config auth to {target}");
        assert!(!changed);
    }

    // Partial CLI username must not pull the password from another origin.
    let mut partial = empty_args();
    partial.username = Some("bob".into());
    let (auth, changed) = resolve_auth(
        &partial,
        &mut config,
        "http://127.0.0.1:9092/transmission/rpc",
        |_, _, _| panic!("must not combine CLI user with other origin's password"),
        |_| None,
    );
    assert!(auth.is_none());
    assert!(!changed);

    // Same scheme, host, and effective default port may reuse config auth.
    config.connection.url = Some("http://example.test/transmission/rpc".into());
    let (auth, changed) = resolve_auth(
        &empty_args(),
        &mut config,
        "http://example.test:80/other/rpc",
        |_, _, _| Ok(()),
        |_| panic!("same-origin config auth should be used"),
    );
    assert_eq!(auth, Some(("alice".into(), "secret".into())));
    assert!(changed);

    // CLI credentials for another origin must not wipe config credentials when keyring succeeds.
    let mut cli_other = empty_args();
    cli_other.username = Some("bob".into());
    cli_other.password = Some("secret-b".into());
    config.connection.url = Some("http://127.0.0.1:9091/transmission/rpc".into());
    config.connection.username = Some("alice".into());
    config.connection.password = Some("secret".into());
    let (auth, changed) = resolve_auth(
        &cli_other,
        &mut config,
        "http://127.0.0.1:9092/transmission/rpc",
        |url, user, pass| {
            assert_eq!(url, "http://127.0.0.1:9092/transmission/rpc");
            assert_eq!(user, "bob");
            assert_eq!(pass, "secret-b");
            Ok(())
        },
        |_| panic!("must not load keyring when complete CLI auth is provided"),
    );
    assert_eq!(auth, Some(("bob".into(), "secret-b".into())));
    assert!(!changed);
    assert_eq!(
        config.connection.url.as_deref(),
        Some("http://127.0.0.1:9091/transmission/rpc")
    );
    assert_eq!(config.connection.username.as_deref(), Some("alice"));
    assert_eq!(config.connection.password.as_deref(), Some("secret"));

    // When keyring fails for CLI credentials on another origin, URL and login move together.
    let (auth, changed) = resolve_auth(
        &cli_other,
        &mut config,
        "http://127.0.0.1:9092/transmission/rpc",
        |_, _, _| Err("keyring unavailable".into()),
        |_| panic!("must not load keyring when complete CLI auth is provided"),
    );
    assert_eq!(auth, Some(("bob".into(), "secret-b".into())));
    assert!(changed);
    assert_eq!(
        config.connection.url.as_deref(),
        Some("http://127.0.0.1:9092/transmission/rpc")
    );
    assert_eq!(config.connection.username.as_deref(), Some("bob"));
    assert_eq!(config.connection.password.as_deref(), Some("secret-b"));

    // Same-origin partial CLI username + keyring failure writes URL, user, and password together.
    let mut partial_same = empty_args();
    partial_same.username = Some("bob-2".into());
    let (auth, changed) = resolve_auth(
        &partial_same,
        &mut config,
        "http://127.0.0.1:9092/other/rpc",
        |_, _, _| Err("keyring unavailable".into()),
        |_| panic!("same-origin config password should be combined"),
    );
    assert_eq!(auth, Some(("bob-2".into(), "secret-b".into())));
    assert!(changed);
    assert_eq!(
        config.connection.url.as_deref(),
        Some("http://127.0.0.1:9092/other/rpc")
    );
    assert_eq!(config.connection.username.as_deref(), Some("bob-2"));
    assert_eq!(config.connection.password.as_deref(), Some("secret-b"));

    // Missing connection.url means DEFAULT_URL only.
    config.connection.url = None;
    config.connection.username = Some("alice".into());
    config.connection.password = Some("secret".into());
    for target in [
        "http://127.0.0.1:9091/transmission/rpc",
        "http://other.example:9091/transmission/rpc",
    ] {
        let (auth, changed) = resolve_auth(
            &empty_args(),
            &mut config,
            target,
            |_, _, _| panic!("default-URL config auth must not be sent to {target}"),
            |_| None,
        );
        assert!(auth.is_none(), "must not send config auth to {target}");
        assert!(!changed);
    }

    let (auth, changed) = resolve_auth(
        &empty_args(),
        &mut config,
        config::DEFAULT_URL,
        |url, user, pass| {
            assert_eq!(url, config::DEFAULT_URL);
            assert_eq!(user, "alice");
            assert_eq!(pass, "secret");
            Ok(())
        },
        |_| panic!("default-URL config auth should be used for DEFAULT_URL"),
    );
    assert_eq!(auth, Some(("alice".into(), "secret".into())));
    assert!(changed);
    assert_eq!(config.connection.url.as_deref(), Some(config::DEFAULT_URL));
}

#[test]
fn pending_url_save_leaves_other_origin_credentials_intact_across_relaunch() {
    use crate::app::{App, AppRefresh};
    use crate::client::TransmissionClient;
    use crate::test_support::{Response, ScriptedServer};

    let ok = |args| Response::json(serde_json::json!({"result": "success", "arguments": args}));
    let url_a = "http://127.0.0.1:9091/transmission/rpc";
    for (cfg_url, user, pass) in [
        (Some(url_a), Some("alice"), Some("secret")),
        (Some(url_a), Some("alice"), None),
        (Some(url_a), None, Some("secret")),
        (None, Some("alice"), Some("secret")),
    ] {
        let server = ScriptedServer::start(vec![
            ok(serde_json::json!({"torrents": [{"id": 1, "name": "b", "downloadDir": "/dl"}]})),
            ok(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
            ok(serde_json::json!({"path": "/dl", "size-bytes": 100})),
        ]);
        let url_b = server.url.clone();

        let mut initial = config::Config::default();
        initial.connection.url = cfg_url.map(str::to_string);
        initial.connection.username = user.map(str::to_string);
        initial.connection.password = pass.map(str::to_string);
        initial.save().unwrap();
        let raw_before = std::fs::read_to_string(config::config_path()).unwrap();

        // Start 1: --url B succeeds and applies its full torrent list.
        let mut app = App::new(
            TransmissionClient::new(&url_b, None, None),
            config::Config::load(),
        )
        .with_pending_url_save(Some(url_b.clone()));
        app.trigger_refresh();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while app.torrents.is_empty() && std::time::Instant::now() < deadline {
            app.drain_results();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(app.torrents.len(), 1);
        assert!(app.last_error.is_none());
        assert_eq!(
            std::fs::read_to_string(config::config_path()).unwrap(),
            raw_before
        );

        // Start 2: plain launch must keep the original URL and send nothing to B.
        let mut relaunched = config::Config::load();
        let (resolved_url, pending) = resolve_url(&empty_args(), &relaunched);
        assert_eq!(resolved_url, cfg_url.unwrap_or(config::DEFAULT_URL));
        assert!(pending.is_none());
        let (auth_for_b, changed) = resolve_auth(
            &empty_args(),
            &mut relaunched,
            &url_b,
            |_, _, _| Ok(()),
            |_| None,
        );
        assert!(auth_for_b.is_none());
        assert!(!changed);
    }
}

#[test]
fn insecure_auth_warning_only_applies_to_remote_plain_http() {
    for (url, has_auth, expected) in [
        ("http://remote.example/rpc", true, true),
        ("https://remote.example/rpc", true, false),
        ("http://remote.example/rpc", false, false),
        ("http://localhost:9091/rpc", true, false),
        ("http://127.0.0.1:9091/rpc", true, false),
        ("http://[::1]:9091/rpc", true, false),
        ("http://localhost.attacker.example/rpc", true, true),
        ("http://localhost@remote.example/rpc", true, true),
        ("http://user@localhost:9091/rpc", true, false),
        ("HTTP://remote.example/rpc", true, true),
        ("http://LOCALHOST:9091/rpc", true, false),
        ("http://remote.example?next=@localhost", true, true),
        ("http://remote.example#@localhost", true, true),
        ("not a URL", true, false),
    ] {
        assert_eq!(
            should_warn_insecure_auth(url, has_auth),
            expected,
            "unexpected warning decision for {url}"
        );
    }
}

#[test]
fn clear_auth_removes_credentials_from_keyring_and_config() {
    let url = "http://clear-auth.invalid/rpc";
    credentials::save(url, "alice", "secret").unwrap();
    let mut config = config::Config::load();
    config.connection.username = Some("alice".into());
    config.connection.password = Some("secret".into());
    config.save().unwrap();

    clear_auth(url, &mut config).unwrap();

    assert!(credentials::load(url).is_none());
    let saved = config::Config::load();
    assert!(saved.connection.username.is_none());
    assert!(saved.connection.password.is_none());
}

#[test]
fn clear_auth_reports_config_save_failure() {
    // The config directory cannot be created, because a file has its name.
    let dir = config::config_path().parent().unwrap().to_path_buf();
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(&dir, "not a directory").unwrap();

    let result = clear_auth(
        "http://clear-auth-failure.invalid/rpc",
        &mut config::Config::default(),
    );

    assert!(result.is_err());
}
