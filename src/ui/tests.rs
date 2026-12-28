use super::truncate_input;
use crate::protocol::TorrentRef;

#[test]
fn ascii_shorter_than_max_returned_as_is() {
    assert_eq!(truncate_input("hello", 10), "hello");
}

#[test]
fn ascii_exactly_at_max_returned_as_is() {
    assert_eq!(truncate_input("hello", 5), "hello");
}

#[test]
fn ascii_longer_than_max_truncated_with_prefix() {
    let result = truncate_input("abcdefghij", 7);
    assert!(
        result.starts_with("..."),
        "expected '...' prefix, got: {result}"
    );
    assert_eq!(result.chars().count(), 7);
}

#[test]
fn multibyte_utf8_longer_than_max_no_panic() {
    // "héllo" is 5 chars but 6 bytes; truncating by char index must not panic
    let result = truncate_input("héllo world", 7);
    assert!(
        result.starts_with("..."),
        "expected '...' prefix, got: {result}"
    );
    assert_eq!(result.chars().count(), 7);
}

#[test]
fn cjk_longer_than_max_no_panic() {
    // Each hiragana char is 3 bytes
    let result = truncate_input("こんにちは世界", 5);
    assert!(
        result.starts_with("..."),
        "expected '...' prefix, got: {result}"
    );
    assert_eq!(result.chars().count(), 5);
}

#[test]
fn emoji_longer_than_max_no_panic() {
    // Each crab emoji is 4 bytes
    let result = truncate_input("🦀🦀🦀🦀🦀", 4);
    assert!(
        result.starts_with("..."),
        "expected '...' prefix, got: {result}"
    );
    assert_eq!(result.chars().count(), 4);
}

#[test]
fn max_len_three_or_fewer_returns_input_as_is() {
    // max_len <= 3 should truncate without ...
    assert_eq!(truncate_input("abcdef", 3), "abc");
    assert_eq!(truncate_input("abcdef", 1), "a");
}

use crate::app::*;
use crate::protocol::{FreeSpace, SessionStats, Torrent};
use crate::test_support::{
    app_with_url, assert_buffer_contains, buffer_text, make_app, render_buffer,
};

fn assert_screen(app: &App, expected: &[&str]) {
    let buffer = render_buffer(120, 30, |f| super::draw(f, app));
    assert_buffer_contains(&buffer, expected);
}

#[test]
fn renders_views_help_and_status_bar() {
    let mut app = make_app();
    app.detail_torrent = Some(Torrent {
        name: "Linux ISO".into(),
        ..Default::default()
    });
    for (view, expected) in [
        (View::TorrentList, "Torrents (0)"),
        (View::Files, "Linux ISO"),
        (View::Details, "enter -> files"),
    ] {
        app.view = view;
        assert_screen(&app, &[expected]);
    }

    app.help = Some(0);
    app.stats = Some(SessionStats {
        torrent_count: 5,
        download_speed: 1024,
        upload_speed: 512,
        ..Default::default()
    });
    app.last_error = Some("something went wrong".into());
    app.free = Some(FreeSpace {
        size_bytes: 10 * 1024 * 1024 * 1024,
        ..Default::default()
    });
    assert_screen(
        &app,
        &[
            "Open files",
            "5 torrents",
            "err: something went wrong",
            "free: 10",
        ],
    );
}

#[test]
fn confirmation_prompts_distinguish_torrent_and_file_deletion() {
    let mut app = make_app();
    app.detail_torrent = Some(Torrent {
        name: "alpha".into(),
        ..Default::default()
    });
    for (kind, expected) in [
        (Confirm::Remove, "Remove torrent? (y/N)"),
        (
            Confirm::DeleteFiles,
            "Remove torrent AND delete files? (y/N)",
        ),
        (
            Confirm::DeleteFileFromDisk,
            "Delete selected file(s) of \"alpha\" from disk? (y/N)",
        ),
    ] {
        app.modal = Some(Modal::Confirm {
            kind,
            targets: vec![],
        });
        assert_screen(&app, &[expected]);
    }
}

#[test]
fn input_modals_show_values_and_completions() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::File::create(dir.path().join("ubuntu.torrent")).unwrap();
    std::fs::create_dir(dir.path().join("downloads")).unwrap();
    let magnet = "magnet:?xt=urn:btih:abc";
    let mut app = app_with_url("http://localhost");
    app.filter_input = "rust".into();
    for (modal, expected) in [
        (Modal::AddUrl(magnet.into()), vec![magnet]),
        (
            Modal::AddUrl(format!("{}/ubuntu", dir.path().display())),
            vec!["ubuntu.torrent"],
        ),
        (
            Modal::AddLocation {
                location: format!("{}/dow", dir.path().display()),
                url: magnet.into(),
            },
            vec!["Download location:", "/downloads"],
        ),
        (
            Modal::ChangeLocation {
                location: "/tmp/new".into(),
                targets: vec![TorrentRef::Id(1)],
            },
            vec!["Change location to: /tmp/new"],
        ),
        (Modal::Filter, vec!["Filter: rust"]),
    ] {
        app.modal = Some(modal);
        assert_screen(&app, &expected);
    }

    app.modal = None;
    app.label_editing = true;
    app.label_input = "linux,rust".into();
    assert_screen(&app, &["Labels (comma-separated): linux,rust"]);
}

#[test]
fn auth_modal_masks_password_and_marks_focus_in_small_terminals() {
    let fixture = tempfile::Builder::new()
        .prefix("")
        .rand_bytes(6)
        .tempdir()
        .unwrap();
    let password = fixture.path().file_name().unwrap().to_str().unwrap();
    let mut app = make_app();
    for (width, field, expected) in [
        (30, AuthField::Username, "Username: alice█"),
        (120, AuthField::Password, "Password: ••••••█"),
    ] {
        app.modal = Some(Modal::Auth {
            username: "alice".into(),
            password: password.into(),
            focused: field,
        });
        let buffer = render_buffer(width, 10, |f| super::draw(f, &app));
        assert_buffer_contains(&buffer, &["Authentication required", expected, "••••••"]);
        assert!(!buffer_text(&buffer).contains(password));
    }
    for height in 1..=3 {
        let buffer = render_buffer(30, height, |f| {
            super::draw_auth_modal(f, "alice", password, AuthField::Password, f.area());
        });
        assert_buffer_contains(&buffer, &["Authentication required"]);
    }
}

#[test]
fn local_location_suggestions_prefer_filesystem_then_known_daemon_paths() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("filesystem-match")).unwrap();
    let input = format!("{}/file", dir.path().display());
    let mut app = app_with_url("http://localhost:9091/transmission/rpc");
    app.torrents = vec![Torrent {
        download_dir: format!("{}/file-from-daemon", dir.path().display()),
        ..Default::default()
    }];

    assert_eq!(
        super::location_suggestions(&input, &app),
        [format!("{}/filesystem-match", dir.path().display())]
    );

    let missing_input = "/definitely-missing-parent/known";
    app.torrents = vec![Torrent {
        download_dir: "/definitely-missing-parent/known-daemon-dir".into(),
        ..Default::default()
    }];
    assert_eq!(
        super::location_suggestions(missing_input, &app),
        ["/definitely-missing-parent/known-daemon-dir"]
    );
}

#[test]
fn matching_remote_cache_is_authoritative_for_location_suggestions() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("local-only")).unwrap();
    let input = format!("{}/lo", dir.path().display());
    let mut app = app_with_url("http://remote.example:9091/transmission/rpc");
    let parent = crate::util::location_parent_dir(&input);
    app.location_dir_cache = Some((
        parent,
        vec![
            format!("{}/logs", dir.path().display()),
            format!("{}/lost+found", dir.path().display()),
        ],
    ));

    assert_eq!(
        super::location_suggestions(&input, &app),
        [
            format!("{}/logs", dir.path().display()),
            format!("{}/lost+found", dir.path().display())
        ]
    );
}

#[test]
fn attempted_remote_listing_never_leaks_local_filesystem_paths() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("local-secret")).unwrap();
    let input = format!("{}/loc", dir.path().display());
    let mut app = app_with_url("http://remote.example:9091/transmission/rpc");
    app.torrents = vec![Torrent {
        download_dir: format!("{}/location-from-daemon", dir.path().display()),
        ..Default::default()
    }];
    app.location_dir_cache = Some((crate::util::location_parent_dir(&input), vec![]));

    let suggestions = super::location_suggestions(&input, &app);
    assert_eq!(
        suggestions,
        [format!("{}/location-from-daemon", dir.path().display())]
    );
    assert!(
        suggestions
            .iter()
            .all(|path| !path.contains("local-secret"))
    );
}

#[test]
fn remote_suggestions_use_known_paths_before_local_fallback() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("local-match")).unwrap();
    let input = format!("{}/lo", dir.path().display());
    let mut app = app_with_url("http://remote.example:9091/transmission/rpc");
    app.torrents = vec![
        Torrent {
            download_dir: format!("{}/logs", dir.path().display()),
            ..Default::default()
        },
        Torrent {
            download_dir: format!("{}/logs", dir.path().display()),
            ..Default::default()
        },
    ];
    app.location_dir_cache = Some(("/different/".into(), vec!["/different/path".into()]));

    assert_eq!(
        super::location_suggestions(&input, &app),
        [format!("{}/logs", dir.path().display())]
    );

    app.torrents.clear();
    assert_eq!(
        super::location_suggestions(&input, &app),
        [format!("{}/local-match", dir.path().display())]
    );
}

use proptest::prelude::*;

proptest! {
    #[test]
    fn prop_truncate_input_never_panics(input in ".*", max_len in 0..1000usize) {
        let result = crate::ui::truncate_input(&input, max_len);
        assert!(result.chars().count() <= max_len);
        if input.chars().count() <= max_len {
            assert_eq!(result, input);
        } else if max_len > 3 {
            assert!(result.starts_with("..."));
        }
    }
}
