#![allow(unused_imports)]
use super::*;
use crate::client::TransmissionClient;
use crate::config::Config;
use crate::protocol::{FreeSpace, SessionStats, Torrent, TrackerStats};
use crate::test_support::{Response, ScriptedServer, success};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

fn make_app() -> App {
    App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    )
}

fn app_for_server(server: &ScriptedServer) -> App {
    App::new(
        TransmissionClient::new(&server.url, None, Some(2)),
        Config::default(),
    )
}

#[test]
fn refresh_detail_missing_torrent_clears_file_state() {
    let server = ScriptedServer::start(vec![success(serde_json::json!({"torrents": []}))]);
    let mut app = app_for_server(&server);
    app.view = View::Files;
    app.detail_torrent = Some(Torrent {
        id: 42,
        hash_string: "a".repeat(40),
        name: "some-torrent".into(),
        ..Default::default()
    });
    app.file_cursor = 3;
    app.file_selected.extend([1, 2]);

    app.refresh_detail();

    let request = server.request();
    assert_eq!(request.method(), "torrent-get");
    assert_eq!(
        request.arguments()["ids"],
        serde_json::json!(["a".repeat(40)])
    );
    assert!(app.detail_torrent.is_none());
    assert_eq!(app.file_cursor, 0);
    assert!(app.file_selected.is_empty());
    assert_eq!(app.view, View::TorrentList);
}

#[test]
fn test_drain_torrents_ok_persists_pending_credentials() {
    let mut app = make_app();
    app.pending_credentials_save = Some(("user".into(), "password".into()));
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((vec![], 0)),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert!(app.pending_credentials_save.is_none());
}

#[test]
fn test_drain_torrents_ok_updates_list_and_clears_error() {
    let mut app = make_app();
    app.last_error = Some("stale error".into());

    let torrents = vec![
        Torrent {
            id: 2,
            name: "beta".into(),
            ..Default::default()
        },
        Torrent {
            id: 1,
            name: "alpha".into(),
            ..Default::default()
        },
    ];
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((torrents, 0)),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert_eq!(app.torrents.len(), 2);
    assert!(app.last_error.is_none(), "error must be cleared on success");
}

#[test]
fn background_torrent_refresh_keeps_selection_and_cursor_by_torrent_id() {
    let mut app = make_app();
    app.sort_column = SortColumn::Name;
    app.sort_ascending = true;
    app.torrents = vec![
        Torrent {
            id: 10,
            name: "Alpha".into(),
            ..Default::default()
        },
        Torrent {
            id: 20,
            name: "Beta".into(),
            ..Default::default()
        },
    ];
    app.rebuild_filter();
    app.selected.insert(0);
    app.cursor = 1;

    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((
                vec![
                    Torrent {
                        id: 10,
                        name: "Zulu".into(),
                        ..Default::default()
                    },
                    Torrent {
                        id: 20,
                        name: "Alpha".into(),
                        ..Default::default()
                    },
                ],
                0,
            )),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert_eq!(app.target_ids(), vec![10]);
    assert_eq!(app.cursor, 0);
    assert_eq!(app.torrents[app.filtered_indices[app.cursor]].id, 20);
}

#[test]
fn test_drain_torrents_403_discards_pending_credentials() {
    let mut app = make_app();
    app.pending_credentials_save = Some(("user".into(), "password".into()));
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Err("HTTP 403 Forbidden".into()),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert!(app.pending_credentials_save.is_none());
}

#[test]
fn test_drain_torrents_err_sets_last_error() {
    let mut app = make_app();
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Err("connection refused".into()),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert_eq!(app.last_error.as_deref(), Some("connection refused"));
    assert!(
        app.torrents.is_empty(),
        "torrent list must stay empty on error"
    );
}

#[test]
fn test_drain_detail_ok_some_updates_detail_torrent() {
    let mut app = make_app();
    let t = Torrent {
        id: 42,
        hash_string: "a".repeat(40),
        name: "updated".into(),
        ..Default::default()
    };
    app.detail_torrent = Some(Torrent {
        name: "stale".into(),
        ..t.clone()
    });
    app.refresh_tx
        .send(RefreshMsg::Detail {
            hash: "a".repeat(40),
            generation: 0,
            result: Box::new(Ok(Some(t))),
        })
        .unwrap();
    app.drain_results();

    assert_eq!(app.detail_torrent.as_ref().unwrap().id, 42);
    assert_eq!(app.detail_torrent.as_ref().unwrap().name, "updated");
}

#[test]
fn test_drain_detail_ok_none_resets_to_torrent_list() {
    let mut app = make_app();
    app.view = View::Files;
    app.detail_torrent = Some(Torrent {
        id: 7,
        hash_string: "a".repeat(40),
        ..Default::default()
    });
    app.file_cursor = 3;
    app.file_selected.insert(1);

    app.refresh_tx
        .send(RefreshMsg::Detail {
            hash: "a".repeat(40),
            generation: 0,
            result: Box::new(Ok(None)),
        })
        .unwrap();
    app.drain_results();

    assert!(app.detail_torrent.is_none());
    assert_eq!(app.view, View::TorrentList);
    assert_eq!(app.file_cursor, 0);
    assert!(app.file_selected.is_empty());
}

#[test]
fn test_drain_detail_err_sets_last_error() {
    let mut app = make_app();
    app.refresh_tx
        .send(RefreshMsg::Detail {
            hash: "a".repeat(40),
            generation: 0,
            result: Box::new(Err("timeout".into())),
        })
        .unwrap();
    app.drain_results();

    assert_eq!(app.last_error.as_deref(), Some("timeout"));
}

#[test]
fn test_drain_stats_updates_fields_and_clears_in_flight() {
    use crate::protocol::{FreeSpace, SessionStats};

    let mut app = make_app();
    app.refresh_in_flight = true;

    let stats = SessionStats {
        torrent_count: 5,
        download_speed: 100,
        ..Default::default()
    };
    let free = FreeSpace {
        size_bytes: 999,
        ..Default::default()
    };

    app.refresh_tx
        .send(RefreshMsg::Stats {
            stats: Some(stats),
            free: Some(free),
            default_dir: Some("/downloads".into()),
        })
        .unwrap();
    app.drain_results();

    assert!(
        !app.refresh_in_flight,
        "Stats message must clear refresh_in_flight"
    );
    assert_eq!(app.stats.as_ref().unwrap().torrent_count, 5);
    assert_eq!(app.free.as_ref().unwrap().size_bytes, 999);
    assert_eq!(app.default_download_dir.as_deref(), Some("/downloads"));
}

#[test]
fn test_pending_url_save_consumed_on_first_success() {
    let mut app = make_app().with_pending_url_save(Some("http://myserver/transmission/rpc".into()));

    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((vec![], 0)),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert!(
        app.pending_url_save.is_none(),
        "pending_url_save must be cleared after first success"
    );

    // Second success must not panic (nothing left to save).
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((vec![], 0)),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();
}

#[test]
fn test_pending_url_save_not_triggered_on_error() {
    let mut app = make_app().with_pending_url_save(Some("http://myserver/transmission/rpc".into()));

    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Err("refused".into()),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert!(
        app.pending_url_save.is_some(),
        "pending_url_save must not be consumed on a failed refresh"
    );
}

#[test]
fn test_drain_stats_none_fields_do_not_overwrite() {
    use crate::protocol::{FreeSpace, SessionStats};

    let mut app = make_app();
    app.stats = Some(SessionStats {
        torrent_count: 3,
        ..Default::default()
    });
    app.free = Some(FreeSpace {
        size_bytes: 500,
        ..Default::default()
    });
    app.default_download_dir = Some("/existing".into());

    app.refresh_tx
        .send(RefreshMsg::Stats {
            stats: None,
            free: None,
            default_dir: None,
        })
        .unwrap();
    app.drain_results();

    assert_eq!(
        app.stats.as_ref().unwrap().torrent_count,
        3,
        "stats must not be cleared when None"
    );
    assert_eq!(
        app.free.as_ref().unwrap().size_bytes,
        500,
        "free must not be cleared when None"
    );
    assert_eq!(
        app.default_download_dir.as_deref(),
        Some("/existing"),
        "dir must not be cleared when None"
    );
}

#[test]
fn test_trigger_refresh_guard_noop_when_in_flight() {
    let mut app = make_app();
    assert!(!app.refresh_in_flight);

    app.trigger_refresh();
    assert!(app.refresh_in_flight);
    let tick_after_first = app.free_space_tick;

    app.trigger_refresh();
    assert_eq!(
        app.free_space_tick, tick_after_first,
        "second trigger_refresh must be a no-op: free_space_tick must not advance"
    );
}

#[test]
fn test_drain_multiple_messages_all_applied() {
    use crate::protocol::SessionStats;

    let mut app = make_app();
    app.refresh_in_flight = true;

    let torrents = vec![Torrent {
        id: 1,
        name: "foo".into(),
        ..Default::default()
    }];
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((torrents, 0)),
            has_trackers: false,
        })
        .unwrap();
    app.refresh_tx
        .send(RefreshMsg::Stats {
            stats: Some(SessionStats {
                torrent_count: 1,
                ..Default::default()
            }),
            free: None,
            default_dir: None,
        })
        .unwrap();
    app.drain_results();

    assert_eq!(app.torrents.len(), 1);
    assert_eq!(app.stats.as_ref().unwrap().torrent_count, 1);
    assert!(!app.refresh_in_flight);
}

#[test]
fn test_drain_results_401_opens_auth_modal() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.refresh_in_flight = true;
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Err("HTTP 401 Unauthorized".into()),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();
    assert!(matches!(app.modal, Some(Modal::Auth { .. })));
    assert!(app.last_error.is_none());
}

#[test]
fn test_drain_results_detail_401_opens_auth_modal() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.refresh_in_flight = true;
    app.pending_credentials_save = Some(("alice".into(), "secret".into()));
    app.refresh_tx
        .send(RefreshMsg::Detail {
            hash: "a".repeat(40),
            generation: 0,
            result: Box::new(Err("HTTP 401 Unauthorized".into())),
        })
        .unwrap();
    app.drain_results();
    assert!(matches!(app.modal, Some(Modal::Auth { .. })));
    assert!(app.last_error.is_none());
    assert!(app.pending_credentials_save.is_none());
}

#[test]
fn event_snapshot_auth_failure_discards_pending_credentials() {
    let mut app = make_app();
    app.pending_credentials_save = Some(("alice".into(), "secret".into()));
    app.refresh_tx
        .send(RefreshMsg::EventSnapshot(Err("HTTP 403 Forbidden".into())))
        .unwrap();

    app.drain_results();

    assert!(app.pending_credentials_save.is_none());
    assert_eq!(app.last_error.as_deref(), Some("HTTP 403 Forbidden"));
    assert!(!app.event_snapshot_in_flight);
}

#[test]
fn test_drain_results_success_clears_error_since() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.last_error = Some("prior error".into());
    app.error_since = Some(Instant::now());
    app.refresh_in_flight = true;
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((vec![], 0)),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();
    assert!(app.last_error.is_none());
    assert!(app.error_since.is_none());
}

#[test]
fn refresh_torrents_discards_pending_credentials_on_403() {
    let server = ScriptedServer::start(vec![Response::status(403, "Forbidden")]);
    let mut app = app_for_server(&server);
    app.pending_credentials_save = Some(("user".into(), "password".into()));

    app.refresh_torrents();

    assert!(app.pending_credentials_save.is_none());
    server.request();
}

#[test]
fn refresh_torrents_retains_pending_credentials_on_transient_error() {
    let server = ScriptedServer::start(vec![Response::status(500, "Broken")]);
    let mut app = app_for_server(&server);
    app.pending_credentials_save = Some(("user".into(), "password".into()));

    app.refresh_torrents();

    assert!(app.pending_credentials_save.is_some());
    server.request();
}

#[test]
fn refresh_torrents_sorts_filters_and_clears_stale_error() {
    let server = ScriptedServer::start(vec![success(serde_json::json!({"torrents": [
        {"id": 2, "name": "Zulu"},
        {"id": 1, "name": "Alpha"}
    ]}))]);
    let mut app = app_for_server(&server);
    app.sort_column = SortColumn::Name;
    app.sort_ascending = true;
    app.cursor = 9;
    app.last_error = Some("stale".into());
    app.error_since = Some(Instant::now());

    app.refresh_torrents();

    assert_eq!(
        app.torrents
            .iter()
            .map(|torrent| torrent.id)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(app.cursor, 1);
    assert!(app.last_error.is_none());
    assert!(app.error_since.is_none());
    assert_eq!(server.request().method(), "torrent-get");
}

#[test]
fn torrent_refresh_drops_selection_for_removed_torrents_and_clamps_cursor() {
    let mut app = make_app();
    app.sort_column = SortColumn::Name;
    app.sort_ascending = true;
    app.torrents = vec![
        Torrent {
            id: 10,
            name: "Alpha".into(),
            ..Default::default()
        },
        Torrent {
            id: 20,
            name: "Beta".into(),
            ..Default::default()
        },
    ];
    app.rebuild_filter();
    app.selected.extend([0, 1]);
    app.cursor = 1;

    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((
                vec![Torrent {
                    id: 10,
                    name: "Alpha".into(),
                    ..Default::default()
                }],
                0,
            )),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert_eq!(app.target_ids(), vec![10]);
    assert_eq!(app.cursor, 0);
    assert_eq!(app.torrents[app.filtered_indices[app.cursor]].id, 10);
}

#[test]
fn synchronous_refreshes_surface_transport_errors() {
    let torrent_server = ScriptedServer::start(vec![Response::status(500, "Broken")]);
    let mut app = app_for_server(&torrent_server);
    app.refresh_torrents();
    assert_eq!(
        app.last_error.as_deref(),
        Some("HTTP 500 Internal Server Error")
    );
    torrent_server.request();

    let detail_server = ScriptedServer::start(vec![Response::status(502, "Bad Gateway")]);
    let mut app = app_for_server(&detail_server);
    app.detail_torrent = Some(Torrent {
        id: 8,
        hash_string: "a".repeat(40),
        ..Default::default()
    });
    app.refresh_detail();
    assert_eq!(app.last_error.as_deref(), Some("HTTP 502 Bad Gateway"));
    detail_server.request();
}

#[test]
fn synchronous_unauthorized_refresh_discards_pending_credentials() {
    let server = ScriptedServer::start(vec![Response::status(401, "Unauthorized")]);
    let mut app = app_for_server(&server);
    app.pending_credentials_save = Some(("alice".into(), "secret".into()));

    app.refresh_torrents();

    assert!(app.pending_credentials_save.is_none());
    assert!(matches!(app.modal, Some(Modal::Auth { .. })));
    assert!(app.last_error.is_none());
    server.request();
}

#[test]
fn synchronous_detail_unauthorized_refresh_discards_pending_credentials() {
    let server = ScriptedServer::start(vec![Response::status(401, "Unauthorized")]);
    let mut app = app_for_server(&server);
    app.detail_torrent = Some(Torrent {
        id: 42,
        hash_string: "a".repeat(40),
        ..Default::default()
    });
    app.pending_credentials_save = Some(("alice".into(), "secret".into()));

    app.refresh_detail();

    assert!(app.pending_credentials_save.is_none());
    assert!(matches!(app.modal, Some(Modal::Auth { .. })));
    assert!(app.last_error.is_none());
    let request = server.request();
    assert_eq!(request.method(), "torrent-get");
    assert_eq!(
        request.arguments()["ids"],
        serde_json::json!(["a".repeat(40)])
    );
}

#[test]
fn refresh_detail_updates_torrent_and_clamps_file_cursor() {
    let server = ScriptedServer::start(vec![success(serde_json::json!({"torrents": [{
        "id": 8,
        "name": "updated",
        "files": [{"name": "only-file", "length": 10}],
        "fileStats": [{"wanted": true, "priority": 0}]
    }]}))]);
    let mut app = app_for_server(&server);
    app.detail_torrent = Some(Torrent {
        id: 8,
        hash_string: "a".repeat(40),
        ..Default::default()
    });
    app.file_cursor = 7;

    app.refresh_detail();

    assert_eq!(app.detail_torrent.as_ref().unwrap().name, "updated");
    assert_eq!(app.file_cursor, 0);
    assert_eq!(
        server.request().arguments()["ids"],
        serde_json::json!(["a".repeat(40)])
    );
}

fn wait_for_background_refresh(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while app.refresh_in_flight && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        app.drain_results();
    }
    assert!(!app.refresh_in_flight, "background refresh did not finish");
}

#[test]
fn background_torrent_refresh_discovers_directory_stats_and_free_space() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({
            "torrents": [{"id": 4, "name": "Linux", "downloadDir": "/downloads"}]
        })),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 25})),
        success(serde_json::json!({"path": "/downloads", "size-bytes": 4096})),
    ]);
    let mut app = app_for_server(&server);

    app.trigger_refresh();
    wait_for_background_refresh(&mut app);

    assert_eq!(app.torrents[0].name, "Linux");
    assert_eq!(app.stats.as_ref().unwrap().torrent_count, 1);
    assert_eq!(app.default_download_dir.as_deref(), Some("/downloads"));
    assert_eq!(app.free.as_ref().unwrap().size_bytes, 4096);
    let requests = (0..3).map(|_| server.request()).collect::<Vec<_>>();
    assert_eq!(
        requests
            .iter()
            .map(|request| request.method())
            .collect::<Vec<_>>(),
        ["torrent-get", "session-stats", "free-space"]
    );
    assert_eq!(
        requests[2].arguments(),
        &serde_json::json!({"path": "/downloads"})
    );
}

#[test]
fn background_detail_refresh_uses_existing_directory_and_skips_periodic_free_space() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({"torrents": [{"id": 11, "name": "Detail"}]})),
        success(serde_json::json!({"torrentCount": 1})),
    ]);
    let mut app = app_for_server(&server);
    app.view = View::Details;
    app.detail_torrent = Some(Torrent {
        id: 11,
        hash_string: "a".repeat(40),
        ..Default::default()
    });
    app.default_download_dir = Some("/existing".into());
    app.free_space_tick = 1;

    app.trigger_refresh();
    wait_for_background_refresh(&mut app);

    assert_eq!(app.detail_torrent.as_ref().unwrap().name, "Detail");
    assert_eq!(app.free_space_tick, 2);
    assert_eq!(server.request().method(), "torrent-get");
    assert_eq!(server.request().method(), "session-stats");
}

#[cfg(feature = "rsync")]
#[test]
fn background_rsync_view_refreshes_torrent_list() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({"torrents": [{"id": 3, "name": "Synced"}]})),
        success(serde_json::json!({"torrentCount": 1})),
    ]);
    let mut app = app_for_server(&server);
    app.view = View::Rsync;
    app.default_download_dir = Some("/downloads".into());
    app.free_space_tick = 1;

    app.trigger_refresh();
    wait_for_background_refresh(&mut app);

    assert_eq!(app.torrents[0].name, "Synced");
    assert_eq!(server.request().method(), "torrent-get");
    assert_eq!(server.request().method(), "session-stats");
}

#[test]
fn test_trigger_event_snapshot_and_drain() {
    let server = ScriptedServer::start(vec![success(
        serde_json::json!({"torrents": [{"id": 5, "name": "EvTorrent", "status": 4, "percentDone": 0.5}]}),
    )]);
    let mut app = app_for_server(&server);
    app.events
        .on_torrent_added
        .push(crate::events::CompiledRule {
            require_labels: None,
            require_tracker: None,
            name_pattern: None,
            actions: Vec::new(),
        });

    assert!(!app.event_snapshot_in_flight);
    app.trigger_event_snapshot();
    assert!(app.event_snapshot_in_flight);

    // Calling again while in flight should be a no-op
    app.trigger_event_snapshot();

    // Wait for snapshot thread
    let start = Instant::now();
    while app.event_snapshot_in_flight && start.elapsed().as_secs() < 3 {
        app.drain_results();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    assert!(!app.event_snapshot_in_flight);
}

#[test]
fn handle_tick_in_detail_views_skips_event_snapshot_without_rules() {
    use crate::test_support::HASH_A;
    for view in [View::Files, View::Details] {
        let server = ScriptedServer::start(vec![
            success(serde_json::json!({"torrents": [{"id": 7, "hashString": HASH_A}]})),
            success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
            success(serde_json::json!({"path": "/dl", "size-bytes": 100})),
        ]);
        let mut app = app_for_server(&server);
        app.view = view;
        app.detail_torrent = Some(detail_of(7, HASH_A, "alpha"));

        app.handle_tick();
        assert!(!app.event_snapshot_in_flight);
        wait_for_background_refresh(&mut app);

        let detail = server.request();
        assert_eq!(detail.method(), "torrent-get");
        assert_eq!(detail.arguments()["ids"], serde_json::json!([HASH_A]));
        assert_eq!(server.request().method(), "session-stats");
    }
}

#[test]
fn test_drain_results_event_snapshot_error() {
    let mut app = make_app();
    app.event_snapshot_in_flight = true;
    app.refresh_tx
        .send(RefreshMsg::EventSnapshot(Err("snapshot error".into())))
        .unwrap();

    app.drain_results();

    assert!(!app.event_snapshot_in_flight);
    assert_eq!(app.last_error.as_deref(), Some("snapshot error"));
}

#[test]
fn test_drain_results_action_complete_ok_and_err() {
    let mut app = make_app();

    // Send Ok ActionComplete
    app.refresh_tx
        .send(RefreshMsg::ActionComplete {
            hash: format!("{:040x}", 10),
            kind: crate::events::LifecycleEventKind::Added,
            result: Ok(crate::events::ActionProgress {
                next_action: 1,
                current_dir: None,
                current_labels: None,
            }),
        })
        .unwrap();

    app.drain_results();

    // Send Err ActionComplete
    app.refresh_tx
        .send(RefreshMsg::ActionComplete {
            hash: format!("{:040x}", 20),
            kind: crate::events::LifecycleEventKind::DownloadFinished,
            result: Err(crate::events::ActionFailure {
                progress: crate::events::ActionProgress::default(),
                kind: crate::events::ActionFailureKind::Retryable,
                error: "action failed".into(),
            }),
        })
        .unwrap();

    app.drain_results();
}

#[test]
fn background_refresh_uses_recently_active_delta_after_full_snapshot() {
    let server = ScriptedServer::start(vec![
        // 1st tick: full snapshot
        success(serde_json::json!({
            "torrents": [
                {"id": 1, "name": "alpha", "downloadDir": "/dl"},
                {"id": 2, "name": "beta", "downloadDir": "/dl"}
            ]
        })),
        success(serde_json::json!({"torrentCount": 2, "downloadSpeed": 0})),
        success(serde_json::json!({"path": "/dl", "size-bytes": 1000})),
        // 2nd tick: delta update (remove id 1, update id 2, add id 3)
        success(serde_json::json!({
            "torrents": [
                {"id": 2, "name": "beta-updated", "downloadDir": "/dl"},
                {"id": 3, "name": "gamma", "downloadDir": "/dl"}
            ],
            "removed": [1]
        })),
        success(serde_json::json!({"torrentCount": 2, "downloadSpeed": 10})),
    ]);
    let mut app = app_for_server(&server);

    // Full snapshot
    app.trigger_refresh();
    wait_for_background_refresh(&mut app);
    app.cursor = 1; // points to id 2 ("beta")
    app.dirty = false;

    // Second tick sends recently-active
    app.trigger_refresh();
    wait_for_background_refresh(&mut app);

    assert!(app.dirty);
    assert_eq!(app.torrents.len(), 2);
    assert_eq!(app.torrents[0].id, 2);
    assert_eq!(app.torrents[0].name, "beta-updated");
    assert_eq!(app.torrents[1].id, 3);
    assert_eq!(app.cursor, 0, "cursor must follow torrent id 2");

    let _full_req = server.request();
    let _stats1 = server.request();
    let _free1 = server.request();
    let delta_req = server.request();
    assert_eq!(delta_req.method(), "torrent-get");
    assert_eq!(delta_req.arguments()["ids"], "recently-active");
}

#[test]
fn empty_delta_and_unchanged_stats_keep_dirty_false() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        name: "alpha".into(),
        ..Default::default()
    }];
    app.rebuild_filter();
    app.have_full_snapshot = true;
    app.stats = Some(SessionStats {
        torrent_count: 1,
        download_speed: 0,
        upload_speed: 0,
        ..Default::default()
    });
    app.dirty = false;

    app.refresh_tx
        .send(RefreshMsg::TorrentsDelta {
            result: Ok((TorrentsArgs::default(), 0)),
            has_trackers: false,
        })
        .unwrap();
    app.refresh_tx
        .send(RefreshMsg::Stats {
            stats: Some(SessionStats {
                torrent_count: 1,
                download_speed: 0,
                upload_speed: 0,
                ..Default::default()
            }),
            free: None,
            default_dir: None,
        })
        .unwrap();
    app.drain_results();
    assert!(!app.dirty, "idle tick must not trigger redraw");
}

#[test]
fn stats_count_mismatch_and_delta_error_force_full_resync() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        ..Default::default()
    }];
    app.have_full_snapshot = true;

    app.refresh_tx
        .send(RefreshMsg::Stats {
            stats: Some(SessionStats {
                torrent_count: 9,
                ..Default::default()
            }),
            free: None,
            default_dir: None,
        })
        .unwrap();
    app.drain_results();
    assert!(!app.have_full_snapshot);

    app.have_full_snapshot = true;
    app.refresh_tx
        .send(RefreshMsg::TorrentsDelta {
            result: Err("connection reset".into()),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();
    assert!(!app.have_full_snapshot);
    assert_eq!(app.last_error.as_deref(), Some("connection reset"));
}

#[test]
fn torrent_list_fields_toggle_tracker_stats() {
    assert!(!torrent_list_fields(false).contains(&"trackerStats"));
    assert!(torrent_list_fields(true).contains(&"trackerStats"));
}

#[test]
fn trigger_refresh_forces_full_resync_after_gap_exceeds_threshold() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({"torrents": [{"id": 1, "name": "a", "downloadDir": "/dl"}]})),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
        success(serde_json::json!({"path": "/dl", "size-bytes": 100})),
    ]);
    let mut app = app_for_server(&server);
    app.have_full_snapshot = true;
    app.last_session_epoch = app.client.session_epoch();
    app.last_full_sync_at = Some(Instant::now() - Duration::from_secs(31));

    app.trigger_refresh();
    wait_for_background_refresh(&mut app);

    let req = server.request();
    assert_eq!(req.method(), "torrent-get");
    assert!(
        req.arguments().get("ids").is_none(),
        "stale sync must request full torrent-get, not recently-active"
    );
    assert!(app.have_full_snapshot);
}

#[test]
fn event_rule_helpers_detect_rules_and_tracker_filters() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    assert!(!app.has_event_rules());
    assert!(!app.has_tracker_event_rule());

    app.events
        .on_torrent_added
        .push(crate::events::CompiledRule {
            require_labels: None,
            require_tracker: Some("tracker.example".into()),
            name_pattern: None,
            actions: Vec::new(),
        });
    assert!(app.has_event_rules());
    assert!(app.has_tracker_event_rule());
}

#[test]
fn successful_delta_clears_previous_error_and_discovers_download_dir() {
    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.have_full_snapshot = true;
    app.last_session_epoch = app.client.session_epoch();
    app.last_error = Some("transient failure".into());
    app.dirty = false;

    app.refresh_tx
        .send(RefreshMsg::TorrentsDelta {
            result: Ok((
                TorrentsArgs {
                    torrents: vec![Torrent {
                        id: 7,
                        name: "added".into(),
                        download_dir: "/new-dl".into(),
                        ..Default::default()
                    }],
                    removed: Vec::new(),
                },
                0,
            )),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert!(app.last_error.is_none());
    assert_eq!(app.default_download_dir.as_deref(), Some("/new-dl"));
    assert!(app.dirty);
}

#[test]
fn delta_refresh_discovers_dir_and_handles_auth_error_and_event_rules() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({
            "torrents": [{"id": 9, "name": "delta-item", "downloadDir": "/delta-dl"}],
            "removed": []
        })),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
        success(serde_json::json!({"path": "/delta-dl", "size-bytes": 512})),
    ]);
    let mut app = app_for_server(&server);
    app.have_full_snapshot = true;
    app.last_session_epoch = app.client.session_epoch();
    app.last_full_sync_at = Some(Instant::now());
    app.events
        .on_torrent_added
        .push(crate::events::CompiledRule {
            require_labels: None,
            require_tracker: None,
            name_pattern: None,
            actions: Vec::new(),
        });

    app.trigger_refresh();
    wait_for_background_refresh(&mut app);

    assert_eq!(app.default_download_dir.as_deref(), Some("/delta-dl"));
    assert_eq!(app.free.as_ref().unwrap().size_bytes, 512);
    assert_eq!(app.torrents.len(), 1);
    assert_eq!(app.torrents[0].id, 9);

    // HTTP 401 on delta clears pending credentials and forces full resync.
    app.pending_credentials_save = Some(("user".into(), "pass".into()));
    app.refresh_tx
        .send(RefreshMsg::TorrentsDelta {
            result: Err("HTTP 401 Unauthorized".into()),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();
    assert!(!app.have_full_snapshot);
    assert!(app.pending_credentials_save.is_none());

    // Full snapshot with event rules enabled dispatches event snapshot processing.
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((
                vec![Torrent {
                    id: 11,
                    name: "full-item".into(),
                    ..Default::default()
                }],
                0,
            )),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();
    assert!(app.have_full_snapshot);
    assert_eq!(app.torrents[0].id, 11);
}

#[cfg(feature = "rsync")]
#[test]
fn trigger_refresh_on_rsync_view_uses_full_then_delta() {
    let server = ScriptedServer::start(vec![
        success(serde_json::json!({"torrents": [{"id": 1, "name": "a", "downloadDir": "/dl"}]})),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
        success(serde_json::json!({"path": "/dl", "size-bytes": 100})),
        success(serde_json::json!({"torrents": [], "removed": []})),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
    ]);
    let mut app = app_for_server(&server);
    app.view = View::Rsync;

    app.trigger_refresh();
    wait_for_background_refresh(&mut app);
    assert!(app.have_full_snapshot);

    app.trigger_refresh();
    wait_for_background_refresh(&mut app);

    let full_req = server.request();
    assert!(full_req.arguments().get("ids").is_none());
    let _stats1 = server.request();
    let _free1 = server.request();
    let delta_req = server.request();
    assert_eq!(delta_req.arguments()["ids"], "recently-active");
}

#[test]
fn daemon_restart_does_not_move_selection_to_reused_numeric_id() {
    let hash_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let hash_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let hash_c = "cccccccccccccccccccccccccccccccccccccccc";
    let mut app = make_app();
    app.torrents = vec![
        Torrent {
            id: 1,
            hash_string: hash_a.into(),
            name: "A".into(),
            ..Default::default()
        },
        Torrent {
            id: 3,
            hash_string: hash_c.into(),
            name: "C".into(),
            ..Default::default()
        },
    ];
    app.rebuild_filter();
    app.selected.insert(0); // select A (id 1)
    app.cursor = 1; // cursor on C (id 3)
    app.have_full_snapshot = true;
    app.last_session_epoch = 0;

    // Daemon restarted (epoch 1): A is gone, B now occupies numeric ID 1.
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((
                vec![
                    Torrent {
                        id: 1,
                        hash_string: hash_b.into(),
                        name: "B".into(),
                        ..Default::default()
                    },
                    Torrent {
                        id: 3,
                        hash_string: hash_c.into(),
                        name: "C".into(),
                        ..Default::default()
                    },
                ],
                1,
            )),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    // B must NOT inherit A's selection; cursor remains on C.
    assert!(app.selected.is_empty(), "selection must not jump to B");
    assert_eq!(app.target_refs(), vec![TorrentRef::Hash(hash_c.into())]);

    // Also verify numeric-only selection is cleared across session change.
    app.torrents = vec![Torrent {
        id: 7,
        name: "no-hash-old".into(),
        ..Default::default()
    }];
    app.rebuild_filter();
    app.selected.insert(0);
    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((
                vec![Torrent {
                    id: 7,
                    name: "no-hash-new".into(),
                    ..Default::default()
                }],
                2,
            )),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();
    assert!(
        app.selected.is_empty(),
        "id-only selection must be cleared across session restart"
    );
}

#[test]
fn session_change_between_full_list_and_stats_forces_next_full_refresh() {
    let server = ScriptedServer::start(vec![
        // Initial session sid-1 negotiates and serves full list (epoch 0).
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-1"),
        success(serde_json::json!({"torrents": [{"id": 1, "name": "a", "downloadDir": "/dl"}]})),
        // Daemon restarts before session-stats -> 409 sid-2 (epoch 1).
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-2"),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
        success(serde_json::json!({"path": "/dl", "size-bytes": 100})),
        // Next tick MUST request a full torrent-get from sid-2, NOT recently-active.
        success(serde_json::json!({"torrents": [{"id": 2, "name": "b", "downloadDir": "/dl"}]})),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
    ]);
    let mut app = app_for_server(&server);

    app.trigger_refresh();
    wait_for_background_refresh(&mut app);
    assert_eq!(app.last_session_epoch, 0);
    assert_eq!(app.client.session_epoch(), 1);

    app.trigger_refresh();
    wait_for_background_refresh(&mut app);
    assert_eq!(app.last_session_epoch, 1);
    assert_eq!(app.torrents[0].id, 2);

    let _init_409 = server.request();
    let _first_list = server.request();
    let _stats_409 = server.request();
    let _stats_ok = server.request();
    let _free_ok = server.request();
    let second_list = server.request();
    assert!(
        second_list.arguments().get("ids").is_none(),
        "session change between list and stats must force full fetch"
    );
}

#[test]
fn successful_delta_does_not_reset_periodic_full_refresh_timer() {
    let mut app = make_app();
    let old_full = Instant::now() - Duration::from_secs(20);
    app.have_full_snapshot = true;
    app.last_session_epoch = 0;
    app.last_full_sync_at = Some(old_full);

    app.refresh_tx
        .send(RefreshMsg::TorrentsDelta {
            result: Ok((
                TorrentsArgs {
                    torrents: vec![Torrent {
                        id: 1,
                        name: "active".into(),
                        ..Default::default()
                    }],
                    removed: Vec::new(),
                },
                0,
            )),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert_eq!(
        app.last_full_sync_at,
        Some(old_full),
        "delta refresh must not reset periodic full-sync timestamp"
    );
}

#[test]
fn tracker_filter_and_event_snapshots_request_tracker_stats() {
    let server = ScriptedServer::start(vec![
        // Initial full refresh without trackerStats
        success(serde_json::json!({"torrents": [{"id": 1, "name": "a", "downloadDir": "/dl"}]})),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
        success(serde_json::json!({"path": "/dl", "size-bytes": 100})),
        // After enabling tracker: filter -> full refresh WITH trackerStats
        success(serde_json::json!({"torrents": [{"id": 1, "name": "a", "downloadDir": "/dl"}]})),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
        // Event snapshot with tracker rule -> includes trackerStats
        success(serde_json::json!({"torrents": [{"id": 1, "name": "a"}]})),
    ]);
    let mut app = app_for_server(&server);

    app.trigger_refresh();
    wait_for_background_refresh(&mut app);
    assert!(!app.have_tracker_data);

    // User opens tracker: filter after initial load.
    app.filter_input = "tracker:example".into();
    app.trigger_refresh();
    wait_for_background_refresh(&mut app);
    assert!(app.have_tracker_data);

    // Files/Details event snapshot must include trackerStats when a tracker rule exists.
    app.events
        .on_torrent_added
        .push(crate::events::CompiledRule {
            require_labels: None,
            require_tracker: Some("example".into()),
            name_pattern: None,
            actions: Vec::new(),
        });
    app.trigger_event_snapshot();
    let deadline = Instant::now() + Duration::from_secs(2);
    while app.event_snapshot_in_flight && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
        app.drain_results();
    }
    assert!(!app.event_snapshot_in_flight);

    let first_get = server.request();
    let first_fields = first_get.arguments()["fields"].as_array().unwrap();
    assert!(!first_fields.iter().any(|f| f == "trackerStats"));
    let _stats1 = server.request();
    let _free1 = server.request();

    let tracker_get = server.request();
    assert!(
        tracker_get.arguments().get("ids").is_none(),
        "enabling tracker: filter must force a full fetch"
    );
    let tracker_fields = tracker_get.arguments()["fields"].as_array().unwrap();
    assert!(tracker_fields.iter().any(|f| f == "trackerStats"));
    let _stats2 = server.request();

    let event_get = server.request();
    let event_fields = event_get.arguments()["fields"].as_array().unwrap();
    assert!(event_fields.iter().any(|f| f == "trackerStats"));
}

#[cfg(feature = "rsync")]
#[test]
fn refresh_rsync_marks_dirty_for_idle_countdown() {
    let mut app = make_app();
    app.dirty = false;
    app.refresh_rsync();
    assert!(app.dirty);
}

#[test]
fn delta_without_trackers_invalidates_cached_tracker_flag_and_forces_full_when_needed() {
    let mut app = make_app();
    app.have_full_snapshot = true;
    app.have_tracker_data = false;
    app.last_session_epoch = 0;
    app.filter_input = "tracker:example".into();

    app.refresh_tx
        .send(RefreshMsg::TorrentsDelta {
            result: Ok((
                TorrentsArgs {
                    torrents: vec![Torrent {
                        id: 1,
                        name: "a".into(),
                        ..Default::default()
                    }],
                    removed: Vec::new(),
                },
                0,
            )),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();
    assert!(!app.have_full_snapshot);
}

fn detail_of(id: i64, hash: &str, name: &str) -> Torrent {
    Torrent {
        id,
        hash_string: hash.into(),
        name: name.into(),
        ..Default::default()
    }
}

#[test]
fn file_delete_prompt_keeps_its_torrent_when_restart_reuses_the_id() {
    use crate::test_support::{HASH_A, restarted_daemon};
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let file_a = dir_a.path().join("data.bin");
    let file_b = dir_b.path().join("data.bin");
    let server = restarted_daemon(
        dir_a.path().to_str().unwrap(),
        dir_b.path().to_str().unwrap(),
    );

    for background in [true, false] {
        std::fs::write(&file_a, "a").unwrap();
        std::fs::write(&file_b, "b").unwrap();
        let mut app = app_for_server(&server);
        app.view = View::Files;
        app.detail_torrent = Some(Torrent {
            download_dir: dir_a.path().to_str().unwrap().into(),
            files: vec![crate::protocol::TorrentFile {
                name: "data.bin".into(),
                ..Default::default()
            }],
            ..detail_of(7, HASH_A, "alpha")
        });
        app.handle_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT));

        // The daemon restarts and ID 7 becomes B while the prompt is open.
        if background {
            app.trigger_refresh();
            wait_for_background_refresh(&mut app);
        } else {
            app.refresh_detail();
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        assert!(file_b.exists(), "B's file must not be deleted");
        assert!(!file_a.exists(), "A's file is the one the user confirmed");
        assert_eq!(app.detail_torrent.as_ref().unwrap().id, 9);
    }
}

#[test]
fn removed_detail_torrent_closes_its_file_delete_prompt() {
    use crate::test_support::HASH_A;
    let server = ScriptedServer::start_with(8, |_| success(serde_json::json!({"torrents": []})));
    for background in [true, false] {
        let mut app = app_for_server(&server);
        app.view = View::Files;
        app.detail_torrent = Some(detail_of(7, HASH_A, "alpha"));
        app.file_cursor = 3;
        app.file_selected.insert(2);
        app.handle_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT));

        if background {
            app.trigger_refresh();
            wait_for_background_refresh(&mut app);
        } else {
            app.refresh_detail();
        }

        assert_eq!(app.view, View::TorrentList);
        assert!(app.modal.is_none(), "the prompt must not outlive A");
        assert_eq!(app.file_cursor, 0);
        assert!(app.file_selected.is_empty());
    }
}

#[test]
fn late_detail_result_does_not_replace_another_open_torrent() {
    use crate::test_support::{HASH_A, HASH_B, restarted_daemon};
    let server = restarted_daemon("/a", "/b");
    let mut app = app_for_server(&server);
    app.view = View::Files;
    app.detail_torrent = Some(detail_of(9, HASH_A, "alpha"));
    app.trigger_refresh();

    // The user opens B before the result for A is applied.
    app.detail_torrent = Some(detail_of(7, HASH_B, "beta"));
    wait_for_background_refresh(&mut app);

    assert_eq!(app.detail_torrent.as_ref().unwrap().hash_string, HASH_B);
}

#[test]
fn stale_detail_result_does_not_revert_toggle_or_set_error() {
    use crate::protocol::FileStats;
    use crate::test_support::HASH_A;

    let server = ScriptedServer::start(vec![
        success(serde_json::json!({})),
        success(serde_json::json!({
            "torrents": [{
                "id": 7,
                "hashString": HASH_A,
                "name": "alpha",
                "fileStats": [{"wanted": false, "priority": 0, "bytesCompleted": 0}]
            }]
        })),
    ]);
    let mut app = app_for_server(&server);
    app.view = View::Files;
    let initial = Torrent {
        file_stats: vec![FileStats {
            wanted: true,
            ..Default::default()
        }],
        ..detail_of(7, HASH_A, "alpha")
    };
    app.detail_torrent = Some(initial.clone());
    let stale_gen = app.detail_generation;

    // User toggles the file wanted state, which runs a synchronous refresh_detail().
    app.toggle_file_wanted();
    assert!(!app.detail_torrent.as_ref().unwrap().file_stats[0].wanted);

    // An older background detail response arrives afterwards and must be ignored.
    app.dirty = false;
    app.refresh_tx
        .send(RefreshMsg::Detail {
            hash: HASH_A.into(),
            generation: stale_gen,
            result: Box::new(Ok(Some(initial))),
        })
        .unwrap();
    app.refresh_tx
        .send(RefreshMsg::Detail {
            hash: HASH_A.into(),
            generation: stale_gen,
            result: Box::new(Err("stale timeout".into())),
        })
        .unwrap();
    app.drain_results();

    assert!(!app.detail_torrent.as_ref().unwrap().file_stats[0].wanted);
    assert!(app.last_error.is_none());
    assert!(!app.dirty);
}

#[test]
fn reopening_same_torrent_ignores_delayed_detail_and_accepts_next() {
    use crate::protocol::FileStats;
    use crate::test_support::HASH_A;

    for open_key in [KeyCode::Enter, KeyCode::Tab] {
        let server = ScriptedServer::start(vec![
            success(serde_json::json!({
                "torrents": [{
                    "id": 7,
                    "hashString": HASH_A,
                    "name": "alpha",
                    "fileStats": [{"wanted": true, "priority": 0, "bytesCompleted": 0}]
                }]
            })),
            success(serde_json::json!({
                "torrents": [{
                    "id": 7,
                    "hashString": HASH_A,
                    "name": "alpha",
                    "fileStats": [{"wanted": true, "priority": 0, "bytesCompleted": 0}]
                }]
            })),
        ]);
        let mut app = app_for_server(&server);
        app.torrents = vec![detail_of(7, HASH_A, "alpha")];
        app.rebuild_filter();

        // Open, capture the in-flight generation, close, then reopen the same torrent.
        app.handle_key(KeyEvent::new(open_key, KeyModifiers::NONE));
        let stale_gen = app.detail_generation;
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert_eq!(app.view, View::TorrentList);
        app.handle_key(KeyEvent::new(open_key, KeyModifiers::NONE));
        assert!(app.detail_generation != stale_gen);

        let stale = Torrent {
            file_stats: vec![FileStats {
                wanted: false,
                ..Default::default()
            }],
            ..detail_of(7, HASH_A, "stale")
        };
        app.refresh_tx
            .send(RefreshMsg::Detail {
                hash: HASH_A.into(),
                generation: stale_gen,
                result: Box::new(Ok(Some(stale))),
            })
            .unwrap();
        app.drain_results();
        assert_eq!(app.detail_torrent.as_ref().unwrap().name, "alpha");
        assert!(app.detail_torrent.as_ref().unwrap().file_stats[0].wanted);

        let fresh = Torrent {
            file_stats: vec![FileStats {
                wanted: false,
                ..Default::default()
            }],
            ..detail_of(7, HASH_A, "fresh")
        };
        app.refresh_tx
            .send(RefreshMsg::Detail {
                hash: HASH_A.into(),
                generation: app.detail_generation,
                result: Box::new(Ok(Some(fresh))),
            })
            .unwrap();
        app.drain_results();
        assert_eq!(app.detail_torrent.as_ref().unwrap().name, "fresh");
        assert!(!app.detail_torrent.as_ref().unwrap().file_stats[0].wanted);
    }
}

#[test]
fn stale_full_list_from_older_session_is_ignored() {
    // Case 1: epoch < last_session_epoch must not revert the list or epoch.
    let mut app = make_app();
    app.torrents = vec![detail_of(2, "b".repeat(40).as_str(), "new-session")];
    app.rebuild_filter();
    app.have_full_snapshot = true;
    app.last_session_epoch = 2;

    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((
                vec![detail_of(1, "a".repeat(40).as_str(), "old-session")],
                1,
            )),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert_eq!(app.last_session_epoch, 2);
    assert!(app.have_full_snapshot);
    assert_eq!(app.torrents.len(), 1);
    assert_eq!(app.torrents[0].name, "new-session");

    // Case 2: epoch < client.session_epoch() must not replace the list and forces a full resync.
    let server = ScriptedServer::start(vec![
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-1"),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-2"),
        success(serde_json::json!({"torrentCount": 1, "downloadSpeed": 0})),
    ]);
    let mut app = app_for_server(&server);
    let _ = app.client.session_stats();
    let _ = app.client.session_stats();
    assert_eq!(app.client.session_epoch(), 1);
    app.have_full_snapshot = true;
    app.torrents = vec![detail_of(9, "c".repeat(40).as_str(), "before")];
    app.rebuild_filter();

    app.refresh_tx
        .send(RefreshMsg::Torrents {
            result: Ok((vec![detail_of(1, "a".repeat(40).as_str(), "s1")], 0)),
            has_trackers: false,
        })
        .unwrap();
    app.drain_results();

    assert_eq!(app.last_session_epoch, 0);
    assert!(!app.have_full_snapshot);
    assert_eq!(app.torrents[0].name, "before");
}
