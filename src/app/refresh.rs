use super::*;
use std::collections::{HashMap, HashSet};

/// Maximum gap between syncs before forcing a full torrent-get instead of `recently-active`.
/// Transmission's active window is 60 seconds; resyncing after 30s leaves safe headroom.
const FULL_RESYNC_GAP: Duration = Duration::from_secs(30);

fn is_auth_error(err: &str) -> bool {
    err == "HTTP 401 Unauthorized" || err.starts_with("HTTP 401") || err.starts_with("HTTP 403")
}

fn persist_pending_credentials(app: &mut App) {
    if let Some((username, password)) = app.pending_credentials_save.take() {
        let url = app.client.url.clone();
        let cfg_path = crate::config::config_path();
        std::thread::spawn(move || {
            if let Err(e) =
                persist_credentials_impl(&url, &username, &password, &cfg_path, credentials::save)
            {
                eprintln!("warning: failed to persist credentials: {e}");
            }
        });
    }
}

#[derive(Clone, PartialEq, Eq)]
enum SelectionKey {
    Hash(String),
    Id(i64),
}

impl SelectionKey {
    fn from_torrent(t: &Torrent) -> Self {
        if !t.hash_string.is_empty() {
            Self::Hash(t.hash_string.clone())
        } else {
            Self::Id(t.id)
        }
    }
}

fn capture_selection_and_cursor(app: &App) -> (Vec<SelectionKey>, Option<SelectionKey>) {
    let selected_keys = app
        .selected
        .iter()
        .filter_map(|&index| app.filtered_get(index).map(SelectionKey::from_torrent))
        .collect();
    let cursor_key = app.filtered_get(app.cursor).map(SelectionKey::from_torrent);
    (selected_keys, cursor_key)
}

fn restore_selection_and_cursor(
    app: &mut App,
    selected_keys: Vec<SelectionKey>,
    cursor_key: Option<SelectionKey>,
    allow_id_fallback: bool,
) {
    if selected_keys.is_empty() && cursor_key.is_none() {
        app.selected.clear();
        app.clamp_cursor();
        return;
    }

    let mut hash_to_vis: HashMap<&str, usize> = HashMap::new();
    let mut id_to_vis: HashMap<i64, usize> = HashMap::new();
    for (vis_idx, &torrent_idx) in app.filtered_indices.iter().enumerate() {
        if let Some(t) = app.torrents.get(torrent_idx) {
            if !t.hash_string.is_empty() {
                hash_to_vis.entry(t.hash_string.as_str()).or_insert(vis_idx);
            }
            if allow_id_fallback {
                id_to_vis.entry(t.id).or_insert(vis_idx);
            }
        }
    }

    let lookup = |key: &SelectionKey| -> Option<usize> {
        match key {
            SelectionKey::Hash(h) => hash_to_vis.get(h.as_str()).copied(),
            SelectionKey::Id(id) if allow_id_fallback => id_to_vis.get(id).copied(),
            SelectionKey::Id(_) => None,
        }
    };

    app.selected = selected_keys.iter().filter_map(lookup).collect();
    if let Some(ref key) = cursor_key
        && let Some(index) = lookup(key)
    {
        app.cursor = index;
    }
    app.clamp_cursor();
}

fn set_default_dir_from_list(app: &mut App, list: &[Torrent]) {
    if app.default_download_dir.is_none()
        && let Some(dir) = list
            .iter()
            .find(|t| !t.download_dir.is_empty())
            .map(|t| t.download_dir.clone())
    {
        app.default_download_dir = Some(dir);
    }
}

fn apply_torrent_delta(app: &mut App, delta: TorrentsArgs) -> bool {
    if delta.torrents.is_empty() && delta.removed.is_empty() {
        return false;
    }

    let (selected_keys, cursor_key) = capture_selection_and_cursor(app);

    if !delta.removed.is_empty() {
        let removed: HashSet<i64> = delta.removed.into_iter().collect();
        app.torrents.retain(|t| !removed.contains(&t.id));
    }

    let mut pos_by_id: HashMap<i64, usize> = app
        .torrents
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id, i))
        .collect();
    for updated in delta.torrents {
        if let Some(&idx) = pos_by_id.get(&updated.id) {
            app.torrents[idx] = updated;
        } else {
            let idx = app.torrents.len();
            pos_by_id.insert(updated.id, idx);
            app.torrents.push(updated);
        }
    }

    if app.default_download_dir.is_none()
        && let Some(dir) = app
            .torrents
            .iter()
            .find(|t| !t.download_dir.is_empty())
            .map(|t| t.download_dir.clone())
    {
        app.default_download_dir = Some(dir);
    }

    let mut list = std::mem::take(&mut app.torrents);
    app.sort_torrents(&mut list);
    app.torrents = list;
    app.rebuild_filter();

    restore_selection_and_cursor(app, selected_keys, cursor_key, true);
    true
}

fn fetch_torrent_list(
    client: &TransmissionClient,
    tx: &mpsc::Sender<RefreshMsg>,
    need_full: bool,
    need_dir: bool,
    need_trackers: bool,
    discovered_dir: &mut Option<String>,
) {
    let list_fields = torrent_list_fields(need_trackers);
    if need_full {
        let r = client.get_torrents_with_epoch(list_fields);
        if need_dir && let Ok((ref list, _)) = r {
            *discovered_dir = list
                .iter()
                .find(|t| !t.download_dir.is_empty())
                .map(|t| t.download_dir.clone());
        }
        let _ = tx.send(RefreshMsg::Torrents {
            result: r,
            has_trackers: need_trackers,
        });
    } else {
        let r = client.get_torrents_delta_with_epoch(list_fields);
        if need_dir && let Ok((ref delta, _)) = r {
            *discovered_dir = delta
                .torrents
                .iter()
                .find(|t| !t.download_dir.is_empty())
                .map(|t| t.download_dir.clone());
        }
        let _ = tx.send(RefreshMsg::TorrentsDelta {
            result: r,
            has_trackers: need_trackers,
        });
    }
}

fn replace_torrent_list(app: &mut App, mut list: Vec<Torrent>, allow_id_fallback: bool) {
    let (selected_keys, cursor_key) = capture_selection_and_cursor(app);
    set_default_dir_from_list(app, &list);
    app.sort_torrents(&mut list);
    app.torrents = list;
    app.rebuild_filter();

    restore_selection_and_cursor(app, selected_keys, cursor_key, allow_id_fallback);
}

/// `hashString` of the open detail torrent; a numeric ID is not safe across daemon restarts.
fn open_detail_hash(app: &App) -> Option<String> {
    app.detail_torrent
        .as_ref()
        .map(|t| t.hash_string.clone())
        .filter(|hash| !hash.is_empty())
}

/// Applies a detail response for `hash`, unless a newer request or another torrent superseded it.
fn apply_detail(
    app: &mut App,
    hash: &str,
    generation: u64,
    result: Result<Option<Torrent>, String>,
) {
    if generation != app.detail_generation {
        return;
    }
    app.dirty = true;
    match result {
        Err(e) => {
            if is_auth_error(&e) {
                app.pending_credentials_save = None;
            }
            app.set_error(e);
        }
        Ok(_)
            if app
                .detail_torrent
                .as_ref()
                .is_none_or(|t| t.hash_string != hash) => {}
        Ok(Some(t)) => {
            app.detail_torrent = Some(t);
            app.clamp_file_cursor();
        }
        Ok(None) => {
            app.detail_torrent = None;
            app.file_cursor = 0;
            app.file_selected.clear();
            app.view = View::TorrentList;
            // An open prompt would act on the next torrent that the user opens.
            if matches!(
                app.modal,
                Some(Modal::Confirm {
                    kind: Confirm::DeleteFileFromDisk,
                    ..
                })
            ) {
                app.modal = None;
            }
        }
    }
}

/// Trait for background data fetching and state synchronization with the Transmission daemon.
pub trait AppRefresh {
    /// Synchronously fetches and updates the list of torrents.
    /// A successful response also persists credentials pending from the auth modal.
    fn refresh_torrents(&mut self);

    /// Synchronously fetches and updates details for the currently active detail torrent.
    fn refresh_detail(&mut self);

    /// Spawns a background thread to fetch torrent list, detail, or stats for the current tick.
    fn trigger_refresh(&mut self);

    /// Spawns a background thread to fetch a torrent list snapshot for event listening.
    fn trigger_event_snapshot(&mut self);

    /// Drains and applies pending background messages from the refresh channel.
    /// Successful main torrent-list responses also persist credentials pending from the auth modal.
    fn drain_results(&mut self);

    /// Reloads rsync state files when the rsync view is active.
    #[cfg(feature = "rsync")]
    fn refresh_rsync(&mut self);
}

impl AppRefresh for App {
    fn refresh_torrents(&mut self) {
        let need_trackers = self.needs_tracker_data();
        let fields = torrent_list_fields(need_trackers);
        match self.client.get_torrents_with_epoch(fields) {
            Ok((list, epoch)) => {
                let allow_id_fallback = epoch == self.last_session_epoch;
                replace_torrent_list(self, list, allow_id_fallback);
                self.have_full_snapshot = true;
                self.have_tracker_data = need_trackers;
                self.last_session_epoch = epoch;
                self.last_full_sync_at = Some(Instant::now());
                self.dirty = true;
                self.last_error = None;
                self.error_since = None;
                persist_pending_credentials(self);
            }
            Err(e) => {
                if is_auth_error(&e) {
                    self.pending_credentials_save = None;
                }
                self.set_error(e);
                self.dirty = true;
            }
        }
    }

    fn refresh_detail(&mut self) {
        let Some(hash) = open_detail_hash(self) else {
            return;
        };
        let generation = self.detail_generation.wrapping_add(1);
        self.detail_generation = generation;
        let result = self
            .client
            .get_torrent_by_hash(&hash, TORRENT_DETAIL_FIELDS);
        apply_detail(self, &hash, generation, result);
    }

    /// Spawn a background thread to refresh data for the current tick.
    /// No-ops if a refresh is already in flight.
    fn trigger_refresh(&mut self) {
        if self.refresh_in_flight {
            return;
        }
        self.refresh_in_flight = true;
        self.free_space_tick = self.free_space_tick.wrapping_add(1);

        let client = Arc::clone(&self.client);
        let tx = self.refresh_tx.clone();
        let view = self.view;
        let detail_hash = open_detail_hash(self);
        let detail_generation = self.detail_generation;
        let free_tick = self.free_space_tick;
        let default_dir = self.default_download_dir.clone();
        let need_dir = default_dir.is_none();
        let need_trackers = self.needs_tracker_data();
        let need_full = !self.have_full_snapshot
            || self.client.session_epoch() != self.last_session_epoch
            || self
                .last_full_sync_at
                .is_none_or(|t| t.elapsed() >= FULL_RESYNC_GAP)
            || (need_trackers && !self.have_tracker_data);

        std::thread::spawn(move || {
            let mut discovered_dir: Option<String> = None;
            match view {
                View::TorrentList => {
                    fetch_torrent_list(
                        &client,
                        &tx,
                        need_full,
                        need_dir,
                        need_trackers,
                        &mut discovered_dir,
                    );
                }
                #[cfg(feature = "rsync")]
                View::Rsync => {
                    fetch_torrent_list(
                        &client,
                        &tx,
                        need_full,
                        need_dir,
                        need_trackers,
                        &mut discovered_dir,
                    );
                }
                View::Files | View::Details => {
                    if let Some(hash) = detail_hash {
                        let r = client.get_torrent_by_hash(&hash, TORRENT_DETAIL_FIELDS);
                        let _ = tx.send(RefreshMsg::Detail {
                            hash,
                            generation: detail_generation,
                            result: Box::new(r),
                        });
                    }
                }
            }

            let stats = client.session_stats().ok();
            let dir = discovered_dir.as_deref().or(default_dir.as_deref());
            let free = if free_tick % 5 == 1 {
                dir.and_then(|d| client.free_space(d).ok())
            } else {
                None
            };
            let _ = tx.send(RefreshMsg::Stats {
                stats,
                free,
                default_dir: discovered_dir,
            });
        });
    }

    /// Apply any pending results from the background refresh thread.
    fn drain_results(&mut self) {
        while let Ok(msg) = self.refresh_rx.try_recv() {
            match msg {
                RefreshMsg::Torrents {
                    result,
                    has_trackers,
                } => match result {
                    Ok((list, epoch)) => {
                        // Ignore full lists from older daemon sessions.
                        if epoch < self.last_session_epoch {
                            continue;
                        }
                        if epoch < self.client.session_epoch() {
                            self.have_full_snapshot = false;
                            continue;
                        }
                        let allow_id_fallback = epoch == self.last_session_epoch;
                        replace_torrent_list(self, list, allow_id_fallback);
                        self.have_full_snapshot = true;
                        self.have_tracker_data = has_trackers;
                        self.last_session_epoch = epoch;
                        self.last_full_sync_at = Some(Instant::now());
                        self.dirty = true;
                        self.last_error = None;
                        self.error_since = None;
                        persist_pending_credentials(self);
                        if let Some(url) = self.pending_url_save.take() {
                            let mut cfg = crate::config::Config::load();
                            // Never rebind saved config credentials to another origin.
                            if !cfg.connection.has_credentials_for_other_origin(&url) {
                                cfg.connection.url = Some(url);
                                if let Err(e) = cfg.save() {
                                    self.set_error(format!("failed to save config: {e}"));
                                }
                            }
                        }
                        if self.has_event_rules() {
                            let torrents = self.torrents.clone();
                            self.process_event_snapshot(&torrents);
                        }
                    }
                    Err(e) => {
                        if is_auth_error(&e) {
                            self.pending_credentials_save = None;
                        }
                        self.set_error(e);
                        self.dirty = true;
                    }
                },
                RefreshMsg::TorrentsDelta {
                    result,
                    has_trackers,
                } => match result {
                    Ok((delta, epoch)) => {
                        // Discard deltas served by a different daemon session and force a
                        // full resync on the next tick.
                        if epoch != self.last_session_epoch
                            || self.client.session_epoch() != self.last_session_epoch
                        {
                            self.have_full_snapshot = false;
                        } else {
                            let delta_had_rows = !delta.torrents.is_empty();
                            let changed = apply_torrent_delta(self, delta);
                            if delta_had_rows && !has_trackers {
                                self.have_tracker_data = false;
                            }
                            if self.needs_tracker_data() && !self.have_tracker_data && !has_trackers
                            {
                                self.have_full_snapshot = false;
                            }
                            if self.last_error.take().is_some() {
                                self.error_since = None;
                                self.dirty = true;
                            }
                            if changed {
                                self.dirty = true;
                                if self.has_event_rules() {
                                    let torrents = self.torrents.clone();
                                    self.process_event_snapshot(&torrents);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        self.have_full_snapshot = false;
                        if is_auth_error(&e) {
                            self.pending_credentials_save = None;
                        }
                        self.set_error(e);
                        self.dirty = true;
                    }
                },
                RefreshMsg::Detail {
                    hash,
                    generation,
                    result,
                } => apply_detail(self, &hash, generation, *result),
                RefreshMsg::EventSnapshot(result) => {
                    self.event_snapshot_in_flight = false;
                    match result {
                        Ok(torrents) => self.process_event_snapshot(&torrents),
                        Err(e) => {
                            if is_auth_error(&e) {
                                self.pending_credentials_save = None;
                            }
                            self.set_error(e);
                        }
                    }
                }
                RefreshMsg::ActionComplete {
                    hash,
                    kind: _,
                    result,
                } => match result {
                    Ok(progress) => {
                        self.event_scheduler.complete(&hash, true, progress);
                        self.start_ready_event_actions();
                    }
                    Err(failure) => {
                        self.event_scheduler.fail(&hash, failure);
                    }
                },
                RefreshMsg::Stats {
                    stats,
                    free,
                    default_dir,
                } => {
                    if let Some(s) = stats {
                        if self.have_full_snapshot && s.torrent_count != self.torrents.len() as i64
                        {
                            self.have_full_snapshot = false;
                        }
                        let changed = self.stats.as_ref().is_none_or(|prev| {
                            prev.torrent_count != s.torrent_count
                                || prev.download_speed != s.download_speed
                                || prev.upload_speed != s.upload_speed
                        });
                        if changed {
                            self.dirty = true;
                        }
                        self.stats = Some(s);
                    }
                    if let Some(dir) = default_dir {
                        if self.default_download_dir.as_deref() != Some(dir.as_str()) {
                            self.dirty = true;
                        }
                        self.default_download_dir = Some(dir);
                    }
                    if let Some(f) = free {
                        if self
                            .free
                            .as_ref()
                            .is_none_or(|prev| prev.size_bytes != f.size_bytes)
                        {
                            self.dirty = true;
                        }
                        self.free = Some(f);
                    }
                    self.refresh_in_flight = false;
                }
            }
        }
    }

    #[cfg(feature = "rsync")]
    fn refresh_rsync(&mut self) {
        self.rsync_state = crate::rsync::RsyncState::load();
        self.dirty = true;
    }

    fn trigger_event_snapshot(&mut self) {
        if self.event_snapshot_in_flight || !self.has_event_rules() {
            return;
        }
        self.event_snapshot_in_flight = true;
        let client = Arc::clone(&self.client);
        let tx = self.refresh_tx.clone();
        let fields = torrent_list_fields(self.has_tracker_event_rule());
        std::thread::spawn(move || {
            let result = client.get_torrents(fields);
            let _ = tx.send(crate::app::RefreshMsg::EventSnapshot(result));
        });
    }
}

#[cfg(test)]
mod tests;
