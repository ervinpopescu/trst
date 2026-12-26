#![allow(unused_imports)]
use super::*;
use crate::client::TransmissionClient;
use crate::config::Config;
use crate::protocol::{FreeSpace, SessionStats, Torrent, TrackerStats};
use crate::test_support::{HASH_A, ScriptedServer, success};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

fn make_key(
    code: crossterm::event::KeyCode,
    modifiers: crossterm::event::KeyModifiers,
) -> crossterm::event::KeyEvent {
    use crossterm::event::{KeyEventKind, KeyEventState};
    crossterm::event::KeyEvent {
        code,
        modifiers,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    }
}

fn empty_app() -> App {
    App::new(
        TransmissionClient::new("http://dummy.invalid:9091/transmission/rpc", None, None),
        Config::default(),
    )
}

fn torrent_in_list(app: &mut App) {
    app.torrents = vec![Torrent {
        id: 1,
        hash_string: "a".repeat(40),
        ..Default::default()
    }];
    app.rebuild_filter();
}

fn make_app() -> App {
    App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    )
}

#[test]
fn test_handle_add_input_transitions() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};

    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );

    // State 1: Enter AddUrl modal
    app.modal = Some(Modal::AddUrl(String::new()));

    // Type "http://test"
    for c in "http://test".chars() {
        app.handle_add_input(KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::empty(),
        });
    }

    match &app.modal {
        Some(Modal::AddUrl(s)) => assert_eq!(s, "http://test"),
        _ => panic!("Expected AddUrl"),
    }

    // Press Enter to go to AddLocation
    app.handle_add_input(KeyEvent {
        code: KeyCode::Enter,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    });

    match &app.modal {
        Some(Modal::AddLocation { url, location }) => {
            assert_eq!(url, "http://test");
            assert_eq!(location, ""); // Default is empty here
        }
        _ => panic!("Expected AddLocation"),
    }

    // Type "/downloads"
    for c in "/downloads".chars() {
        app.handle_add_input(KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::empty(),
        });
    }

    // Backspace once
    app.handle_add_input(KeyEvent {
        code: KeyCode::Backspace,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    });

    match &app.modal {
        Some(Modal::AddLocation { url, location }) => {
            assert_eq!(url, "http://test");
            assert_eq!(location, "/download");
        }
        _ => panic!("Expected AddLocation with /download"),
    }

    // Press Enter. In a real environment, this sends an RPC. Since client has dummy agent,
    // it fails with a string error, setting last_error and clearing modal.
    app.handle_add_input(KeyEvent {
        code: KeyCode::Enter,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    });

    assert!(app.modal.is_none());
    assert!(app.last_error.is_some()); // Ureq dummy agent will fail.
}

#[test]
fn test_handle_change_location_transitions() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};

    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );

    // State 1: Enter ChangeLocation modal
    app.modal = Some(Modal::ChangeLocation {
        location: String::new(),
        targets: vec![TorrentRef::Id(1)],
    });

    // Type "/new_path"
    for c in "/new_path".chars() {
        app.handle_add_input(KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::empty(),
        });
    }

    match &app.modal {
        Some(Modal::ChangeLocation { location: s, .. }) => assert_eq!(s, "/new_path"),
        _ => panic!("Expected ChangeLocation"),
    }

    // Press Enter. Should close modal and set last error (due to dummy client)
    app.handle_add_input(KeyEvent {
        code: KeyCode::Enter,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    });

    assert!(app.modal.is_none());
    assert!(app.last_error.is_some());
}

#[test]
fn test_handle_torrent_list_key_change_location() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );

    app.torrents.push(crate::protocol::Torrent {
        id: 1,
        hash_string: "1111111111111111111111111111111111111111".into(),
        download_dir: "/default/path".to_string(),
        ..Default::default()
    });
    app.rebuild_filter();

    // select the torrent
    app.cursor = 0;

    // trigger change_location key ('m' is default)
    let key = KeyEvent {
        code: KeyCode::Char('m'),
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    };
    app.handle_torrent_list_key(key);

    match &app.modal {
        Some(Modal::ChangeLocation { location: loc, .. }) => assert_eq!(loc, "/default/path"),
        _ => panic!("Expected ChangeLocation modal with prefilled path"),
    }
}

#[test]
fn test_reannounce_empty_ids_no_error() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    // torrents is empty, so target_ids() returns []
    assert!(app.target_ids().is_empty());

    app.handle_torrent_list_key(make_key(KeyCode::Char('t'), KeyModifiers::NONE));
    assert!(
        app.last_error.is_none(),
        "reannounce with no torrents should not set last_error, got: {:?}",
        app.last_error
    );
}

#[test]
fn test_verify_empty_ids_no_error() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    assert!(app.target_ids().is_empty());

    app.handle_torrent_list_key(make_key(KeyCode::Char('v'), KeyModifiers::NONE));
    assert!(
        app.last_error.is_none(),
        "verify with no torrents should not set last_error, got: {:?}",
        app.last_error
    );
}

#[test]
fn test_queue_up_empty_ids_no_error() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    assert!(app.target_ids().is_empty());

    // queue_up is bound to 'K' (uppercase, so SHIFT modifier)
    app.handle_torrent_list_key(make_key(KeyCode::Char('K'), KeyModifiers::SHIFT));
    assert!(
        app.last_error.is_none(),
        "queue_up with no torrents should not set last_error, got: {:?}",
        app.last_error
    );
}

#[test]
fn test_queue_down_empty_ids_no_error() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    assert!(app.target_ids().is_empty());

    // queue_down is bound to 'J' (uppercase, so SHIFT modifier)
    app.handle_torrent_list_key(make_key(KeyCode::Char('J'), KeyModifiers::SHIFT));
    assert!(
        app.last_error.is_none(),
        "queue_down with no torrents should not set last_error, got: {:?}",
        app.last_error
    );
}

#[test]
fn test_handle_torrent_list_key_quit() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    assert!(app.running);
    app.handle_torrent_list_key(make_key(KeyCode::Char('q'), KeyModifiers::NONE));
    assert!(!app.running);
}

#[test]
fn test_handle_torrent_list_key_esc_quits() {
    let mut app = empty_app();
    app.handle_torrent_list_key(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!app.running);
}

#[test]
fn test_handle_torrent_list_key_help() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    assert!(app.help.is_none());
    app.handle_torrent_list_key(make_key(KeyCode::Char('?'), KeyModifiers::NONE));
    assert!(app.help.is_some());
}

#[test]
fn test_handle_torrent_list_key_navigate() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![
        Torrent {
            id: 1,
            ..Default::default()
        },
        Torrent {
            id: 2,
            ..Default::default()
        },
        Torrent {
            id: 3,
            ..Default::default()
        },
    ];
    app.rebuild_filter();
    assert_eq!(app.cursor, 0);
    app.handle_torrent_list_key(make_key(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.cursor, 1);
    app.handle_torrent_list_key(make_key(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app.cursor, 2);
    app.handle_torrent_list_key(make_key(KeyCode::Char('k'), KeyModifiers::NONE));
    assert_eq!(app.cursor, 1);
    app.handle_torrent_list_key(make_key(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(app.cursor, 0);
    app.handle_torrent_list_key(make_key(KeyCode::Char('k'), KeyModifiers::NONE));
    assert_eq!(app.cursor, 0);
}

#[test]
fn test_handle_torrent_list_key_home_end() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![
        Torrent {
            id: 1,
            ..Default::default()
        },
        Torrent {
            id: 2,
            ..Default::default()
        },
        Torrent {
            id: 3,
            ..Default::default()
        },
    ];
    app.rebuild_filter();
    app.cursor = 1;
    app.handle_torrent_list_key(make_key(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(app.cursor, 0);
    app.handle_torrent_list_key(make_key(KeyCode::Char('G'), KeyModifiers::SHIFT));
    assert_eq!(app.cursor, 2);
    app.handle_torrent_list_key(make_key(KeyCode::Home, KeyModifiers::NONE));
    assert_eq!(app.cursor, 0);
    app.handle_torrent_list_key(make_key(KeyCode::End, KeyModifiers::NONE));
    assert_eq!(app.cursor, 2);
}

#[test]
fn test_handle_torrent_list_key_select_toggle() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        ..Default::default()
    }];
    app.rebuild_filter();
    assert!(app.selected.is_empty());
    app.handle_torrent_list_key(make_key(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(app.selected.contains(&0));
    app.handle_torrent_list_key(make_key(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(app.selected.is_empty());
}

#[test]
fn test_handle_torrent_list_key_remove_opens_modal() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        hash_string: "1111111111111111111111111111111111111111".into(),
        ..Default::default()
    }];
    app.rebuild_filter();
    app.handle_torrent_list_key(make_key(KeyCode::Char('d'), KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::Confirm {
            kind: Confirm::Remove,
            ref targets,
        }) if targets == &[TorrentRef::Hash("1111111111111111111111111111111111111111".into())]
    ));
}

#[test]
fn test_handle_torrent_list_key_delete_opens_modal() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        hash_string: "1111111111111111111111111111111111111111".into(),
        ..Default::default()
    }];
    app.rebuild_filter();
    app.handle_torrent_list_key(make_key(KeyCode::Char('D'), KeyModifiers::SHIFT));
    assert!(matches!(
        app.modal,
        Some(Modal::Confirm {
            kind: Confirm::DeleteFiles,
            ref targets,
        }) if targets == &[TorrentRef::Hash("1111111111111111111111111111111111111111".into())]
    ));
}

#[test]
fn test_handle_torrent_list_key_add_opens_modal() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    app.handle_torrent_list_key(make_key(KeyCode::Char('a'), KeyModifiers::NONE));
    assert!(matches!(app.modal, Some(Modal::AddUrl(_))));
}

#[test]
fn test_handle_torrent_list_key_filter_opens_modal() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    app.handle_torrent_list_key(make_key(KeyCode::Char('/'), KeyModifiers::NONE));
    assert!(matches!(app.modal, Some(Modal::Filter)));
}

#[test]
fn test_handle_torrent_list_key_sort_reverse_toggles() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    assert!(app.sort_ascending);
    app.handle_torrent_list_key(make_key(KeyCode::Char('S'), KeyModifiers::SHIFT));
    assert!(!app.sort_ascending);
    app.handle_torrent_list_key(make_key(KeyCode::Char('S'), KeyModifiers::SHIFT));
    assert!(app.sort_ascending);
}

#[test]
fn test_handle_torrent_list_key_edit_labels_prefills() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        hash_string: "1111111111111111111111111111111111111111".into(),
        labels: vec!["foo".into(), "bar".into()],
        ..Default::default()
    }];
    app.rebuild_filter();
    assert!(!app.label_editing);
    app.handle_torrent_list_key(make_key(KeyCode::Char('L'), KeyModifiers::SHIFT));
    assert!(app.label_editing);
    assert_eq!(app.label_input, "foo, bar");
}

#[test]
fn test_handle_torrent_list_key_sequential_sets_error_on_dummy() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        sequential_download: false,
        ..Default::default()
    }];
    app.rebuild_filter();
    app.handle_torrent_list_key(make_key(KeyCode::Char('e'), KeyModifiers::NONE));
    assert!(app.last_error.is_some());
}

#[test]
fn test_handle_torrent_list_label_editing_mode() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.label_editing = true;
    app.handle_torrent_list_key(make_key(KeyCode::Char('a'), KeyModifiers::NONE));
    assert_eq!(app.label_input, "a");
    app.handle_torrent_list_key(make_key(KeyCode::Backspace, KeyModifiers::NONE));
    assert!(app.label_input.is_empty());
    app.label_input = "test".into();
    app.handle_torrent_list_key(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!app.label_editing);
    assert!(app.label_input.is_empty());
}

#[test]
fn test_handle_torrent_list_key_confirm_remove_yes_clears_modal() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        ..Default::default()
    }];
    app.rebuild_filter();
    app.modal = Some(Modal::Confirm {
        kind: Confirm::Remove,
        targets: vec![TorrentRef::Id(1)],
    });
    app.handle_torrent_list_key(make_key(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn test_handle_torrent_list_key_confirm_remove_n_clears_modal() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        ..Default::default()
    }];
    app.rebuild_filter();
    app.modal = Some(Modal::Confirm {
        kind: Confirm::Remove,
        targets: vec![TorrentRef::Id(1)],
    });
    app.handle_torrent_list_key(make_key(KeyCode::Char('n'), KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn test_handle_filter_input_updates_filter() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![
        Torrent {
            id: 1,
            name: "xenon".into(),
            ..Default::default()
        },
        Torrent {
            id: 2,
            name: "beta".into(),
            ..Default::default()
        },
    ];
    app.rebuild_filter();
    app.modal = Some(Modal::Filter);
    app.handle_torrent_list_key(make_key(KeyCode::Char('x'), KeyModifiers::NONE));
    assert_eq!(app.filter_input, "x");
    assert_eq!(app.filtered_torrents().len(), 1);
    app.handle_torrent_list_key(make_key(KeyCode::Backspace, KeyModifiers::NONE));
    assert!(app.filter_input.is_empty());
    assert_eq!(app.filtered_torrents().len(), 2);
    app.handle_torrent_list_key(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn test_handle_filter_input_esc_closes() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    app.modal = Some(Modal::Filter);
    app.handle_filter_input(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn test_handle_help_key_close() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    app.help = Some(5);
    app.handle_help_key(make_key(KeyCode::Char('q'), KeyModifiers::NONE));
    assert!(app.help.is_none());
}

#[test]
fn test_handle_help_key_scroll_and_home() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    app.help = Some(0);
    app.handle_help_key(make_key(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.help, Some(1));
    app.handle_help_key(make_key(KeyCode::Char('k'), KeyModifiers::NONE));
    assert_eq!(app.help, Some(0));
    app.handle_help_key(make_key(KeyCode::Char('k'), KeyModifiers::NONE));
    assert_eq!(app.help, Some(0));
    app.help = Some(5);
    app.handle_help_key(make_key(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(app.help, Some(0));
    app.handle_help_key(make_key(KeyCode::PageDown, KeyModifiers::NONE));
    assert_eq!(app.help, Some(10));
    app.handle_help_key(make_key(KeyCode::PageUp, KeyModifiers::NONE));
    assert_eq!(app.help, Some(0));
}

#[test]
fn test_handle_details_key_back() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Details;
    app.handle_details_key(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.view, View::TorrentList);
}

#[test]
fn test_handle_details_key_help() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Details;
    assert!(app.help.is_none());
    app.handle_details_key(make_key(KeyCode::Char('?'), KeyModifiers::NONE));
    assert!(app.help.is_some());
}

#[test]
fn test_handle_details_key_enter_goes_to_files() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Details;
    app.handle_details_key(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.view, View::Files);
}

#[test]
fn test_handle_files_key_back() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Files;
    app.file_selected.insert(0);
    app.handle_files_key(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.view, View::TorrentList);
    assert!(app.file_selected.is_empty());
}

#[test]
fn test_handle_files_key_navigate() {
    use crate::protocol::TorrentFile;
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Files;
    app.detail_torrent = Some(Torrent {
        files: vec![
            TorrentFile {
                name: "a".into(),
                ..Default::default()
            },
            TorrentFile {
                name: "b".into(),
                ..Default::default()
            },
            TorrentFile {
                name: "c".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    assert_eq!(app.file_cursor, 0);
    app.handle_files_key(make_key(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.file_cursor, 1);
    app.handle_files_key(make_key(KeyCode::Char('k'), KeyModifiers::NONE));
    assert_eq!(app.file_cursor, 0);
    app.handle_files_key(make_key(KeyCode::End, KeyModifiers::NONE));
    assert_eq!(app.file_cursor, 2);
    app.handle_files_key(make_key(KeyCode::Home, KeyModifiers::NONE));
    assert_eq!(app.file_cursor, 0);
    app.handle_files_key(make_key(KeyCode::Char('G'), KeyModifiers::SHIFT));
    assert_eq!(app.file_cursor, 2);
    app.handle_files_key(make_key(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(app.file_cursor, 0);
}

#[test]
fn test_handle_files_key_select_toggle() {
    use crate::protocol::TorrentFile;
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Files;
    app.detail_torrent = Some(Torrent {
        files: vec![TorrentFile {
            name: "a".into(),
            ..Default::default()
        }],
        ..Default::default()
    });
    assert!(app.file_selected.is_empty());
    app.handle_files_key(make_key(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(app.file_selected.contains(&0));
    app.handle_files_key(make_key(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(app.file_selected.is_empty());
}

#[test]
fn test_handle_files_key_delete_opens_confirm() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Files;
    app.detail_torrent = Some(Torrent::default());
    app.handle_files_key(make_key(KeyCode::Char('D'), KeyModifiers::SHIFT));
    assert!(matches!(
        app.modal,
        Some(Modal::Confirm {
            kind: Confirm::DeleteFileFromDisk,
            ..
        })
    ));
}

#[test]
fn test_handle_files_key_confirm_delete_n_cancels() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Files;
    app.modal = Some(Modal::Confirm {
        kind: Confirm::DeleteFileFromDisk,
        targets: Vec::new(),
    });
    app.handle_files_key(make_key(KeyCode::Char('n'), KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn test_handle_files_key_confirm_delete_y_clears_modal() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy.invalid", None, None),
        Config::default(),
    );
    app.view = View::Files;
    app.modal = Some(Modal::Confirm {
        kind: Confirm::DeleteFileFromDisk,
        targets: Vec::new(),
    });
    app.handle_files_key(make_key(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn test_handle_key_help_open_dispatches_to_help_handler() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    app.help = Some(5);
    app.handle_key(make_key(KeyCode::Char('q'), KeyModifiers::NONE));
    assert!(app.help.is_none());
    assert!(app.running);
}

#[test]
fn test_handle_key_dispatches_to_files_view() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Files;
    app.file_selected.insert(1);
    app.handle_key(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.view, View::TorrentList);
    assert!(app.file_selected.is_empty());
}

#[test]
fn test_handle_key_dispatches_to_details_view() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Details;
    app.handle_key(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.view, View::TorrentList);
}

#[test]
fn test_handle_add_input_esc_closes_modal() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    app.modal = Some(Modal::AddUrl("http://test".into()));
    app.handle_add_input(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn test_handle_add_input_empty_url_clears_modal() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = empty_app();
    app.modal = Some(Modal::AddUrl(String::new()));
    app.handle_add_input(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn test_handle_add_input_tab_autocompletes_torrent_path() {
    use crossterm::event::{KeyCode, KeyModifiers};
    // Create a temp dir with a single .torrent file so Tab has a unique completion.
    let dir = tempfile::tempdir().unwrap();
    std::fs::File::create(dir.path().join("debian.torrent")).unwrap();
    let prefix = format!("{}/deb", dir.path().to_str().unwrap());

    let mut app = empty_app();
    app.modal = Some(Modal::AddUrl(prefix));
    app.handle_add_input(make_key(KeyCode::Tab, KeyModifiers::NONE));

    match &app.modal {
        Some(Modal::AddUrl(s)) => {
            assert!(
                s.ends_with("debian.torrent"),
                "Tab should complete to the .torrent file, got: {s}"
            );
        }
        _ => panic!("expected AddUrl modal after Tab"),
    }
}

#[test]
fn test_handle_add_input_torrent_file_dispatches_add_metainfo() {
    use crossterm::event::{KeyCode, KeyModifiers};
    // Create an actual (dummy-content) .torrent file that can be read.
    let dir = tempfile::tempdir().unwrap();
    let torrent_path = dir.path().join("test.torrent");
    std::fs::write(&torrent_path, b"d4:infod4:name4:teste").unwrap();
    let torrent_url = torrent_path.to_str().unwrap().to_string();

    let mut app = empty_app();
    // Simulate the state after URL entry: AddLocation with a .torrent URL.
    app.modal = Some(Modal::AddLocation {
        url: torrent_url,
        location: String::new(),
    });
    // Enter dispatches the add — the dummy client will fail at the RPC level,
    // setting last_error and clearing the modal.
    app.handle_add_input(make_key(KeyCode::Enter, KeyModifiers::NONE));

    assert!(app.modal.is_none(), "modal cleared after submit");
    // The dummy client can't reach a real server, so an error is expected.
    assert!(app.last_error.is_some(), "error set by failing RPC");
}

#[test]
fn test_handle_add_input_nonexistent_torrent_falls_through_to_add() {
    use crossterm::event::{KeyCode, KeyModifiers};
    // A .torrent path that does not exist on disk — fs::read returns None,
    // so the code falls through to client.add() which also fails for a dummy client.
    let mut app = empty_app();
    app.modal = Some(Modal::AddLocation {
        url: "/nonexistent/path/that/does/not.torrent".to_string(),
        location: String::new(),
    });
    app.handle_add_input(make_key(KeyCode::Enter, KeyModifiers::NONE));

    assert!(app.modal.is_none(), "modal cleared");
    assert!(app.last_error.is_some(), "error set by failing add");
}

#[test]
fn test_handle_torrent_list_key_select_down_shift() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![
        Torrent {
            id: 1,
            ..Default::default()
        },
        Torrent {
            id: 2,
            ..Default::default()
        },
        Torrent {
            id: 3,
            ..Default::default()
        },
    ];
    app.rebuild_filter();
    app.handle_torrent_list_key(make_key(KeyCode::Down, KeyModifiers::SHIFT));
    assert!(app.selected.contains(&0));
    assert!(app.selected.contains(&1));
    assert_eq!(app.cursor, 1);
}

#[test]
fn test_handle_files_key_help() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.view = View::Files;
    assert!(app.help.is_none());
    app.handle_files_key(make_key(KeyCode::Char('?'), KeyModifiers::NONE));
    assert!(app.help.is_some());
}

#[test]
fn test_auth_modal_tab_switches_field() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: String::new(),
        password: String::new(),
        focused: AuthField::Username,
    });
    app.handle_auth_input(make_key(KeyCode::Tab, KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::Auth {
            focused: AuthField::Password,
            ..
        })
    ));
    app.handle_auth_input(make_key(KeyCode::Tab, KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::Auth {
            focused: AuthField::Username,
            ..
        })
    ));
}

#[test]
fn test_auth_modal_char_input_routes_to_focused_field() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: String::new(),
        password: String::new(),
        focused: AuthField::Username,
    });
    app.handle_auth_input(make_key(KeyCode::Char('u'), KeyModifiers::NONE));
    app.handle_auth_input(make_key(KeyCode::Tab, KeyModifiers::NONE));
    app.handle_auth_input(make_key(KeyCode::Char('p'), KeyModifiers::NONE));
    match &app.modal {
        Some(Modal::Auth {
            username, password, ..
        }) => {
            assert_eq!(username, "u");
            assert_eq!(password, "p");
        }
        _ => panic!("expected Auth modal"),
    }
}

#[test]
fn test_auth_modal_esc_closes_modal() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: "u".into(),
        password: "p".into(),
        focused: AuthField::Username,
    });
    app.handle_auth_input(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn test_auth_modal_backspace_username() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: "ab".into(),
        password: "xy".into(),
        focused: AuthField::Username,
    });
    app.handle_auth_input(make_key(KeyCode::Backspace, KeyModifiers::NONE));
    match &app.modal {
        Some(Modal::Auth {
            username, password, ..
        }) => {
            assert_eq!(username, "a");
            assert_eq!(password, "xy");
        }
        _ => panic!("expected Auth modal"),
    }
}

#[test]
fn test_auth_modal_backspace_password() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: "ab".into(),
        password: "xy".into(),
        focused: AuthField::Password,
    });
    app.handle_auth_input(make_key(KeyCode::Backspace, KeyModifiers::NONE));
    match &app.modal {
        Some(Modal::Auth {
            username, password, ..
        }) => {
            assert_eq!(username, "ab");
            assert_eq!(password, "x");
        }
        _ => panic!("expected Auth modal"),
    }
}

#[test]
fn test_auth_modal_enter_on_username_advances_to_password() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: "user".into(),
        password: "pass".into(),
        focused: AuthField::Username,
    });
    app.handle_auth_input(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::Auth {
            focused: AuthField::Password,
            ..
        })
    ));
}

#[test]
fn test_auth_modal_enter_on_password_submits() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: "user".into(),
        password: "pass".into(),
        focused: AuthField::Password,
    });
    app.handle_auth_input(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn auth_credentials_are_discarded_after_authentication_failure() {
    let server = ScriptedServer::start(vec![crate::test_support::Response::status(
        401,
        "Unauthorized",
    )]);
    let mut app = app_for_server(&server);
    app.modal = Some(Modal::Auth {
        username: "mistyped-user".into(),
        password: "mistyped-password".into(),
        focused: AuthField::Password,
    });

    app.handle_auth_input(make_key(KeyCode::Enter, KeyModifiers::NONE));

    server.request();
    assert!(app.pending_credentials_save.is_none());
    assert!(matches!(app.modal, Some(Modal::Auth { .. })));
}

#[test]
fn test_auth_modal_down_advances_field() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: String::new(),
        password: String::new(),
        focused: AuthField::Username,
    });
    app.handle_auth_input(make_key(KeyCode::Down, KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::Auth {
            focused: AuthField::Password,
            ..
        })
    ));
}

#[test]
fn test_auth_modal_down_noop_on_password() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: String::new(),
        password: String::new(),
        focused: AuthField::Password,
    });
    app.handle_auth_input(make_key(KeyCode::Down, KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::Auth {
            focused: AuthField::Password,
            ..
        })
    ));
}

#[test]
fn test_auth_modal_up_reverses_field() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: String::new(),
        password: String::new(),
        focused: AuthField::Password,
    });
    app.handle_auth_input(make_key(KeyCode::Up, KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::Auth {
            focused: AuthField::Username,
            ..
        })
    ));
}

#[test]
fn test_auth_modal_up_noop_on_username() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.modal = Some(Modal::Auth {
        username: String::new(),
        password: String::new(),
        focused: AuthField::Username,
    });
    app.handle_auth_input(make_key(KeyCode::Up, KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::Auth {
            focused: AuthField::Username,
            ..
        })
    ));
}

#[test]
fn test_handle_torrent_list_key_enter_sets_error_on_dummy() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    torrent_in_list(&mut app);
    app.handle_torrent_list_key(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.last_error.is_some());
    assert!(app.error_since.is_some());
}

#[test]
fn test_handle_torrent_list_key_details_sets_error_on_dummy() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    torrent_in_list(&mut app);
    app.handle_torrent_list_key(make_key(KeyCode::Tab, KeyModifiers::NONE));
    assert!(app.last_error.is_some());
    assert!(app.error_since.is_some());
}

#[test]
fn test_handle_torrent_list_key_pause_stopped_sets_error_on_dummy() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        status: 0, // stopped
        ..Default::default()
    }];
    app.rebuild_filter();
    app.handle_torrent_list_key(make_key(KeyCode::Char('p'), KeyModifiers::NONE));
    assert!(app.last_error.is_some());
    assert!(app.error_since.is_some());
}

#[test]
fn test_handle_torrent_list_key_pause_running_sets_error_on_dummy() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        status: 4, // seeding
        ..Default::default()
    }];
    app.rebuild_filter();
    app.handle_torrent_list_key(make_key(KeyCode::Char('p'), KeyModifiers::NONE));
    assert!(app.last_error.is_some());
    assert!(app.error_since.is_some());
}

#[test]
fn test_handle_torrent_list_key_reannounce_sets_error_on_dummy() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    torrent_in_list(&mut app);
    app.handle_torrent_list_key(make_key(KeyCode::Char('t'), KeyModifiers::NONE));
    assert!(app.last_error.is_some());
    assert!(app.error_since.is_some());
}

#[test]
fn test_handle_torrent_list_key_verify_sets_error_on_dummy() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    torrent_in_list(&mut app);
    app.handle_torrent_list_key(make_key(KeyCode::Char('v'), KeyModifiers::NONE));
    assert!(app.last_error.is_some());
    assert!(app.error_since.is_some());
}

#[test]
fn test_handle_label_input_sets_error_on_dummy() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    torrent_in_list(&mut app);
    app.label_targets = vec![TorrentRef::Id(1)];
    app.label_input = "tag".into();
    app.handle_label_input();
    assert!(app.last_error.is_some());
    assert!(app.error_since.is_some());
}

#[test]
fn test_handle_details_key_reannounce_sets_error_on_dummy() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.detail_torrent = Some(Torrent {
        id: 1,
        ..Default::default()
    });
    app.view = View::Details;
    app.handle_details_key(make_key(KeyCode::Char('t'), KeyModifiers::NONE));
    assert!(app.last_error.is_some());
    assert!(app.error_since.is_some());
}

#[test]
fn test_handle_auth_enter_noop_when_no_modal() {
    let mut app = make_app();
    app.handle_auth_input(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.modal.is_none());
}

#[test]
fn test_handle_tick_triggers_refresh_without_modal() {
    let mut app = make_app();
    assert!(!app.refresh_in_flight);
    app.handle_tick();
    assert!(
        app.refresh_in_flight,
        "handle_tick must trigger a refresh when idle"
    );
}

#[test]
fn test_handle_tick_skips_refresh_during_auth_modal() {
    let mut app = make_app();
    app.modal = Some(Modal::Auth {
        username: String::new(),
        password: String::new(),
        focused: AuthField::Username,
    });
    app.handle_tick();
    assert!(
        !app.refresh_in_flight,
        "handle_tick must not refresh while auth modal is open"
    );
}

#[test]
fn test_handle_tick_skips_refresh_with_help_open() {
    let mut app = make_app();
    app.help = Some(0);
    app.handle_tick();
    assert!(
        !app.refresh_in_flight,
        "handle_tick must not refresh while help is open"
    );
}

#[test]
fn test_tab_completes_change_location_modal() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("completed_dir")).unwrap();

    // Use localhost so complete_location falls back to local filesystem.
    let mut app = App::new(
        TransmissionClient::new("http://localhost:9091/rpc", None, None),
        Config::default(),
    );
    let prefix = format!("{}/comp", dir.path().to_str().unwrap());
    app.modal = Some(Modal::ChangeLocation {
        location: prefix,
        targets: vec![TorrentRef::Id(1)],
    });

    app.handle_add_input(KeyEvent {
        code: KeyCode::Tab,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    });

    match &app.modal {
        Some(Modal::ChangeLocation { location: s, .. }) => {
            assert!(
                s.contains("completed_dir"),
                "Tab should complete to the directory"
            );
        }
        _ => panic!("expected ChangeLocation modal"),
    }
}

#[test]
fn test_tab_completes_add_location_modal() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("download_dir")).unwrap();

    let mut app = App::new(
        TransmissionClient::new("http://localhost:9091/rpc", None, None),
        Config::default(),
    );
    let prefix = format!("{}/down", dir.path().to_str().unwrap());
    app.modal = Some(Modal::AddLocation {
        url: "magnet:?xt=test".to_string(),
        location: prefix,
    });

    app.handle_add_input(KeyEvent {
        code: KeyCode::Tab,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::empty(),
    });

    match &app.modal {
        Some(Modal::AddLocation { location, .. }) => {
            assert!(
                location.contains("download_dir"),
                "Tab should complete to the directory"
            );
        }
        _ => panic!("expected AddLocation modal"),
    }
}

fn app_for_server(server: &ScriptedServer) -> App {
    App::new(
        TransmissionClient::new(&server.url, None, Some(2)),
        Config::default(),
    )
}

fn set_torrents(app: &mut App, torrents: Vec<Torrent>) {
    app.torrents = torrents;
    app.rebuild_filter();
}

#[test]
fn enter_and_details_open_the_requested_torrent_from_rpc() {
    let files_server = ScriptedServer::start(vec![success(serde_json::json!({
        "torrents": [{"id": 7, "name": "from daemon"}]
    }))]);
    let mut files_app = app_for_server(&files_server);
    set_torrents(
        &mut files_app,
        vec![Torrent {
            id: 7,
            hash_string: "a".repeat(40),
            name: "stale".into(),
            ..Default::default()
        }],
    );
    files_app.file_selected.insert(3);

    files_app.handle_torrent_list_key(make_key(KeyCode::Enter, KeyModifiers::NONE));

    assert_eq!(files_app.view, View::Files);
    assert_eq!(
        files_app.detail_torrent.as_ref().unwrap().name,
        "from daemon"
    );
    assert!(files_app.file_selected.is_empty());
    assert_eq!(
        files_server.request().arguments()["ids"],
        serde_json::json!(["a".repeat(40)])
    );

    let details_server = ScriptedServer::start(vec![success(serde_json::json!({
        "torrents": [{"id": 9, "name": "details"}]
    }))]);
    let mut details_app = app_for_server(&details_server);
    set_torrents(
        &mut details_app,
        vec![Torrent {
            id: 9,
            hash_string: "a".repeat(40),
            ..Default::default()
        }],
    );

    details_app.handle_torrent_list_key(make_key(KeyCode::Tab, KeyModifiers::NONE));

    assert_eq!(details_app.view, View::Details);
    assert_eq!(details_app.detail_torrent.as_ref().unwrap().name, "details");
    details_server.request();
}

#[test]
fn missing_torrent_from_daemon_surfaces_user_facing_error() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({"torrents": []})),
        success(serde_json::json!({"torrents": []})),
    ]);
    let mut app = app_for_server(&server);
    set_torrents(
        &mut app,
        vec![Torrent {
            id: 5,
            hash_string: "a".repeat(40),
            ..Default::default()
        }],
    );

    app.handle_torrent_list_key(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.last_error.as_deref(), Some("torrent not found"));
    server.request();

    app.last_error = None;
    app.handle_torrent_list_key(make_key(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.last_error.as_deref(), Some("torrent not found"));
    server.request();
}

#[test]
fn pause_splits_mixed_selection_into_start_and_stop_requests() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({})),
        success(serde_json::json!({})),
    ]);
    let mut app = app_for_server(&server);
    set_torrents(
        &mut app,
        vec![
            Torrent {
                id: 2,
                status: 0,
                ..Default::default()
            },
            Torrent {
                id: 3,
                status: 4,
                ..Default::default()
            },
        ],
    );
    app.selected.extend([0, 1]);

    app.handle_torrent_list_key(make_key(KeyCode::Char('p'), KeyModifiers::NONE));

    let start = server.request();
    let stop = server.request();
    assert_eq!(
        (start.method(), start.arguments()),
        ("torrent-start", &serde_json::json!({"ids": [2]}))
    );
    assert_eq!(
        (stop.method(), stop.arguments()),
        ("torrent-stop", &serde_json::json!({"ids": [3]}))
    );
    assert!(app.selected.is_empty());
}

#[test]
fn torrent_commands_send_selected_ids_and_requested_modes() {
    let server = ScriptedServer::start((0..5).map(|_| success(serde_json::json!({}))).collect());
    let mut app = app_for_server(&server);
    set_torrents(
        &mut app,
        vec![Torrent {
            id: 12,
            sequential_download: false,
            ..Default::default()
        }],
    );

    app.handle_torrent_list_key(make_key(KeyCode::Char('K'), KeyModifiers::SHIFT));
    assert_eq!(server.request().method(), "queue-move-up");
    app.handle_torrent_list_key(make_key(KeyCode::Char('J'), KeyModifiers::SHIFT));
    assert_eq!(server.request().method(), "queue-move-down");

    app.handle_torrent_list_key(make_key(KeyCode::Char('t'), KeyModifiers::NONE));
    assert_eq!(server.request().method(), "torrent-reannounce");
    app.handle_torrent_list_key(make_key(KeyCode::Char('v'), KeyModifiers::NONE));
    assert_eq!(server.request().method(), "torrent-verify");
    app.handle_torrent_list_key(make_key(KeyCode::Char('e'), KeyModifiers::NONE));
    let sequential = server.request();
    assert_eq!(sequential.method(), "torrent-set");
    assert_eq!(sequential.arguments()["sequential_download"], true);
    assert!(app.selected.is_empty());
}

#[test]
fn queue_move_errors_are_visible_to_the_user() {
    let server = ScriptedServer::start(vec![
        crate::test_support::Response::status(503, "Service Unavailable"),
        crate::test_support::Response::status(502, "Bad Gateway"),
    ]);
    let mut app = app_for_server(&server);
    set_torrents(
        &mut app,
        vec![Torrent {
            id: 12,
            ..Default::default()
        }],
    );

    app.handle_torrent_list_key(make_key(KeyCode::Char('K'), KeyModifiers::SHIFT));
    assert_eq!(
        app.last_error.as_deref(),
        Some("HTTP 503 Service Unavailable")
    );
    server.request();

    app.handle_torrent_list_key(make_key(KeyCode::Char('J'), KeyModifiers::SHIFT));
    assert_eq!(app.last_error.as_deref(), Some("HTTP 502 Bad Gateway"));
    server.request();
}

#[test]
fn add_and_change_location_submit_trimmed_modal_values() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({})),
        success(serde_json::json!({})),
    ]);
    let mut app = app_for_server(&server);
    app.modal = Some(Modal::AddLocation {
        url: "magnet:?xt=urn:btih:abc".into(),
        location: " /downloads ".into(),
    });
    app.handle_add_input(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        server.request().arguments(),
        &serde_json::json!({
            "filename": "magnet:?xt=urn:btih:abc",
            "download-dir": "/downloads"
        })
    );
    assert!(app.modal.is_none());

    set_torrents(
        &mut app,
        vec![Torrent {
            id: 4,
            ..Default::default()
        }],
    );
    app.modal = Some(Modal::ChangeLocation {
        location: " /archive ".into(),
        targets: vec![TorrentRef::Hash("a".repeat(40))],
    });
    app.handle_add_input(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        server.request().arguments(),
        &serde_json::json!({"ids": ["a".repeat(40)], "location": "/archive", "move": true})
    );
}

#[test]
fn label_submission_normalizes_values_then_refreshes_torrents() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({})),
        success(serde_json::json!({"torrents": [{"id": 6, "labels": ["linux", "iso"]}]})),
    ]);
    let mut app = app_for_server(&server);
    set_torrents(
        &mut app,
        vec![Torrent {
            id: 6,
            ..Default::default()
        }],
    );
    app.label_editing = true;
    app.label_targets = vec![TorrentRef::Hash("a".repeat(40))];
    app.label_input = " linux, , iso ".into();

    app.handle_label_input();

    let labels = server.request();
    assert_eq!(
        labels.arguments()["labels"],
        serde_json::json!(["linux", "iso"])
    );
    assert_eq!(server.request().method(), "torrent-get");
    assert_eq!(app.torrents[0].labels, ["linux", "iso"]);
    assert!(!app.label_editing);
    assert!(app.label_input.is_empty());
}

#[test]
fn files_and_details_reannounce_the_active_torrent() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({})),
        success(serde_json::json!({})),
    ]);
    let mut app = app_for_server(&server);
    app.detail_torrent = Some(Torrent {
        id: 33,
        hash_string: HASH_A.into(),
        ..Default::default()
    });

    app.handle_files_key(make_key(KeyCode::Char('t'), KeyModifiers::NONE));
    let files = server.request();
    assert_eq!(files.arguments()["ids"], serde_json::json!([HASH_A]));

    app.handle_details_key(make_key(KeyCode::Char('t'), KeyModifiers::NONE));
    let details = server.request();
    assert_eq!(details.arguments()["ids"], serde_json::json!([HASH_A]));
}

#[cfg(feature = "rsync")]
#[test]
fn rsync_view_keys_refresh_and_return_to_torrent_list() {
    let mut app = make_app();
    app.view = View::Rsync;

    app.handle_key(make_key(KeyCode::Char('R'), KeyModifiers::SHIFT));
    assert_eq!(app.view, View::Rsync);
    app.handle_key(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.view, View::TorrentList);
}

#[test]
fn torrent_list_routes_modal_and_label_input_before_global_shortcuts() {
    let mut app = make_app();
    app.modal = Some(Modal::Auth {
        username: String::new(),
        password: String::new(),
        focused: AuthField::Username,
    });
    app.handle_key(make_key(KeyCode::Char('a'), KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::Auth { ref username, .. }) if username == "a"
    ));

    app.modal = Some(Modal::AddUrl(String::new()));
    app.handle_torrent_list_key(make_key(KeyCode::Char('m'), KeyModifiers::NONE));
    assert!(matches!(app.modal, Some(Modal::AddUrl(ref url)) if url == "m"));

    app.modal = None;
    app.label_editing = true;
    app.label_input = "unused-without-targets".into();
    app.handle_torrent_list_key(make_key(KeyCode::Enter, KeyModifiers::NONE));
    assert!(!app.label_editing);
    assert!(app.label_input.is_empty());
    assert!(app.modal.is_none());
}

#[test]
fn add_input_edits_each_text_modal_and_ignores_unrelated_keys() {
    let mut app = make_app();

    app.modal = Some(Modal::AddUrl("ab".into()));
    app.handle_add_input(make_key(KeyCode::Backspace, KeyModifiers::NONE));
    assert!(matches!(app.modal, Some(Modal::AddUrl(ref value)) if value == "a"));

    app.modal = Some(Modal::ChangeLocation {
        location: "/downloads/x".into(),
        targets: vec![TorrentRef::Id(1)],
    });
    app.handle_add_input(make_key(KeyCode::Backspace, KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::ChangeLocation { ref location, .. }) if location == "/downloads/"
    ));

    app.modal = Some(Modal::Filter);
    app.handle_add_input(make_key(KeyCode::Backspace, KeyModifiers::NONE));
    assert!(matches!(app.modal, Some(Modal::Filter)));

    app.handle_add_input(make_key(KeyCode::F(1), KeyModifiers::NONE));
    assert!(matches!(app.modal, Some(Modal::Filter)));
}

#[test]
fn file_reannounce_errors_are_visible_to_the_user() {
    let server = ScriptedServer::start(vec![crate::test_support::Response::status(
        503,
        "Service Unavailable",
    )]);
    let mut app = app_for_server(&server);
    app.detail_torrent = Some(Torrent {
        id: 44,
        hash_string: HASH_A.into(),
        ..Default::default()
    });

    app.handle_files_key(make_key(KeyCode::Char('t'), KeyModifiers::NONE));

    assert_eq!(
        app.last_error.as_deref(),
        Some("HTTP 503 Service Unavailable")
    );
    assert_eq!(
        server.request().arguments()["ids"],
        serde_json::json!([HASH_A])
    );
}

#[test]
fn confirm_remove_keeps_target_id_when_refresh_removes_or_reorders_torrent() {
    let hash_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let hash_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let server = ScriptedServer::start(vec![success(serde_json::json!({}))]);
    let mut app = app_for_server(&server);
    set_torrents(
        &mut app,
        vec![
            Torrent {
                id: 10,
                hash_string: hash_a.into(),
                name: "alpha".into(),
                ..Default::default()
            },
            Torrent {
                id: 20,
                hash_string: hash_b.into(),
                name: "beta".into(),
                ..Default::default()
            },
        ],
    );
    app.cursor = 0;

    // User opens remove confirmation while cursor points at torrent 10.
    app.handle_torrent_list_key(make_key(KeyCode::Char('d'), KeyModifiers::NONE));

    // A background refresh removes torrent 10, shifting torrent 20 into row 0.
    set_torrents(
        &mut app,
        vec![Torrent {
            id: 20,
            hash_string: hash_b.into(),
            name: "beta".into(),
            ..Default::default()
        }],
    );

    app.handle_torrent_list_key(make_key(KeyCode::Char('y'), KeyModifiers::NONE));
    let req = server.request();
    assert_eq!(req.method(), "torrent-remove");
    assert_eq!(req.arguments()["ids"], serde_json::json!([hash_a]));
    assert_eq!(
        req.arguments()["delete-local-data"],
        serde_json::json!(false)
    );
}

#[test]
fn confirm_delete_files_keeps_target_id_when_refresh_reorders_list() {
    let hash_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let hash_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let server = ScriptedServer::start(vec![success(serde_json::json!({}))]);
    let mut app = app_for_server(&server);
    set_torrents(
        &mut app,
        vec![
            Torrent {
                id: 10,
                hash_string: hash_a.into(),
                name: "alpha".into(),
                ..Default::default()
            },
            Torrent {
                id: 20,
                hash_string: hash_b.into(),
                name: "beta".into(),
                ..Default::default()
            },
        ],
    );
    app.cursor = 0;

    app.handle_torrent_list_key(make_key(KeyCode::Char('D'), KeyModifiers::SHIFT));

    // Refresh puts torrent 20 at row 0.
    set_torrents(
        &mut app,
        vec![
            Torrent {
                id: 20,
                hash_string: hash_b.into(),
                name: "beta".into(),
                ..Default::default()
            },
            Torrent {
                id: 10,
                hash_string: hash_a.into(),
                name: "alpha".into(),
                ..Default::default()
            },
        ],
    );

    app.handle_torrent_list_key(make_key(KeyCode::Char('y'), KeyModifiers::NONE));
    let req = server.request();
    assert_eq!(req.method(), "torrent-remove");
    assert_eq!(req.arguments()["ids"], serde_json::json!([hash_a]));
    assert_eq!(
        req.arguments()["delete-local-data"],
        serde_json::json!(true)
    );
}

#[test]
fn remove_and_delete_refuse_torrent_with_missing_hash_string() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    set_torrents(
        &mut app,
        vec![Torrent {
            id: 42,
            name: "no-hash".into(),
            ..Default::default()
        }],
    );

    app.handle_torrent_list_key(make_key(KeyCode::Char('d'), KeyModifiers::NONE));
    assert!(app.modal.is_none());
    assert_eq!(
        app.last_error.as_deref(),
        Some("cannot remove torrent: missing hashString")
    );

    app.last_error = None;
    app.handle_torrent_list_key(make_key(KeyCode::Char('D'), KeyModifiers::SHIFT));
    assert!(app.modal.is_none());
    assert_eq!(
        app.last_error.as_deref(),
        Some("cannot remove torrent: missing hashString")
    );
}

#[test]
fn change_location_prefills_from_single_selected_row() {
    let hash_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    set_torrents(
        &mut app,
        vec![
            Torrent {
                id: 1,
                hash_string: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                name: "a".into(),
                download_dir: "/first".into(),
                ..Default::default()
            },
            Torrent {
                id: 2,
                hash_string: hash_b.into(),
                name: "b".into(),
                download_dir: "/second".into(),
                ..Default::default()
            },
        ],
    );
    app.cursor = 0;
    app.selected.insert(1);

    app.handle_torrent_list_key(make_key(KeyCode::Char('m'), KeyModifiers::NONE));
    assert!(matches!(
        app.modal,
        Some(Modal::ChangeLocation {
            ref location,
            ref targets,
        }) if location == "/second" && targets == &[TorrentRef::Hash(hash_b.into())]
    ));
}

#[test]
fn move_and_labels_refuse_torrent_with_missing_hash_string() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    set_torrents(
        &mut app,
        vec![Torrent {
            id: 42,
            name: "no-hash".into(),
            ..Default::default()
        }],
    );

    app.handle_torrent_list_key(make_key(KeyCode::Char('m'), KeyModifiers::NONE));
    assert!(app.modal.is_none());
    assert_eq!(
        app.last_error.as_deref(),
        Some("cannot move torrent: missing hashString")
    );

    app.last_error = None;
    app.handle_torrent_list_key(make_key(KeyCode::Char('L'), KeyModifiers::SHIFT));
    assert!(!app.label_editing);
    assert_eq!(
        app.last_error.as_deref(),
        Some("cannot edit labels: missing hashString")
    );
}

#[test]
fn label_editing_esc_clears_captured_targets() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.label_editing = true;
    app.label_input = "tag".into();
    app.label_targets = vec![TorrentRef::Hash("aaaa".into())];

    app.handle_torrent_list_key(make_key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!app.label_editing);
    assert!(app.label_input.is_empty());
    assert!(app.label_targets.is_empty());
}

#[test]
fn change_location_and_labels_keep_target_ids_after_refresh_reorder() {
    let hash_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let hash_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let hash_c = "cccccccccccccccccccccccccccccccccccccccc";
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({})),
        success(serde_json::json!({})),
        success(serde_json::json!({"torrents": []})),
    ]);
    let mut app = app_for_server(&server);
    set_torrents(
        &mut app,
        vec![
            Torrent {
                id: 10,
                hash_string: hash_a.into(),
                name: "alpha".into(),
                download_dir: "/old".into(),
                ..Default::default()
            },
            Torrent {
                id: 20,
                hash_string: hash_b.into(),
                name: "beta".into(),
                download_dir: "/other".into(),
                ..Default::default()
            },
        ],
    );
    app.cursor = 0;

    // Open change-location modal targeting torrent 10.
    app.handle_torrent_list_key(make_key(KeyCode::Char('m'), KeyModifiers::NONE));
    set_torrents(
        &mut app,
        vec![Torrent {
            id: 20,
            hash_string: hash_b.into(),
            name: "beta".into(),
            ..Default::default()
        }],
    );
    app.handle_add_input(make_key(KeyCode::Enter, KeyModifiers::NONE));
    let loc_req = server.request();
    assert_eq!(loc_req.method(), "torrent-set-location");
    assert_eq!(loc_req.arguments()["ids"], serde_json::json!([hash_a]));

    // Open label editor targeting torrent 20, then replace list with torrent 30.
    app.cursor = 0;
    app.handle_torrent_list_key(make_key(KeyCode::Char('L'), KeyModifiers::SHIFT));
    set_torrents(
        &mut app,
        vec![Torrent {
            id: 30,
            hash_string: hash_c.into(),
            name: "gamma".into(),
            ..Default::default()
        }],
    );
    app.handle_label_input();
    let lbl_req = server.request();
    assert_eq!(lbl_req.method(), "torrent-set");
    assert_eq!(lbl_req.arguments()["ids"], serde_json::json!([hash_b]));
}

#[test]
fn confirm_delete_uses_hash_across_daemon_restart_with_swapped_ids() {
    use crate::test_support::Response;
    let hash_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let hash_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    let server = ScriptedServer::start(vec![
        // Initial session negotiation (sid-1) + full snapshot
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-1"),
        success(serde_json::json!({
            "torrents": [
                {"id": 1, "hashString": hash_a, "name": "alpha", "downloadDir": "/dl"},
                {"id": 2, "hashString": hash_b, "name": "beta", "downloadDir": "/dl"}
            ]
        })),
        // Daemon restarts with sid-2 and swapped numeric IDs during refresh
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-2"),
        success(serde_json::json!({
            "torrents": [
                {"id": 1, "hashString": hash_b, "name": "beta", "downloadDir": "/dl"},
                {"id": 2, "hashString": hash_a, "name": "alpha", "downloadDir": "/dl"}
            ],
            "removed": []
        })),
        // Confirm delete-files sends hash_a, never numeric id 1
        success(serde_json::json!({})),
    ]);
    let mut app = app_for_server(&server);
    app.refresh_torrents();
    assert_eq!(app.torrents[0].hash_string, hash_a);

    // User opens DeleteFiles prompt while cursor is on alpha (id 1, hash_a).
    app.cursor = 0;
    app.handle_torrent_list_key(make_key(KeyCode::Char('D'), KeyModifiers::SHIFT));

    // Daemon restarts and reassigns numeric IDs: id 1 is now beta (hash_b).
    app.refresh_tx
        .send(RefreshMsg::TorrentsDelta {
            result: app
                .client
                .get_torrents_delta_with_epoch(TORRENT_LIST_FIELDS),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();
    assert_ne!(
        app.client.session_epoch(),
        0,
        "409 with new session ID must bump session_epoch"
    );

    // User confirms deletion: must send hash_a, never numeric 1.
    app.handle_torrent_list_key(make_key(KeyCode::Char('y'), KeyModifiers::NONE));

    let _init_409 = server.request();
    let _init_get = server.request();
    let _restart_409 = server.request();
    let _restart_get = server.request();
    let remove_req = server.request();
    assert_eq!(remove_req.method(), "torrent-remove");
    assert_eq!(remove_req.arguments()["ids"], serde_json::json!([hash_a]));
    assert_eq!(
        remove_req.arguments()["delete-local-data"],
        serde_json::json!(true)
    );
}

#[test]
fn pause_after_session_change_refuses_stale_numeric_id_and_prefers_hash() {
    use crate::test_support::Response;
    let hash_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    let server = ScriptedServer::start(vec![
        // Establish sid-1 and cache one running row without hashString + one with hashString.
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-1"),
        success(serde_json::json!({
            "torrents": [
                {"id": 7, "name": "no-hash-running", "status": 4},
                {"id": 8, "hashString": hash_a, "name": "hashed-running", "status": 4}
            ]
        })),
        // Daemon restarts with sid-2 (discovered via session-stats before next full list).
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-2"),
        success(serde_json::json!({"torrentCount": 2, "downloadSpeed": 0})),
        // Only the hash-based pause should ever reach the server.
        success(serde_json::json!({})),
    ]);
    let mut app = app_for_server(&server);
    app.refresh_torrents();
    assert_eq!(app.last_session_epoch, 0);

    // Session changes before next full-list refresh.
    app.client.session_stats().unwrap();
    assert_eq!(app.client.session_epoch(), 1);
    assert_eq!(app.last_session_epoch, 0);

    // Pressing 'p' on row 0 (no hashString) MUST be refused locally without sending torrent-stop.
    app.cursor = 0;
    app.handle_torrent_list_key(make_key(KeyCode::Char('p'), KeyModifiers::NONE));
    assert!(
        app.last_error
            .as_deref()
            .is_some_and(|e| e.contains("daemon session changed")),
        "expected stale-session refusal, got: {:?}",
        app.last_error
    );

    // Pressing 'p' on row 1 (has hashString) sends hash_a, never numeric id 8.
    app.last_error = None;
    app.cursor = 1;
    app.handle_torrent_list_key(make_key(KeyCode::Char('p'), KeyModifiers::NONE));
    assert!(app.last_error.is_none());

    let _init_409 = server.request();
    let _init_get = server.request();
    let _stats_409 = server.request();
    let _stats_ok = server.request();
    let stop_req = server.request();
    assert_eq!(stop_req.method(), "torrent-stop");
    assert_eq!(stop_req.arguments()["ids"], serde_json::json!([hash_a]));
}

#[test]
fn files_and_details_open_by_hash_when_restart_reuses_the_id() {
    use crate::test_support::{HASH_A, restarted_daemon};
    for key in [KeyCode::Enter, KeyCode::Tab] {
        let server = restarted_daemon("/a", "/b");
        let mut app = app_for_server(&server);
        let stale = Torrent {
            id: 7,
            hash_string: HASH_A.into(),
            ..Default::default()
        };
        set_torrents(&mut app, vec![stale.clone()]);
        app.handle_torrent_list_key(make_key(key, KeyModifiers::NONE));
        assert_eq!(app.detail_torrent.as_ref().unwrap().name, "alpha");

        // A row without a hash is refused before any request.
        server.received();
        app.view = View::TorrentList;
        set_torrents(
            &mut app,
            vec![Torrent {
                hash_string: String::new(),
                ..stale
            }],
        );
        app.handle_torrent_list_key(make_key(key, KeyModifiers::NONE));
        assert_eq!(app.view, View::TorrentList);
        assert_eq!(
            app.last_error.as_deref(),
            Some("cannot open torrent: missing hashString")
        );
        assert!(server.received().is_empty());
    }
}

#[test]
fn files_and_details_refuse_reannounce_without_a_hash() {
    for view in [View::Files, View::Details] {
        let server = ScriptedServer::start(vec![success(serde_json::json!({}))]);
        let mut app = app_for_server(&server);
        app.detail_torrent = Some(Torrent {
            id: 7,
            ..Default::default()
        });
        app.view = view;

        app.handle_key(make_key(KeyCode::Char('t'), KeyModifiers::NONE));

        assert_eq!(
            app.last_error.as_deref(),
            Some("cannot reannounce torrent: missing hashString"),
            "{view:?}"
        );
        assert!(server.received().is_empty(), "{view:?}");
    }
}

#[test]
fn numeric_id_commands_need_the_session_epoch_of_the_list() {
    use crate::test_support::Response;
    let commands = [
        (View::TorrentList, KeyCode::Char('t'), "torrent-reannounce"),
        (View::TorrentList, KeyCode::Char('v'), "torrent-verify"),
        (View::TorrentList, KeyCode::Char('K'), "queue-move-up"),
        (View::TorrentList, KeyCode::Char('J'), "queue-move-down"),
        (View::TorrentList, KeyCode::Char('e'), "torrent-set"),
        (View::TorrentList, KeyCode::Char('p'), "torrent-stop"),
    ];
    for (view, code, method) in commands {
        let server = ScriptedServer::start(vec![
            Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-1"),
            success(serde_json::json!({"torrents": [{"id": 7, "status": 4}]})),
            success(serde_json::json!({})),
            Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-2"),
            success(serde_json::json!({})),
            // Only a command that ignores the session epoch gets this answer.
            success(serde_json::json!({})),
        ]);
        let mut app = app_for_server(&server);
        app.refresh_torrents();
        app.detail_torrent = Some(app.torrents[0].clone());
        app.view = view;
        let mods = match code {
            KeyCode::Char(c) if c.is_uppercase() => KeyModifiers::SHIFT,
            _ => KeyModifiers::NONE,
        };

        // Same session: the numeric ID is a valid fallback.
        app.handle_key(make_key(code, mods));
        assert_eq!(app.last_error, None, "{view:?} {method}");
        let sent = server.received().pop().unwrap();
        assert_eq!(sent.method(), method, "{view:?}");
        assert_eq!(sent.arguments()["ids"], serde_json::json!([7]));

        // Another request sees the restart before the list is refreshed.
        app.client.session_stats().unwrap();
        server.received();
        app.handle_key(make_key(code, mods));
        assert!(
            app.last_error
                .as_deref()
                .is_some_and(|e| e.contains("daemon session changed")),
            "{view:?} {method}: {:?}",
            app.last_error
        );
        assert!(server.received().is_empty(), "{view:?} {method}");
    }
}
