#![allow(unused_imports)]
use super::*;
use crate::client::TransmissionClient;
use crate::config::Config;
use crate::protocol::{FreeSpace, SessionStats, Torrent, TrackerStats};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

#[test]
fn test_target_ids_cursor() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    let t1 = Torrent {
        id: 1,
        ..Default::default()
    };
    let t2 = Torrent {
        id: 2,
        ..Default::default()
    };
    app.torrents = vec![t1, t2];
    app.rebuild_filter();

    app.cursor = 0;
    assert_eq!(app.target_ids(), vec![1]);

    app.cursor = 1;
    assert_eq!(app.target_ids(), vec![2]);
}

#[test]
fn test_target_ids_selected() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    let t1 = Torrent {
        id: 10,
        ..Default::default()
    };
    let t2 = Torrent {
        id: 20,
        ..Default::default()
    };
    let t3 = Torrent {
        id: 30,
        ..Default::default()
    };
    app.torrents = vec![t1, t2, t3];
    app.rebuild_filter();

    app.selected.insert(0);
    app.selected.insert(2);
    let mut ids = app.target_ids();
    ids.sort();
    assert_eq!(ids, vec![10, 30]);
}

#[test]
fn test_clamp_cursor() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    // Empty list: cursor stays 0
    app.cursor = 5;
    app.clamp_cursor();
    assert_eq!(app.cursor, 0);

    let t1 = Torrent {
        id: 1,
        ..Default::default()
    };
    let t2 = Torrent {
        id: 2,
        ..Default::default()
    };
    app.torrents = vec![t1, t2];
    app.rebuild_filter();

    app.cursor = 10;
    app.clamp_cursor();
    assert_eq!(app.cursor, 1);

    app.cursor = 1;
    app.clamp_cursor();
    assert_eq!(app.cursor, 1);
}

#[test]
fn test_file_target_indices_cursor() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.file_cursor = 3;
    assert_eq!(app.file_target_indices(), vec![3]);
}

#[test]
fn test_target_ids_from_labels() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );

    let t = Torrent {
        id: 10,
        labels: vec!["foo".into(), "bar".into()],
        ..Default::default()
    };
    app.torrents = vec![t];
    app.rebuild_filter();

    assert!(!app.label_editing);
    assert!(app.label_input.is_empty());

    app.cursor = 0;
    app.selected.insert(0);

    // Edit labels trigger
    app.label_input = "foo, bar, baz".into();
    app.label_targets = vec![TorrentRef::Id(10)];
    app.label_editing = true;

    // Actually submit the labels
    app.handle_label_input();

    // Should close label editing
    assert!(!app.label_editing);
    assert!(app.label_input.is_empty());

    // The dummy client will return an error because it's a dummy HTTP agent
    assert!(app.last_error.is_some());
}

#[test]
fn test_file_target_indices_selected() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.file_selected.insert(1);
    app.file_selected.insert(4);
    let mut idxs = app.file_target_indices();
    idxs.sort();
    assert_eq!(idxs, vec![1, 4]);
}

#[test]
fn test_move_down_empty_list_does_not_populate_selected() {
    let mut cursor: usize = 0;
    let mut selected = BTreeSet::new();
    App::move_down(&mut cursor, &mut selected, 0, true);
    assert!(
        selected.is_empty(),
        "move_down on empty list must not insert into selected"
    );
    assert_eq!(cursor, 0);
}

#[test]
fn test_move_up_empty_list_does_not_populate_selected() {
    let mut cursor: usize = 0;
    let mut selected = BTreeSet::new();
    App::move_up(&mut cursor, &mut selected, 0, true);
    assert!(
        selected.is_empty(),
        "move_up on empty list must not insert into selected"
    );
    assert_eq!(cursor, 0);
}

#[test]
fn test_clamp_file_cursor_no_torrent() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.file_cursor = 5;
    app.clamp_file_cursor();
    assert_eq!(app.file_cursor, 0);
}

#[test]
fn test_clamp_file_cursor_with_files() {
    use crate::protocol::TorrentFile;
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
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
        ],
        ..Default::default()
    });
    app.file_cursor = 10;
    app.clamp_file_cursor();
    assert_eq!(app.file_cursor, 1);
}

use proptest::prelude::*;

proptest! {
    #[test]
    fn prop_clamp_cursor_never_out_of_bounds(
        num_torrents in 0..1000usize,
        initial_cursor in 0..2000usize
    ) {
        let mut app = App::new(
            TransmissionClient::new("http://dummy", None, None),
            Config::default(),
        );
        app.torrents = vec![Torrent::default(); num_torrents];
        app.rebuild_filter();
        app.cursor = initial_cursor;
        app.clamp_cursor();

        if num_torrents == 0 {
            assert_eq!(app.cursor, 0);
        } else {
            assert!(app.cursor < num_torrents);
            if initial_cursor < num_torrents {
                assert_eq!(app.cursor, initial_cursor);
            } else {
                assert_eq!(app.cursor, num_torrents - 1);
            }
        }
    }
}

proptest! {
    #[test]
    fn prop_clamp_file_cursor_never_out_of_bounds(
        num_files in 0..1000usize,
        initial_cursor in 0..2000usize
    ) {
        use crate::protocol::TorrentFile;
        let mut app = App::new(
            TransmissionClient::new("http://dummy", None, None),
            Config::default(),
        );
        app.detail_torrent = Some(Torrent {
            files: vec![TorrentFile::default(); num_files],
            ..Default::default()
        });
        app.file_cursor = initial_cursor;
        app.clamp_file_cursor();

        if num_files == 0 {
            assert_eq!(app.file_cursor, 0);
        } else {
            assert!(app.file_cursor < num_files);
            if initial_cursor < num_files {
                assert_eq!(app.file_cursor, initial_cursor);
            } else {
                assert_eq!(app.file_cursor, num_files - 1);
            }
        }
    }
}

#[test]
fn target_refs_prefers_hash_and_supports_multi_selection() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![
        Torrent {
            id: 1,
            hash_string: "aaaa".into(),
            ..Default::default()
        },
        Torrent {
            id: 2,
            ..Default::default()
        },
    ];
    app.rebuild_filter();

    // Cursor on row 0 returns hash.
    app.cursor = 0;
    assert_eq!(app.target_refs(), vec![TorrentRef::Hash("aaaa".into())]);

    // Multi-selection includes both hash and numeric ID fallback for non-destructive ops.
    app.selected.insert(0);
    app.selected.insert(1);
    assert_eq!(
        app.target_refs(),
        vec![TorrentRef::Hash("aaaa".into()), TorrentRef::Id(2)]
    );
}
