use crate::client::TransmissionClient;
use crate::protocol::{FilePriority, TORRENT_DETAIL_FIELDS, Torrent, TorrentRef};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

#[derive(Clone)]
pub enum CompiledAction {
    SetSequential {
        enabled: bool,
    },
    PrioritizeFiles {
        first_alphabetical: Option<usize>,
        pattern: Option<regex::Regex>,
        priority: crate::config::FilePriorityConfig,
    },
    SetLabels {
        labels: Vec<String>,
    },
    SetLocation {
        path: String,
    },
    Execute {
        command: String,
        args: Vec<String>,
    },
    Stop,
    Start,
    Remove {
        delete_local_data: bool,
    },
}

#[derive(Clone)]
pub struct CompiledRule {
    pub require_labels: Option<Vec<String>>,
    pub require_tracker: Option<String>,
    pub name_pattern: Option<regex::Regex>,
    pub actions: Vec<CompiledAction>,
}

#[derive(Clone)]
pub struct CompiledEventsConfig {
    pub on_torrent_added: Vec<CompiledRule>,
    pub on_download_started: Vec<CompiledRule>,
    pub on_download_finished: Vec<CompiledRule>,
}

impl CompiledEventsConfig {
    pub fn from_config(cfg: crate::config::EventsConfig) -> Result<Self, String> {
        let compile_actions =
            |actions: Vec<crate::config::ActionConfig>| -> Result<Vec<CompiledAction>, String> {
                actions
                    .into_iter()
                    .map(|a| match a {
                        crate::config::ActionConfig::SetSequential { enabled } => {
                            Ok(CompiledAction::SetSequential { enabled })
                        }
                        crate::config::ActionConfig::PrioritizeFiles {
                            first_alphabetical,
                            pattern,
                            priority,
                        } => {
                            let compiled_pattern = match pattern {
                                Some(p) => Some(
                                    regex::Regex::new(&p)
                                        .map_err(|e| format!("Invalid regex '{}': {}", p, e))?,
                                ),
                                None => None,
                            };
                            Ok(CompiledAction::PrioritizeFiles {
                                first_alphabetical,
                                pattern: compiled_pattern,
                                priority,
                            })
                        }
                        crate::config::ActionConfig::SetLabels { labels } => {
                            Ok(CompiledAction::SetLabels { labels })
                        }
                        crate::config::ActionConfig::SetLocation { path } => {
                            Ok(CompiledAction::SetLocation { path })
                        }
                        crate::config::ActionConfig::Execute { command, args } => {
                            Ok(CompiledAction::Execute { command, args })
                        }
                        crate::config::ActionConfig::Stop => Ok(CompiledAction::Stop),
                        crate::config::ActionConfig::Start => Ok(CompiledAction::Start),
                        crate::config::ActionConfig::Remove { delete_local_data } => {
                            Ok(CompiledAction::Remove { delete_local_data })
                        }
                    })
                    .collect()
            };

        let compile_rules =
            |rules: Vec<crate::config::RuleConfig>| -> Result<Vec<CompiledRule>, String> {
                rules
                    .into_iter()
                    .map(|r| {
                        let compiled_pattern = match r.name_pattern {
                            Some(p) => Some(
                                regex::Regex::new(&p)
                                    .map_err(|e| format!("Invalid regex '{}': {}", p, e))?,
                            ),
                            None => None,
                        };
                        Ok(CompiledRule {
                            require_labels: r.require_labels,
                            require_tracker: r.require_tracker,
                            name_pattern: compiled_pattern,
                            actions: compile_actions(r.actions)?,
                        })
                    })
                    .collect()
            };
        Ok(Self {
            on_torrent_added: compile_rules(cfg.on_torrent_added)?,
            on_download_started: compile_rules(cfg.on_download_started)?,
            on_download_finished: compile_rules(cfg.on_download_finished)?,
        })
    }
}

pub fn matches_compiled_rule(t: &Torrent, rule: &CompiledRule) -> bool {
    if let Some(req_labels) = &rule.require_labels
        && !req_labels.iter().any(|l| t.labels.contains(l))
    {
        return false;
    }
    if let Some(req_tracker) = &rule.require_tracker {
        let matches = t
            .tracker_stats
            .iter()
            .any(|ts| ts.host.contains(req_tracker));
        if !matches {
            return false;
        }
    }
    if let Some(re) = &rule.name_pattern
        && !re.is_match(&t.name)
    {
        return false;
    }
    true
}

pub trait ActionBackend: Send + Sync {
    fn set_sequential(&self, hash: &str, enabled: bool) -> Result<(), String>;
    fn get_detail(&self, hash: &str) -> Result<Option<Torrent>, String>;
    fn set_file_priorities(
        &self,
        hash: &str,
        priorities: &[(usize, FilePriority)],
    ) -> Result<(), String>;
    fn set_labels(&self, hash: &str, labels: &[String]) -> Result<(), String>;
    fn set_location(&self, hash: &str, path: &str) -> Result<(), String>;
    fn run_command(
        &self,
        command: &str,
        args: &[String],
        torrent_dir: &str,
        torrent_name: &str,
    ) -> Result<(), String>;
    fn stop(&self, hash: &str) -> Result<(), String>;
    fn start(&self, hash: &str) -> Result<(), String>;
    fn remove(&self, hash: &str, delete_local_data: bool) -> Result<(), String>;
}

pub fn substitute_torrent_vars(value: &str, torrent: &Torrent, current_dir: &str) -> String {
    value
        .replace("{id}", &torrent.id.to_string())
        .replace("{hash}", &torrent.hash_string)
        .replace("{name}", &torrent.name)
        .replace("{dir}", current_dir)
}

#[derive(Clone, Debug, Default)]
pub struct ActionProgress {
    pub next_action: usize,
    pub current_dir: Option<String>,
    pub current_labels: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionFailureKind {
    Retryable,
    MissingTorrent,
}

#[derive(Debug)]
pub struct ActionFailure {
    pub progress: ActionProgress,
    pub kind: ActionFailureKind,
    pub error: String,
}

pub fn execute_compiled_actions_resumable(
    backend: &dyn ActionBackend,
    torrent: &Torrent,
    actions: &[CompiledAction],
    start_action: usize,
    current_dir: Option<String>,
    current_labels: Option<Vec<String>>,
) -> Result<ActionProgress, ActionFailure> {
    let mut progress = ActionProgress {
        next_action: start_action,
        current_dir,
        current_labels,
    };
    if torrent.hash_string.is_empty() {
        return Err(ActionFailure {
            progress,
            kind: ActionFailureKind::MissingTorrent,
            error: format!(
                "cannot run event actions for torrent {}: missing hashString",
                torrent.id
            ),
        });
    }
    let hash = torrent.hash_string.as_str();
    let detail = match backend.get_detail(hash) {
        Ok(Some(detail)) => detail,
        Ok(None) => {
            return Err(ActionFailure {
                progress,
                kind: ActionFailureKind::MissingTorrent,
                error: format!("torrent {} no longer exists", torrent.id),
            });
        }
        Err(error) => {
            return Err(ActionFailure {
                progress,
                kind: ActionFailureKind::Retryable,
                error,
            });
        }
    };
    // Templates use the current ID, but the name that the rule matched: a later name is unchecked.
    let vars = Torrent {
        id: detail.id,
        ..torrent.clone()
    };
    let mut current_dir = progress
        .current_dir
        .take()
        .unwrap_or_else(|| detail.download_dir.clone());
    let mut current_labels = progress
        .current_labels
        .take()
        .unwrap_or_else(|| detail.labels.clone());

    for (index, action) in actions.iter().enumerate().skip(start_action) {
        let result = match action {
            CompiledAction::SetSequential { enabled } => backend.set_sequential(hash, *enabled),
            CompiledAction::PrioritizeFiles {
                first_alphabetical,
                pattern,
                priority,
            } => {
                let mut changes = Vec::new();
                let target_priority = priority.to_protocol();

                if let Some(re) = pattern {
                    for (index, file) in detail.files.iter().enumerate() {
                        if re.is_match(&file.name) {
                            changes.push((index, target_priority));
                        }
                    }
                }

                if let Some(count) = first_alphabetical {
                    let mut files: Vec<_> = detail.files.iter().enumerate().collect();
                    files.sort_by(|a, b| a.1.name.cmp(&b.1.name));
                    for (index, _) in files.into_iter().take(*count) {
                        changes.push((index, target_priority));
                    }
                }

                changes.sort_by_key(|change| change.0);
                changes.dedup_by_key(|change| change.0);
                if changes.is_empty() {
                    Ok(())
                } else {
                    backend.set_file_priorities(hash, &changes)
                }
            }
            CompiledAction::SetLabels { labels } => {
                let mut merged = current_labels.clone();
                for label in labels {
                    if !merged.contains(label) {
                        merged.push(label.clone());
                    }
                }
                backend.set_labels(hash, &merged).map(|()| {
                    current_labels = merged;
                })
            }
            CompiledAction::SetLocation { path } => {
                let path = substitute_torrent_vars(path, &vars, &current_dir);
                backend.set_location(hash, &path).map(|()| {
                    current_dir = path;
                })
            }
            CompiledAction::Execute { command, args } => {
                let args = args
                    .iter()
                    .map(|arg| substitute_torrent_vars(arg, &vars, &current_dir))
                    .collect::<Vec<_>>();
                backend.run_command(command, &args, &current_dir, &vars.name)
            }
            CompiledAction::Stop => backend.stop(hash),
            CompiledAction::Start => backend.start(hash),
            CompiledAction::Remove { delete_local_data } => {
                backend.remove(hash, *delete_local_data)
            }
        };
        if let Err(error) = result {
            return Err(ActionFailure {
                progress: ActionProgress {
                    next_action: index,
                    current_dir: Some(current_dir),
                    current_labels: Some(current_labels),
                },
                kind: ActionFailureKind::Retryable,
                error,
            });
        }
        progress.next_action = index + 1;
    }

    progress.current_dir = Some(current_dir);
    progress.current_labels = Some(current_labels);
    Ok(progress)
}

#[cfg(test)]
pub(crate) fn execute_compiled_actions(
    backend: &dyn ActionBackend,
    torrent: &Torrent,
    actions: &[CompiledAction],
) -> Result<(), String> {
    execute_compiled_actions_resumable(backend, torrent, actions, 0, None, None)
        .map(|_| ())
        .map_err(|failure| failure.error)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleEventKind {
    Added,
    DownloadStarted,
    DownloadFinished,
}

#[derive(Clone, Copy)]
struct LifecycleState {
    active: bool,
    complete: bool,
}

impl LifecycleState {
    fn from_torrent(torrent: &Torrent) -> Self {
        Self {
            active: torrent.status == 4,
            complete: torrent.percent_done >= 1.0,
        }
    }
}

#[derive(Default)]
pub struct LifecycleTracker {
    initialized: bool,
    /// Keyed by `hashString`: numeric IDs are reused after a daemon restart.
    previous: HashMap<String, LifecycleState>,
}

impl LifecycleTracker {
    pub fn new() -> Self {
        Self::default()
    }
    /// Compares a snapshot with the previous one. Rows without `hashString` are skipped.
    pub fn observe(&mut self, torrents: &[Torrent]) -> Vec<(Torrent, LifecycleEventKind)> {
        let hashed = || torrents.iter().filter(|t| !t.hash_string.is_empty());
        if !self.initialized {
            self.previous = hashed()
                .map(|t| (t.hash_string.clone(), LifecycleState::from_torrent(t)))
                .collect();
            self.initialized = true;
            return Vec::new();
        }

        let mut events = Vec::new();
        let mut seen = 0;

        for torrent in hashed() {
            seen += 1;
            let current = LifecycleState::from_torrent(torrent);
            match self.previous.get_mut(&torrent.hash_string) {
                None => {
                    self.previous.insert(torrent.hash_string.clone(), current);
                    events.push((torrent.clone(), LifecycleEventKind::Added));
                    if current.active || current.complete {
                        events.push((torrent.clone(), LifecycleEventKind::DownloadStarted));
                    }
                    if current.complete {
                        events.push((torrent.clone(), LifecycleEventKind::DownloadFinished));
                    }
                }
                Some(state) => {
                    let previous = std::mem::replace(state, current);
                    let started = !previous.active && current.active;
                    let finished = !previous.complete && current.complete;
                    if started || (finished && !previous.active && !current.active) {
                        events.push((torrent.clone(), LifecycleEventKind::DownloadStarted));
                    }
                    if finished {
                        events.push((torrent.clone(), LifecycleEventKind::DownloadFinished));
                    }
                }
            }
        }

        // Every current row is in `previous` now, so a larger map holds removed torrents.
        if self.previous.len() != seen {
            let current: HashSet<_> = hashed().map(|t| t.hash_string.as_str()).collect();
            self.previous
                .retain(|hash, _| current.contains(hash.as_str()));
        }

        events
    }
}

#[derive(Clone)]
pub struct EventBatch {
    pub torrent: Torrent,
    pub kind: LifecycleEventKind,
    pub actions: Vec<CompiledAction>,
    pub next_action: usize,
    pub current_dir: Option<String>,
    pub current_labels: Option<Vec<String>>,
}

#[derive(Default)]
struct TorrentEventQueue {
    pending: VecDeque<EventBatch>,
    running: bool,
}

#[derive(Default)]
pub struct EventScheduler {
    /// Keyed by `hashString`: numeric IDs are reused after a daemon restart.
    queues: BTreeMap<String, TorrentEventQueue>,
}

impl EventScheduler {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn enqueue(&mut self, batch: EventBatch) {
        self.queues
            .entry(batch.torrent.hash_string.clone())
            .or_default()
            .pending
            .push_back(batch);
    }

    pub fn take_ready(&mut self) -> Vec<EventBatch> {
        let mut ready = Vec::new();
        for queue in self.queues.values_mut() {
            if !queue.running
                && let Some(batch) = queue.pending.front().cloned()
            {
                queue.running = true;
                ready.push(batch);
            }
        }
        ready
    }

    pub fn complete(&mut self, hash: &str, succeeded: bool, progress: ActionProgress) {
        if let Some(queue) = self.queues.get_mut(hash) {
            queue.running = false;
            if succeeded {
                queue.pending.pop_front();
            } else if let Some(batch) = queue.pending.front_mut() {
                batch.next_action = progress.next_action;
                batch.current_dir = progress.current_dir;
                batch.current_labels = progress.current_labels;
            }
        }
        self.queues
            .retain(|_, queue| queue.running || !queue.pending.is_empty());
    }

    pub fn fail(&mut self, hash: &str, failure: ActionFailure) {
        if failure.kind == ActionFailureKind::MissingTorrent {
            self.queues.remove(hash);
        } else {
            self.complete(hash, false, failure.progress);
        }
    }
}
fn require_hash(hash: &str) -> Result<TorrentRef, String> {
    if hash.is_empty() {
        Err("cannot run event action: missing hashString".into())
    } else {
        Ok(TorrentRef::Hash(hash.to_string()))
    }
}

impl ActionBackend for TransmissionClient {
    fn set_sequential(&self, hash: &str, enabled: bool) -> Result<(), String> {
        let target = require_hash(hash)?;
        TransmissionClient::set_sequential_refs(self, &[target], enabled, None)
    }

    fn get_detail(&self, hash: &str) -> Result<Option<Torrent>, String> {
        require_hash(hash)?;
        TransmissionClient::get_torrent_by_hash(self, hash, TORRENT_DETAIL_FIELDS)
    }

    fn set_file_priorities(
        &self,
        hash: &str,
        priorities: &[(usize, FilePriority)],
    ) -> Result<(), String> {
        let target = require_hash(hash)?;
        TransmissionClient::set_file_priorities_refs(self, &[target], priorities)
    }

    fn set_labels(&self, hash: &str, labels: &[String]) -> Result<(), String> {
        let target = require_hash(hash)?;
        TransmissionClient::set_labels_refs(self, &[target], labels)
    }

    fn set_location(&self, hash: &str, path: &str) -> Result<(), String> {
        let target = require_hash(hash)?;
        TransmissionClient::set_location_refs(self, &[target], path, true)
    }

    fn run_command(
        &self,
        command: &str,
        args: &[String],
        torrent_dir: &str,
        torrent_name: &str,
    ) -> Result<(), String> {
        let status = std::process::Command::new(command)
            .args(args)
            .env("TR_TORRENT_DIR", torrent_dir)
            .env("TR_TORRENT_NAME", torrent_name)
            .status()
            .map_err(|e| format!("failed to run command {command:?}: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("command {command:?} exited with status {status}"))
        }
    }

    fn stop(&self, hash: &str) -> Result<(), String> {
        let target = require_hash(hash)?;
        TransmissionClient::stop_refs(self, &[target], None)
    }

    fn start(&self, hash: &str) -> Result<(), String> {
        let target = require_hash(hash)?;
        TransmissionClient::start_refs(self, &[target], None)
    }

    fn remove(&self, hash: &str, delete_local_data: bool) -> Result<(), String> {
        let target = require_hash(hash)?;
        TransmissionClient::remove_refs(self, &[target], delete_local_data)
    }
}

#[cfg(test)]
mod tests;
