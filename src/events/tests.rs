use super::*;
use crate::protocol::{Torrent, TrackerStats};
use std::sync::Mutex;

#[derive(Default)]
struct FakeActionBackend {
    calls: Mutex<Vec<String>>,
    detail: Mutex<Option<Torrent>>,
    fail_at: Mutex<Option<usize>>,
}

impl FakeActionBackend {
    fn record(&self, call: String) -> Result<(), String> {
        let mut calls = self.calls.lock().unwrap();
        let index = calls.len();
        calls.push(call);
        let should_fail = {
            let mut fail_at = self.fail_at.lock().unwrap();
            if *fail_at == Some(index) {
                *fail_at = None;
                true
            } else {
                false
            }
        };
        if should_fail {
            Err("injected failure".into())
        } else {
            Ok(())
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl ActionBackend for FakeActionBackend {
    fn set_sequential(&self, hash: &str, enabled: bool) -> Result<(), String> {
        self.record(format!("sequential:{hash}:{enabled}"))
    }

    fn get_detail(&self, hash: &str) -> Result<Option<Torrent>, String> {
        self.record(format!("detail:{hash}"))?;
        Ok(self.detail.lock().unwrap().clone())
    }

    fn set_file_priorities(
        &self,
        hash: &str,
        priorities: &[(usize, crate::protocol::FilePriority)],
    ) -> Result<(), String> {
        self.record(format!("priorities:{hash}:{priorities:?}"))
    }

    fn set_labels(&self, hash: &str, labels: &[String]) -> Result<(), String> {
        self.record(format!("labels:{hash}:{}", labels.join(",")))
    }

    fn set_location(&self, hash: &str, path: &str) -> Result<(), String> {
        self.record(format!("location:{hash}:{path}"))
    }

    fn run_command(
        &self,
        command: &str,
        args: &[String],
        _torrent_dir: &str,
        _torrent_name: &str,
    ) -> Result<(), String> {
        self.record(format!("command:{command}:{}", args.join(",")))
    }

    fn stop(&self, hash: &str) -> Result<(), String> {
        self.record(format!("stop:{hash}"))
    }

    fn start(&self, hash: &str) -> Result<(), String> {
        self.record(format!("start:{hash}"))
    }

    fn remove(&self, hash: &str, delete_local_data: bool) -> Result<(), String> {
        self.record(format!("remove:{hash}:{delete_local_data}"))
    }
}

fn event_torrent(id: i64, status: i64, percent_done: f64) -> Torrent {
    Torrent {
        id,
        hash_string: format!("{id:040x}"),
        name: format!("torrent-{id}"),
        status,
        percent_done,
        ..Default::default()
    }
}

fn event_batch(id: i64, kind: LifecycleEventKind) -> EventBatch {
    EventBatch {
        torrent: event_torrent(id, 0, 0.0),
        kind,
        actions: vec![CompiledAction::Stop],
        next_action: 0,
        current_dir: None,
        current_labels: None,
    }
}

#[test]
fn test_event_lifecycle_baselines_and_detects_repeated_transitions() {
    let mut tracker = LifecycleTracker::default();
    assert!(tracker.observe(&[event_torrent(1, 0, 0.0)]).is_empty());

    let events = tracker.observe(&[event_torrent(1, 4, 0.2)]);
    assert_eq!(events[0].1, LifecycleEventKind::DownloadStarted);
    assert_eq!(events.len(), 1);
    assert!(tracker.observe(&[event_torrent(1, 4, 0.3)]).is_empty());
    assert!(tracker.observe(&[event_torrent(1, 0, 0.3)]).is_empty());

    let events = tracker.observe(&[event_torrent(1, 4, 0.4)]);
    assert_eq!(events[0].1, LifecycleEventKind::DownloadStarted);
    let events = tracker.observe(&[event_torrent(1, 6, 1.0)]);
    assert_eq!(events[0].1, LifecycleEventKind::DownloadFinished);
}

#[test]
fn test_event_lifecycle_orders_inferred_start_before_finish() {
    let mut tracker = LifecycleTracker::default();
    tracker.observe(&[event_torrent(1, 0, 0.5)]);

    let kinds = tracker
        .observe(&[event_torrent(1, 6, 1.0)])
        .into_iter()
        .map(|(_, kind)| kind)
        .collect::<Vec<_>>();

    assert_eq!(
        kinds,
        vec![
            LifecycleEventKind::DownloadStarted,
            LifecycleEventKind::DownloadFinished
        ]
    );
}

#[test]
fn test_event_lifecycle_orders_new_complete_torrent_events() {
    let mut tracker = LifecycleTracker::default();
    tracker.observe(&[]);

    let kinds = tracker
        .observe(&[event_torrent(9, 6, 1.0)])
        .into_iter()
        .map(|(_, kind)| kind)
        .collect::<Vec<_>>();

    assert_eq!(
        kinds,
        vec![
            LifecycleEventKind::Added,
            LifecycleEventKind::DownloadStarted,
            LifecycleEventKind::DownloadFinished
        ]
    );
}

#[test]
fn test_event_rule_matches_labels_tracker_and_name() {
    let torrent = Torrent {
        name: "Example Show S01E01".into(),
        labels: vec!["tv".into()],
        tracker_stats: vec![TrackerStats {
            host: "tracker.example.com".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rule = CompiledRule {
        require_labels: Some(vec!["movies".into(), "tv".into()]),
        require_tracker: Some("example.com".into()),
        name_pattern: Some(regex::Regex::new("S\\d{2}E\\d{2}").unwrap()),
        actions: vec![],
    };

    assert!(matches_compiled_rule(&torrent, &rule));
    let mut mismatch = rule.clone();
    mismatch.require_tracker = Some("other.invalid".into());
    assert!(!matches_compiled_rule(&torrent, &mismatch));
}

#[test]
fn test_event_scheduler_serializes_and_retries_failed_front() {
    let mut scheduler = EventScheduler::default();
    scheduler.enqueue(event_batch(1, LifecycleEventKind::Added));
    let first = scheduler.take_ready();
    assert_eq!(first[0].kind, LifecycleEventKind::Added);

    scheduler.enqueue(event_batch(1, LifecycleEventKind::DownloadStarted));
    assert!(scheduler.take_ready().is_empty());
    scheduler.complete(
        &format!("{:040x}", 1),
        false,
        ActionProgress {
            next_action: 0,
            current_dir: None,
            current_labels: None,
        },
    );
    let retry = scheduler.take_ready();
    assert_eq!(retry[0].kind, LifecycleEventKind::Added);

    scheduler.complete(
        &format!("{:040x}", 1),
        true,
        ActionProgress {
            next_action: 1,
            current_dir: None,
            current_labels: None,
        },
    );
    let second = scheduler.take_ready();
    assert_eq!(second[0].kind, LifecycleEventKind::DownloadStarted);
    scheduler.complete(
        &format!("{:040x}", 1),
        true,
        ActionProgress {
            next_action: 1,
            current_dir: None,
            current_labels: None,
        },
    );
    assert!(scheduler.queues.is_empty());
}

#[test]
fn test_event_scheduler_runs_different_torrents_concurrently() {
    let mut scheduler = EventScheduler::default();
    scheduler.enqueue(event_batch(1, LifecycleEventKind::Added));
    scheduler.enqueue(event_batch(2, LifecycleEventKind::Added));

    let ready = scheduler.take_ready();

    assert_eq!(ready.len(), 2);
}

#[test]
fn test_event_scheduler_cancels_successor_batches_after_remove() {
    let torrent = event_torrent(9, 6, 1.0);
    let backend = FakeActionBackend {
        detail: Mutex::new(Some(torrent.clone())),
        ..Default::default()
    };
    let mut scheduler = EventScheduler::default();
    scheduler.enqueue(EventBatch {
        torrent: torrent.clone(),
        kind: LifecycleEventKind::Added,
        actions: vec![CompiledAction::Remove {
            delete_local_data: false,
        }],
        next_action: 0,
        current_dir: None,
        current_labels: None,
    });
    scheduler.enqueue(event_batch(9, LifecycleEventKind::DownloadStarted));
    scheduler.enqueue(event_batch(9, LifecycleEventKind::DownloadFinished));

    let first = scheduler.take_ready().pop().unwrap();
    let progress = execute_compiled_actions_resumable(
        &backend,
        &first.torrent,
        &first.actions,
        first.next_action,
        first.current_dir,
        first.current_labels,
    )
    .unwrap();
    scheduler.complete(&format!("{:040x}", 9), true, progress);
    *backend.detail.lock().unwrap() = None;

    let second = scheduler.take_ready().pop().unwrap();
    let failure = execute_compiled_actions_resumable(
        &backend,
        &second.torrent,
        &second.actions,
        second.next_action,
        second.current_dir,
        second.current_labels,
    )
    .unwrap_err();
    assert_eq!(failure.kind, ActionFailureKind::MissingTorrent);
    scheduler.fail(&format!("{:040x}", 9), failure);

    let hash_9 = format!("{:040x}", 9);
    assert!(scheduler.queues.is_empty());
    assert_eq!(
        backend.calls(),
        vec![
            format!("detail:{hash_9}"),
            format!("remove:{hash_9}:false"),
            format!("detail:{hash_9}")
        ]
    );
}

#[test]
fn test_event_scheduler_cancels_queued_batch_after_external_disappearance() {
    let torrent = event_torrent(10, 0, 0.0);
    let backend = FakeActionBackend {
        detail: Mutex::new(Some(torrent.clone())),
        ..Default::default()
    };
    let mut scheduler = EventScheduler::default();
    scheduler.enqueue(event_batch(10, LifecycleEventKind::Added));
    scheduler.enqueue(event_batch(10, LifecycleEventKind::DownloadStarted));

    let first = scheduler.take_ready().pop().unwrap();
    let progress = execute_compiled_actions_resumable(
        &backend,
        &first.torrent,
        &first.actions,
        first.next_action,
        first.current_dir,
        first.current_labels,
    )
    .unwrap();
    scheduler.complete(&format!("{:040x}", 10), true, progress);
    *backend.detail.lock().unwrap() = None;

    let queued = scheduler.take_ready().pop().unwrap();
    let failure = execute_compiled_actions_resumable(
        &backend,
        &queued.torrent,
        &queued.actions,
        queued.next_action,
        queued.current_dir,
        queued.current_labels,
    )
    .unwrap_err();
    assert_eq!(failure.kind, ActionFailureKind::MissingTorrent);
    scheduler.fail(&format!("{:040x}", 10), failure);

    assert!(scheduler.queues.is_empty());
}

#[test]
fn test_compiled_events_config_from_config_success_and_errors() {
    use crate::config::{ActionConfig, EventsConfig, FilePriorityConfig, RuleConfig};

    let cfg = EventsConfig {
        on_torrent_added: vec![RuleConfig {
            require_labels: Some(vec!["tv".into()]),
            require_tracker: Some("example.com".into()),
            name_pattern: Some("^Test".into()),
            actions: vec![
                ActionConfig::SetSequential { enabled: true },
                ActionConfig::PrioritizeFiles {
                    first_alphabetical: Some(1),
                    pattern: Some("\\.mkv$".into()),
                    priority: FilePriorityConfig::High,
                },
                ActionConfig::SetLabels {
                    labels: vec!["added".into()],
                },
                ActionConfig::SetLocation {
                    path: "/downloads/{name}".into(),
                },
                ActionConfig::Execute {
                    command: "echo".into(),
                    args: vec!["{id}".into()],
                },
                ActionConfig::Stop,
                ActionConfig::Start,
                ActionConfig::Remove {
                    delete_local_data: false,
                },
            ],
        }],
        on_download_started: vec![],
        on_download_finished: vec![],
    };

    let compiled = CompiledEventsConfig::from_config(cfg).unwrap();
    assert_eq!(compiled.on_torrent_added.len(), 1);

    let err_rule = EventsConfig {
        on_torrent_added: vec![RuleConfig {
            require_labels: None,
            require_tracker: None,
            name_pattern: Some("[unclosed".into()),
            actions: vec![],
        }],
        on_download_started: vec![],
        on_download_finished: vec![],
    };
    assert!(CompiledEventsConfig::from_config(err_rule).is_err());

    let err_action = EventsConfig {
        on_torrent_added: vec![RuleConfig {
            require_labels: None,
            require_tracker: None,
            name_pattern: None,
            actions: vec![ActionConfig::PrioritizeFiles {
                first_alphabetical: None,
                pattern: Some("[invalid".into()),
                priority: FilePriorityConfig::High,
            }],
        }],
        on_download_started: vec![],
        on_download_finished: vec![],
    };
    assert!(CompiledEventsConfig::from_config(err_action).is_err());
}

#[test]
fn test_substitute_torrent_vars() {
    let torrent = Torrent {
        id: 42,
        hash_string: "abc123".into(),
        name: "MyTorrent".into(),
        ..Default::default()
    };
    let res = substitute_torrent_vars("/path/{id}/{hash}/{name}/{dir}", &torrent, "/downloads");
    assert_eq!(res, "/path/42/abc123/MyTorrent//downloads");
}

#[test]
fn test_execute_compiled_actions_all_variants_and_errors() {
    use crate::config::FilePriorityConfig;
    use crate::protocol::TorrentFile;

    let torrent = Torrent {
        id: 5,
        hash_string: format!("{:040x}", 5),
        name: "TestTorrent".into(),
        download_dir: "/initial".into(),
        labels: vec!["existing".into()],
        files: vec![
            TorrentFile {
                name: "b.txt".into(),
                ..Default::default()
            },
            TorrentFile {
                name: "a.mkv".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let backend = FakeActionBackend {
        detail: Mutex::new(Some(torrent.clone())),
        ..Default::default()
    };

    let actions = vec![
        CompiledAction::SetSequential { enabled: true },
        CompiledAction::PrioritizeFiles {
            first_alphabetical: Some(1),
            pattern: Some(regex::Regex::new("\\.mkv$").unwrap()),
            priority: FilePriorityConfig::High,
        },
        CompiledAction::SetLabels {
            labels: vec!["newlabel".into()],
        },
        CompiledAction::SetLocation {
            path: "/moved/{name}".into(),
        },
        CompiledAction::Execute {
            command: "echo".into(),
            args: vec!["{id}".into(), "{name}".into(), "{dir}".into()],
        },
        CompiledAction::Stop,
        CompiledAction::Start,
        CompiledAction::Remove {
            delete_local_data: true,
        },
    ];

    let progress =
        execute_compiled_actions_resumable(&backend, &torrent, &actions, 0, None, None).unwrap();

    assert_eq!(progress.next_action, 8);
    assert_eq!(progress.current_dir.as_deref(), Some("/moved/TestTorrent"));
    assert_eq!(
        progress.current_labels.as_ref().unwrap(),
        &vec!["existing".to_string(), "newlabel".to_string()]
    );

    let hash_5 = format!("{:040x}", 5);
    let calls = backend.calls();
    assert!(calls.contains(&format!("sequential:{hash_5}:true")));
    assert!(calls.contains(&format!("labels:{hash_5}:existing,newlabel")));
    assert!(calls.contains(&format!("location:{hash_5}:/moved/TestTorrent")));
    assert!(calls.contains(&"command:echo:5,TestTorrent,/moved/TestTorrent".to_string()));
    assert!(calls.contains(&format!("stop:{hash_5}")));
    assert!(calls.contains(&format!("start:{hash_5}")));
    assert!(calls.contains(&format!("remove:{hash_5}:true")));

    // Test error when get_detail returns Err
    let backend_err = FakeActionBackend {
        calls: Mutex::new(Vec::new()),
        detail: Mutex::new(Some(torrent.clone())),
        fail_at: Mutex::new(Some(0)),
    };
    let fail = execute_compiled_actions_resumable(&backend_err, &torrent, &actions, 0, None, None)
        .unwrap_err();
    assert_eq!(fail.kind, ActionFailureKind::Retryable);

    // Test error during action execution
    let backend_action_err = FakeActionBackend {
        calls: Mutex::new(Vec::new()),
        detail: Mutex::new(Some(torrent.clone())),
        fail_at: Mutex::new(Some(1)), // set_sequential fails (index 1 is after detail:5)
    };
    let fail2 =
        execute_compiled_actions_resumable(&backend_action_err, &torrent, &actions, 0, None, None)
            .unwrap_err();
    assert_eq!(fail2.kind, ActionFailureKind::Retryable);
    assert_eq!(fail2.progress.next_action, 0);

    // Test helper execute_compiled_actions
    assert!(execute_compiled_actions(&backend, &torrent, &actions).is_ok());
}

#[test]
fn test_transmission_client_action_backend_impl() {
    use crate::test_support::{Response, ScriptedServer};

    let server = ScriptedServer::start(vec![
        Response::json(serde_json::json!({"result": "success", "arguments": {}})), // set_sequential
        Response::json(
            serde_json::json!({"result": "success", "arguments": {"torrents": [{"id": 1, "name": "srv_torrent"}]}}),
        ), // get_detail
        Response::json(serde_json::json!({"result": "success", "arguments": {}})), // set_file_priorities
        Response::json(serde_json::json!({"result": "success", "arguments": {}})), // set_labels
        Response::json(serde_json::json!({"result": "success", "arguments": {}})), // set_location
        Response::json(serde_json::json!({"result": "success", "arguments": {}})), // stop
        Response::json(serde_json::json!({"result": "success", "arguments": {}})), // start
        Response::json(serde_json::json!({"result": "success", "arguments": {}})), // remove
    ]);

    let hash = "1111111111111111111111111111111111111111";
    let client = TransmissionClient::new(&server.url, None, None);
    assert!(ActionBackend::set_sequential(&client, hash, true).is_ok());
    let detail = ActionBackend::get_detail(&client, hash).unwrap().unwrap();
    assert_eq!(detail.name, "srv_torrent");
    assert!(ActionBackend::set_file_priorities(&client, hash, &[(0, FilePriority::High)]).is_ok());
    assert!(ActionBackend::set_labels(&client, hash, &["tag".into()]).is_ok());
    assert!(ActionBackend::set_location(&client, hash, "/new").is_ok());
    assert!(ActionBackend::stop(&client, hash).is_ok());
    assert!(ActionBackend::start(&client, hash).is_ok());
    assert!(ActionBackend::remove(&client, hash, false).is_ok());
    assert!(ActionBackend::remove(&client, "", true).is_err());
    assert!(ActionBackend::get_detail(&client, "").is_err());

    assert!(ActionBackend::run_command(&client, "echo", &["hello".into()], "", "").is_ok());
    assert!(ActionBackend::run_command(&client, "nonexistent_cmd_xyz_123", &[], "", "").is_err());
    assert!(ActionBackend::run_command(&client, "false", &[], "", "").is_err());
}

#[test]
fn test_constructors_and_missing_torrent_handling() {
    let _tracker = LifecycleTracker::new();
    let _scheduler = EventScheduler::new();

    let torrent = Torrent {
        id: 99,
        hash_string: format!("{:040x}", 99),
        name: "MissingTorrent".into(),
        ..Default::default()
    };
    let backend = FakeActionBackend {
        detail: Mutex::new(None),
        ..Default::default()
    };
    let actions = vec![CompiledAction::Stop];

    let failure = execute_compiled_actions_resumable(&backend, &torrent, &actions, 0, None, None)
        .unwrap_err();
    assert_eq!(failure.kind, ActionFailureKind::MissingTorrent);
    assert!(failure.error.contains("torrent 99 no longer exists"));
}

#[test]
fn test_matches_compiled_rule_mismatches() {
    let torrent = Torrent {
        name: "Movie.2026.1080p".into(),
        labels: vec!["movies".into()],
        tracker_stats: vec![],
        ..Default::default()
    };

    // Label mismatch
    let rule_label = CompiledRule {
        require_labels: Some(vec!["tv".into()]),
        require_tracker: None,
        name_pattern: None,
        actions: vec![],
    };
    assert!(!matches_compiled_rule(&torrent, &rule_label));

    // Tracker mismatch
    let rule_tracker = CompiledRule {
        require_labels: None,
        require_tracker: Some("example.com".into()),
        name_pattern: None,
        actions: vec![],
    };
    assert!(!matches_compiled_rule(&torrent, &rule_tracker));

    // Name pattern mismatch
    let rule_name = CompiledRule {
        require_labels: None,
        require_tracker: None,
        name_pattern: Some(regex::Regex::new("^Show").unwrap()),
        actions: vec![],
    };
    assert!(!matches_compiled_rule(&torrent, &rule_name));
}

#[test]
fn test_event_scheduler_fail_missing_torrent() {
    let mut scheduler = EventScheduler::new();
    scheduler.enqueue(event_batch(99, LifecycleEventKind::Added));
    assert_eq!(scheduler.take_ready().len(), 1);

    let failure = ActionFailure {
        progress: ActionProgress::default(),
        kind: ActionFailureKind::MissingTorrent,
        error: "torrent missing".into(),
    };
    scheduler.fail(&format!("{:040x}", 99), failure);
    assert!(scheduler.take_ready().is_empty());
}

#[test]
fn test_events_coverage_completion() {
    // 1. matches_compiled_rule with matching require_tracker
    let torrent_tracker = Torrent {
        name: "TrackerTorrent".into(),
        tracker_stats: vec![TrackerStats {
            host: "tracker.example.com".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rule_tracker = CompiledRule {
        require_labels: None,
        require_tracker: Some("example.com".into()),
        name_pattern: None,
        actions: vec![],
    };
    assert!(matches_compiled_rule(&torrent_tracker, &rule_tracker));

    // 2. PrioritizeFiles with regex pattern matching files
    use crate::config::FilePriorityConfig;
    use crate::protocol::{FileStats, TorrentFile};

    let torrent = Torrent {
        id: 12,
        hash_string: format!("{:040x}", 12),
        name: "PatternTorrent".into(),
        download_dir: "/downloads".into(),
        files: vec![TorrentFile {
            name: "video.mkv".into(),
            ..Default::default()
        }],
        file_stats: vec![FileStats {
            priority: 0,
            wanted: true,
            bytes_completed: 0,
        }],
        ..Default::default()
    };
    let backend = FakeActionBackend {
        detail: Mutex::new(Some(torrent.clone())),
        ..Default::default()
    };
    let actions = vec![CompiledAction::PrioritizeFiles {
        first_alphabetical: None,
        pattern: Some(regex::Regex::new("\\.mkv$").expect("regex")),
        priority: FilePriorityConfig::High,
    }];
    assert!(
        execute_compiled_actions_resumable(&backend, &torrent, &actions, 0, None, None).is_ok()
    );

    // 3. TransmissionClient ActionBackend::run_command error paths
    use crate::test_support::ScriptedServer;
    let server = ScriptedServer::start(vec![]);
    let client = TransmissionClient::new(&server.url, None, None);
    assert!(
        ActionBackend::run_command(&client, "nonexistent_command_xyz_999", &[], "", "").is_err()
    );
    assert!(ActionBackend::run_command(&client, "false", &[], "", "").is_err());
}

#[test]
fn test_event_automation_audit_trail_generation() {
    use crate::config::{ActionConfig, EventsConfig, FilePriorityConfig, RuleConfig};
    use crate::protocol::{FileStats, TorrentFile};
    use std::fs::File;
    use std::io::Write;

    let mut log_content = String::new();
    log_content.push_str("=================================================================\n");
    log_content.push_str("          TRST EVENT AUTOMATION AUDIT TRAIL EVIDENCE\n");
    log_content.push_str("=================================================================\n\n");

    // 1. Define configuration
    log_content.push_str("### 1. DEFINING RULE-BASED AUTOMATION CONFIGURATION\n");
    let cfg = EventsConfig {
        on_torrent_added: vec![RuleConfig {
            require_labels: None,
            require_tracker: Some("nyaa.si".into()),
            name_pattern: None,
            actions: vec![
                ActionConfig::SetLabels {
                    labels: vec!["anime".into()],
                },
                ActionConfig::PrioritizeFiles {
                    first_alphabetical: None,
                    pattern: Some("(?i).*\\.mkv$".into()),
                    priority: FilePriorityConfig::High,
                },
                ActionConfig::PrioritizeFiles {
                    first_alphabetical: None,
                    pattern: Some("(?i).*\\.txt$".into()),
                    priority: FilePriorityConfig::Skip,
                },
            ],
        }],
        on_download_started: vec![RuleConfig {
            require_labels: Some(vec!["tv".into(), "movies".into()]),
            require_tracker: None,
            name_pattern: None,
            actions: vec![ActionConfig::SetSequential { enabled: true }],
        }],
        on_download_finished: vec![RuleConfig {
            require_labels: None,
            require_tracker: None,
            name_pattern: Some("(?i).*S\\d{2}E\\d{2}.*".into()),
            actions: vec![
                ActionConfig::SetLocation {
                    path: "/media/tv_shows".into(),
                },
                ActionConfig::Execute {
                    command: "echo".into(),
                    args: vec!["Processed {name} (ID: {id}) in {dir}".into()],
                },
            ],
        }],
    };
    log_content.push_str(&format!("{:#?}\n\n", cfg));

    // 2. Compile configuration
    log_content.push_str("### 2. COMPILING EVENTS CONFIGURATION\n");
    let compiled = CompiledEventsConfig::from_config(cfg).expect("compile rules");
    log_content.push_str("✓ Successfully compiled all regex filters and rules.\n\n");

    // 3. Setup backend and simulation tracker
    let mut tracker = LifecycleTracker::default();
    tracker.observe(&[]);

    // Torrent A: Anime Torrent added
    let torrent_a = Torrent {
        id: 101,
        hash_string: format!("{:040x}", 101),
        name: "Frieren Beyond Journeys End - 01.mkv".into(),
        status: 0, // Stopped
        percent_done: 0.0,
        tracker_stats: vec![TrackerStats {
            host: "tracker.nyaa.si".into(),
            ..Default::default()
        }],
        files: vec![
            TorrentFile {
                name: "Frieren Beyond Journeys End - 01.mkv".into(),
                ..Default::default()
            },
            TorrentFile {
                name: "Readme.txt".into(),
                ..Default::default()
            },
        ],
        file_stats: vec![
            FileStats {
                priority: 0,
                wanted: true,
                bytes_completed: 0,
            },
            FileStats {
                priority: 0,
                wanted: true,
                bytes_completed: 0,
            },
        ],
        ..Default::default()
    };

    // Torrent B: Movies/TV Torrent starting download
    let torrent_b = Torrent {
        id: 202,
        hash_string: format!("{:040x}", 202),
        name: "Inception.2010.1080p.mkv".into(),
        status: 4, // Downloading
        percent_done: 0.1,
        labels: vec!["movies".into()],
        ..Default::default()
    };

    // Torrent C: Episode finishing download
    let torrent_c_before = Torrent {
        id: 303,
        hash_string: format!("{:040x}", 303),
        name: "The.Simpsons.S35E05.1080p.mkv".into(),
        status: 4, // Downloading
        percent_done: 0.99,
        download_dir: "/downloads/incoming".into(),
        ..Default::default()
    };
    let torrent_c_after = Torrent {
        id: 303,
        hash_string: format!("{:040x}", 303),
        name: "The.Simpsons.S35E05.1080p.mkv".into(),
        status: 6, // Seeding / Done
        percent_done: 1.0,
        download_dir: "/downloads/incoming".into(),
        ..Default::default()
    };

    let backend = FakeActionBackend {
        detail: Mutex::new(Some(torrent_a.clone())),
        ..Default::default()
    };

    // 4. Run through automation pipeline and log matches/actions
    log_content.push_str("### 4. SIMULATING LIFECYCLE EVENTS & PIPELINE ACTIONS\n");

    // --- CASE 1: Torrent A added ---
    log_content.push_str(&format!(
        "--> [Scenario A] Torrent added: '{}'\n",
        torrent_a.name
    ));
    let observed = tracker.observe(std::slice::from_ref(&torrent_a));
    assert_eq!(observed.len(), 1);
    let (t, kind) = &observed[0];
    assert_eq!(*kind, LifecycleEventKind::Added);
    log_content.push_str(&format!("  ✓ Detected event: {:?}\n", kind));

    // Evaluate rules for on_torrent_added
    let rules = &compiled.on_torrent_added;
    for (rule_idx, rule) in rules.iter().enumerate() {
        let is_match = matches_compiled_rule(t, rule);
        log_content.push_str(&format!(
            "  Evaluating Rule #{}: Match? {}\n",
            rule_idx + 1,
            is_match
        ));
        if is_match {
            let result =
                execute_compiled_actions_resumable(&backend, t, &rule.actions, 0, None, None);
            log_content.push_str(&format!(
                "    Executing Actions: {:#?}\n",
                rule.actions
                    .iter()
                    .map(|a| match a {
                        CompiledAction::SetLabels { labels } => format!("SetLabels({:?})", labels),
                        CompiledAction::PrioritizeFiles {
                            pattern, priority, ..
                        } => format!(
                            "PrioritizeFiles(pattern: {:?}, priority: {:?})",
                            pattern, priority
                        ),
                        _ => "Other".into(),
                    })
                    .collect::<Vec<_>>()
            ));
            assert!(result.is_ok());
            log_content.push_str("    ✓ Execution complete.\n");
        }
    }
    log_content.push('\n');

    // --- CASE 2: Torrent B download started ---
    // Seed tracker with initial torrent state (as if it was stopped)
    let mut tracker_b = LifecycleTracker::default();
    tracker_b.observe(&[]);
    let torrent_b_stopped = Torrent {
        status: 0,
        ..torrent_b.clone()
    };
    tracker_b.observe(&[torrent_b_stopped]);

    log_content.push_str(&format!(
        "--> [Scenario B] Torrent download started: '{}'\n",
        torrent_b.name
    ));
    let observed_b = tracker_b.observe(std::slice::from_ref(&torrent_b));
    assert_eq!(observed_b.len(), 1);
    let (t_b, kind_b) = &observed_b[0];
    assert_eq!(*kind_b, LifecycleEventKind::DownloadStarted);
    log_content.push_str(&format!("  ✓ Detected event: {:?}\n", kind_b));

    *backend.detail.lock().unwrap() = Some(torrent_b.clone());

    // Evaluate rules for on_download_started
    let rules_b = &compiled.on_download_started;
    for (rule_idx, rule) in rules_b.iter().enumerate() {
        let is_match = matches_compiled_rule(t_b, rule);
        log_content.push_str(&format!(
            "  Evaluating Rule #{}: Match? {}\n",
            rule_idx + 1,
            is_match
        ));
        if is_match {
            let result =
                execute_compiled_actions_resumable(&backend, t_b, &rule.actions, 0, None, None);
            log_content.push_str(&format!(
                "    Executing Actions: {:#?}\n",
                rule.actions
                    .iter()
                    .map(|a| match a {
                        CompiledAction::SetSequential { enabled } =>
                            format!("SetSequential(enabled: {})", enabled),
                        _ => "Other".into(),
                    })
                    .collect::<Vec<_>>()
            ));
            assert!(result.is_ok());
            log_content.push_str("    ✓ Execution complete.\n");
        }
    }
    log_content.push('\n');

    // --- CASE 3: Torrent C download finished ---
    let mut tracker_c = LifecycleTracker::default();
    tracker_c.observe(&[]);
    tracker_c.observe(&[torrent_c_before]);

    log_content.push_str(&format!(
        "--> [Scenario C] Torrent download finished: '{}'\n",
        torrent_c_after.name
    ));
    let observed_c = tracker_c.observe(std::slice::from_ref(&torrent_c_after));
    assert_eq!(observed_c.len(), 1);
    let (t_c, kind_c) = &observed_c[0];
    assert_eq!(*kind_c, LifecycleEventKind::DownloadFinished);
    log_content.push_str(&format!("  ✓ Detected event: {:?}\n", kind_c));

    *backend.detail.lock().unwrap() = Some(torrent_c_after.clone());

    // Evaluate rules for on_download_finished
    let rules_c = &compiled.on_download_finished;
    for (rule_idx, rule) in rules_c.iter().enumerate() {
        let is_match = matches_compiled_rule(t_c, rule);
        log_content.push_str(&format!(
            "  Evaluating Rule #{}: Match? {}\n",
            rule_idx + 1,
            is_match
        ));
        if is_match {
            let result =
                execute_compiled_actions_resumable(&backend, t_c, &rule.actions, 0, None, None);
            log_content.push_str(&format!(
                "    Executing Actions: {:#?}\n",
                rule.actions
                    .iter()
                    .map(|a| match a {
                        CompiledAction::SetLocation { path } =>
                            format!("SetLocation(path: {})", path),
                        CompiledAction::Execute { command, args } =>
                            format!("Execute(command: {}, args: {:?})", command, args),
                        _ => "Other".into(),
                    })
                    .collect::<Vec<_>>()
            ));
            assert!(result.is_ok());
            log_content.push_str("    ✓ Execution complete.\n");
        }
    }
    log_content.push('\n');

    // Write backend simulation results
    log_content.push_str("### 5. SIMULATED BACKEND INTERACTION CALLS RECORDED\n");
    for (idx, call) in backend.calls().iter().enumerate() {
        log_content.push_str(&format!(
            "  [{}] RPC / Action Dispatched -> {}\n",
            idx + 1,
            call
        ));
    }
    log_content.push_str("\n=================================================================\n");

    // 5. Save the log file
    let evidence_dir = std::env::temp_dir().join("no-mistakes-evidence");
    let _ = std::fs::create_dir_all(&evidence_dir);
    let evidence_path = evidence_dir.join("event-automation-audit.log");
    if let Ok(mut file) = File::create(&evidence_path) {
        let _ = file.write_all(log_content.as_bytes());
        println!(
            "✓ Successfully generated event automation audit trail at: {}",
            evidence_path.display()
        );
    }
}

#[test]
fn retry_remove_with_local_data_targets_hash_across_restart() {
    use crate::test_support::{Response, ScriptedServer};
    let hash_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let hash_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    let server = ScriptedServer::start(vec![
        // Attempt 1 under sid-1: get_detail returns torrent A, remove fails with 503.
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-1"),
        Response::json(serde_json::json!({
            "result": "success",
            "arguments": {
                "torrents": [{
                    "id": 1,
                    "hashString": hash_a,
                    "name": "alpha",
                    "downloadDir": "/downloads",
                    "labels": []
                }]
            }
        })),
        Response::status(503, "Service Unavailable"),
        // Server restarts with sid-2 where numeric id 1 is now torrent B (hash_b).
        // Retry calls get_detail then remove(delete-local-data: true): both must send hash_a.
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-2"),
        Response::json(serde_json::json!({
            "result": "success",
            "arguments": {
                "torrents": [{
                    "id": 2,
                    "hashString": hash_a,
                    "name": "alpha",
                    "downloadDir": "/downloads",
                    "labels": []
                }]
            }
        })),
        Response::json(serde_json::json!({"result": "success", "arguments": {}})),
    ]);
    let client = TransmissionClient::new(&server.url, None, None);
    let torrent_a = Torrent {
        id: 1,
        hash_string: hash_a.into(),
        name: "alpha".into(),
        download_dir: "/downloads".into(),
        ..Default::default()
    };
    let actions = vec![CompiledAction::Remove {
        delete_local_data: true,
    }];

    // Attempt 1 fails on remove.
    let failure = execute_compiled_actions_resumable(&client, &torrent_a, &actions, 0, None, None)
        .unwrap_err();
    assert_eq!(failure.kind, ActionFailureKind::Retryable);
    assert_eq!(failure.progress.next_action, 0);

    // Retry under sid-2 where id 1 belongs to hash_b.
    let res = execute_compiled_actions_resumable(
        &client,
        &torrent_a,
        &actions,
        failure.progress.next_action,
        failure.progress.current_dir,
        failure.progress.current_labels,
    );
    assert!(res.is_ok(), "retry should succeed: {res:?}");

    let _init_409 = server.request();
    let get1 = server.request();
    assert_eq!(get1.method(), "torrent-get");
    assert_eq!(get1.arguments()["ids"], serde_json::json!([hash_a]));
    let rem1 = server.request();
    assert_eq!(rem1.method(), "torrent-remove");
    assert_eq!(rem1.arguments()["ids"], serde_json::json!([hash_a]));
    assert_eq!(
        rem1.arguments()["delete-local-data"],
        serde_json::json!(true)
    );
    let _restart_409 = server.request();
    let get2 = server.request();
    assert_eq!(get2.method(), "torrent-get");
    assert_eq!(get2.arguments()["ids"], serde_json::json!([hash_a]));
    let rem2 = server.request();
    assert_eq!(rem2.method(), "torrent-remove");
    assert_eq!(rem2.arguments()["ids"], serde_json::json!([hash_a]));
    assert_eq!(
        rem2.arguments()["delete-local-data"],
        serde_json::json!(true)
    );
    assert_ne!(hash_a, hash_b);
}

#[test]
fn retry_mid_action_list_uses_hash_across_restart() {
    use crate::test_support::{Response, ScriptedServer};
    let hash_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    let server = ScriptedServer::start(vec![
        // Attempt 1 under sid-1:
        // get_detail OK -> action 0 (set_sequential) OK -> action 1 (set_labels) fails 503.
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-1"),
        Response::json(serde_json::json!({
            "result": "success",
            "arguments": {
                "torrents": [{
                    "id": 7,
                    "hashString": hash_a,
                    "name": "alpha",
                    "downloadDir": "/downloads",
                    "labels": ["initial"]
                }]
            }
        })),
        Response::json(serde_json::json!({"result": "success", "arguments": {}})),
        Response::status(503, "Service Unavailable"),
        // Server restarts with sid-2 (id 7 now belongs to another torrent).
        // Retry resumes at action 1: get_detail -> set_labels -> set_location -> stop.
        Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-2"),
        Response::json(serde_json::json!({
            "result": "success",
            "arguments": {
                "torrents": [{
                    "id": 99,
                    "hashString": hash_a,
                    "name": "alpha",
                    "downloadDir": "/downloads",
                    "labels": ["initial"]
                }]
            }
        })),
        Response::json(serde_json::json!({"result": "success", "arguments": {}})),
        Response::json(serde_json::json!({"result": "success", "arguments": {}})),
        Response::json(serde_json::json!({"result": "success", "arguments": {}})),
    ]);
    let client = TransmissionClient::new(&server.url, None, None);
    let torrent_a = Torrent {
        id: 7,
        hash_string: hash_a.into(),
        name: "alpha".into(),
        download_dir: "/downloads".into(),
        labels: vec!["initial".into()],
        ..Default::default()
    };
    let actions = vec![
        CompiledAction::SetSequential { enabled: true },
        CompiledAction::SetLabels {
            labels: vec!["done".into()],
        },
        CompiledAction::SetLocation {
            path: "/archive/{id}".into(),
        },
        CompiledAction::Stop,
    ];

    let failure = execute_compiled_actions_resumable(&client, &torrent_a, &actions, 0, None, None)
        .unwrap_err();
    assert_eq!(failure.kind, ActionFailureKind::Retryable);
    assert_eq!(
        failure.progress.next_action, 1,
        "retry must resume at failed middle action"
    );

    let done = execute_compiled_actions_resumable(
        &client,
        &torrent_a,
        &actions,
        failure.progress.next_action,
        failure.progress.current_dir,
        failure.progress.current_labels,
    )
    .expect("retry should complete remaining actions");
    assert_eq!(done.next_action, actions.len());
    assert_eq!(done.current_dir.as_deref(), Some("/archive/99"));

    let _init_409 = server.request();
    let get1 = server.request();
    assert_eq!(get1.arguments()["ids"], serde_json::json!([hash_a]));
    let seq1 = server.request();
    assert_eq!(seq1.arguments()["ids"], serde_json::json!([hash_a]));
    let lbl1 = server.request();
    assert_eq!(lbl1.arguments()["ids"], serde_json::json!([hash_a]));

    let _restart_409 = server.request();
    let get2 = server.request();
    assert_eq!(get2.arguments()["ids"], serde_json::json!([hash_a]));
    let lbl2 = server.request();
    assert_eq!(lbl2.method(), "torrent-set");
    assert_eq!(lbl2.arguments()["ids"], serde_json::json!([hash_a]));
    let loc2 = server.request();
    assert_eq!(loc2.method(), "torrent-set-location");
    assert_eq!(loc2.arguments()["ids"], serde_json::json!([hash_a]));
    // `{id}` is the ID after the restart; the old ID 7 is another torrent now.
    assert_eq!(
        loc2.arguments()["location"],
        serde_json::json!("/archive/99")
    );
    let stop2 = server.request();
    assert_eq!(stop2.method(), "torrent-stop");
    assert_eq!(stop2.arguments()["ids"], serde_json::json!([hash_a]));
}

#[test]
fn event_actions_refuse_torrent_without_hash() {
    let backend = FakeActionBackend::default();
    let torrent = Torrent {
        id: 42,
        name: "no-hash".into(),
        ..Default::default()
    };
    let actions = vec![CompiledAction::Remove {
        delete_local_data: true,
    }];

    let err = execute_compiled_actions_resumable(&backend, &torrent, &actions, 0, None, None)
        .unwrap_err();
    assert!(
        err.error.contains("missing hashString"),
        "unexpected error: {}",
        err.error
    );
    assert_eq!(err.kind, ActionFailureKind::MissingTorrent);
    assert!(
        backend.calls().is_empty(),
        "no backend call may run without hashString"
    );
}

fn torrent_with_hash(id: i64, hash: &str, status: i64, percent_done: f64) -> Torrent {
    Torrent {
        hash_string: hash.into(),
        ..event_torrent(id, status, percent_done)
    }
}

#[test]
fn restart_with_reused_id_does_not_queue_remove_for_finished_torrent() {
    use crate::config::{ActionConfig, Config, EventsConfig, RuleConfig};
    use crate::test_support::{HASH_A, HASH_B, ScriptedServer};

    let server = ScriptedServer::start(vec![]);
    let mut app = crate::app::App::new(
        TransmissionClient::new(&server.url, None, Some(1)),
        Config {
            events: EventsConfig {
                on_download_finished: vec![RuleConfig {
                    require_labels: None,
                    require_tracker: None,
                    name_pattern: None,
                    actions: vec![ActionConfig::Remove {
                        delete_local_data: true,
                    }],
                }],
                ..Default::default()
            },
            ..Default::default()
        },
    );

    // ID 7 is A at 50%, and B finished long ago. The restart swaps the two IDs.
    app.process_event_snapshot(&[
        torrent_with_hash(7, HASH_A, 4, 0.5),
        torrent_with_hash(8, HASH_B, 6, 1.0),
    ]);
    app.process_event_snapshot(&[
        torrent_with_hash(7, HASH_B, 6, 1.0),
        torrent_with_hash(8, HASH_A, 4, 0.5),
    ]);
    assert!(
        app.event_scheduler.queues.is_empty(),
        "no remove may be queued for B"
    );

    // A real finish of A is still seen under its new ID.
    app.process_event_snapshot(&[
        torrent_with_hash(7, HASH_B, 6, 1.0),
        torrent_with_hash(8, HASH_A, 6, 1.0),
    ]);
    assert_eq!(app.event_scheduler.queues.len(), 1);
}

#[test]
fn lifecycle_skips_rows_without_hash_and_forgets_removed_torrents() {
    use crate::test_support::{HASH_A, HASH_B};
    let mut tracker = LifecycleTracker::new();
    let a = torrent_with_hash(7, HASH_A, 4, 0.5);
    let b = torrent_with_hash(8, HASH_B, 6, 1.0);
    tracker.observe(&[a.clone(), torrent_with_hash(1, "", 4, 0.5)]);

    assert!(
        tracker
            .observe(&[a.clone(), torrent_with_hash(1, "", 6, 1.0)])
            .is_empty()
    );
    // B replaces A; when A comes back it is a new torrent.
    assert_eq!(tracker.observe(std::slice::from_ref(&b)).len(), 3);
    let events = tracker.observe(&[b, a]);
    assert_eq!(events[0].1, LifecycleEventKind::Added);
    assert_eq!(events[0].0.hash_string, HASH_A);
}

#[test]
fn scheduler_keeps_torrents_with_same_numeric_id_apart() {
    use crate::test_support::{HASH_A, HASH_B};
    let batch = |hash| EventBatch {
        torrent: torrent_with_hash(7, hash, 6, 1.0),
        ..event_batch(7, LifecycleEventKind::Added)
    };
    let mut scheduler = EventScheduler::new();
    scheduler.enqueue(batch(HASH_A));
    scheduler.enqueue(batch(HASH_B));
    assert_eq!(scheduler.take_ready().len(), 2, "A must not block B");

    scheduler.fail(
        HASH_A,
        ActionFailure {
            progress: ActionProgress::default(),
            kind: ActionFailureKind::MissingTorrent,
            error: "A is gone".into(),
        },
    );
    assert!(!scheduler.queues.contains_key(HASH_A));
    assert_eq!(
        scheduler.queues[HASH_B].pending.len(),
        1,
        "B must keep its actions"
    );
}

#[test]
fn execute_uses_the_current_id_but_the_name_that_the_rule_matched() {
    use crate::test_support::HASH_A;
    let backend = FakeActionBackend {
        detail: Mutex::new(Some(Torrent {
            name: "renamed; not checked by the rule".into(),
            ..torrent_with_hash(99, HASH_A, 6, 1.0)
        })),
        ..Default::default()
    };
    let actions = [CompiledAction::Execute {
        command: "notify".into(),
        args: vec!["{id}".into(), "{hash}".into(), "{name}".into()],
    }];

    // The batch was made when A still had ID 7.
    execute_compiled_actions(&backend, &torrent_with_hash(7, HASH_A, 6, 1.0), &actions).unwrap();

    assert_eq!(
        backend.calls()[1],
        format!("command:notify:99,{HASH_A},torrent-7")
    );
}

#[test]
fn execute_sets_transmission_dir_and_name_env_vars() {
    use crate::test_support::{HASH_A, Response, ScriptedServer};

    let tmp = tempfile::tempdir().expect("tempdir");
    let incoming = tmp.path().join("incoming");
    let moved = tmp.path().join("moved");
    let dest = tmp.path().join("organized.mkv");
    std::fs::create_dir_all(&moved).expect("create moved dir");
    let matched_name = "Example.Movie.2026.mkv";
    let src = moved.join(matched_name);
    std::fs::write(&src, b"video").expect("write source file");

    let server = ScriptedServer::start(vec![
        Response::json(serde_json::json!({
            "result": "success",
            "arguments": {
                "torrents": [{
                    "id": 7,
                    "hashString": HASH_A,
                    "name": "renamed-after-match.mkv",
                    "downloadDir": incoming.to_string_lossy(),
                    "labels": []
                }]
            }
        })),
        Response::json(serde_json::json!({"result": "success", "arguments": {}})),
    ]);
    let client = TransmissionClient::new(&server.url, None, None);
    let torrent = Torrent {
        name: matched_name.into(),
        ..torrent_with_hash(7, HASH_A, 6, 1.0)
    };
    let actions = [
        CompiledAction::SetLocation {
            path: moved.to_string_lossy().into_owned(),
        },
        CompiledAction::Execute {
            command: "sh".into(),
            args: vec![
                "-c".into(),
                r#"mv "$TR_TORRENT_DIR/$TR_TORRENT_NAME" "$1""#.into(),
                "sh".into(),
                dest.to_string_lossy().into_owned(),
            ],
        },
    ];

    execute_compiled_actions(&client, &torrent, &actions).expect("execute hook");

    assert!(!src.exists(), "source file should be moved");
    assert_eq!(std::fs::read(&dest).expect("read dest"), b"video");
}

#[test]
fn execute_without_set_location_uses_download_dir_with_spaces_and_quotes() {
    use crate::test_support::{HASH_A, Response, ScriptedServer};

    let tmp = tempfile::tempdir().expect("tempdir");
    let download_dir = tmp.path().join("my 'quoted' \"downloads\" dir");
    let stale_dir = tmp.path().join("stale dir");
    let dest = tmp.path().join("organized 'out'.mkv");
    std::fs::create_dir_all(&download_dir).expect("create download dir");
    let matched_name = "My 'Quoted' \"Movie\" 2026.mkv";
    let src = download_dir.join(matched_name);
    std::fs::write(&src, b"video").expect("write source file");

    let server = ScriptedServer::start(vec![Response::json(serde_json::json!({
        "result": "success",
        "arguments": {
            "torrents": [{
                "id": 7,
                "hashString": HASH_A,
                "name": "renamed-after-match.mkv",
                "downloadDir": download_dir.to_string_lossy(),
                "labels": []
            }]
        }
    }))]);
    let client = TransmissionClient::new(&server.url, None, None);
    let torrent = Torrent {
        name: matched_name.into(),
        download_dir: stale_dir.to_string_lossy().into_owned(),
        ..torrent_with_hash(7, HASH_A, 6, 1.0)
    };
    let actions = [CompiledAction::Execute {
        command: "sh".into(),
        args: vec![
            "-c".into(),
            r#"mv "$TR_TORRENT_DIR/$TR_TORRENT_NAME" "$1""#.into(),
            "sh".into(),
            dest.to_string_lossy().into_owned(),
        ],
    }];

    execute_compiled_actions(&client, &torrent, &actions).expect("execute hook");

    assert!(!src.exists(), "source file should be moved");
    assert_eq!(std::fs::read(&dest).expect("read dest"), b"video");
}
