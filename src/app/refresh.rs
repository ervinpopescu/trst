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

fn visible_torrent_ids(app: &App) -> Vec<i64> {
    app.filtered_torrents()
        .iter()
        .map(|torrent| torrent.id)
        .collect()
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

    let (selected_ids, cursor_id) = {
        let selected_ids: Vec<i64> = app
            .selected
            .iter()
            .filter_map(|&index| app.filtered_get(index).map(|t| t.id))
            .collect();
        (selected_ids, app.filtered_get(app.cursor).map(|t| t.id))
    };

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

    let visible_ids = visible_torrent_ids(app);
    app.selected = selected_ids
        .into_iter()
        .filter_map(|id| visible_ids.iter().position(|&visible_id| visible_id == id))
        .collect();
    if let Some(id) = cursor_id
        && let Some(index) = visible_ids.iter().position(|&visible_id| visible_id == id)
    {
        app.cursor = index;
    }
    app.clamp_cursor();
    true
}

fn fetch_torrent_list(
    client: &TransmissionClient,
    tx: &mpsc::Sender<RefreshMsg>,
    need_full: bool,
    need_dir: bool,
    list_fields: &'static [&'static str],
    discovered_dir: &mut Option<String>,
) {
    if need_full {
        let r = client.get_torrents(list_fields);
        if need_dir && let Ok(ref list) = r {
            *discovered_dir = list
                .iter()
                .find(|t| !t.download_dir.is_empty())
                .map(|t| t.download_dir.clone());
        }
        let _ = tx.send(RefreshMsg::Torrents(r));
    } else {
        let r = client.get_torrents_delta(list_fields);
        if need_dir && let Ok(ref delta) = r {
            *discovered_dir = delta
                .torrents
                .iter()
                .find(|t| !t.download_dir.is_empty())
                .map(|t| t.download_dir.clone());
        }
        let _ = tx.send(RefreshMsg::TorrentsDelta(r));
    }
}

fn replace_torrent_list(app: &mut App, mut list: Vec<Torrent>) {
    let (selected_ids, cursor_id) = {
        let selected_ids: Vec<i64> = app
            .selected
            .iter()
            .filter_map(|&index| app.filtered_get(index).map(|t| t.id))
            .collect();
        (selected_ids, app.filtered_get(app.cursor).map(|t| t.id))
    };
    set_default_dir_from_list(app, &list);
    app.sort_torrents(&mut list);
    app.torrents = list;
    app.rebuild_filter();

    let visible_ids = visible_torrent_ids(app);
    app.selected = selected_ids
        .into_iter()
        .filter_map(|id| visible_ids.iter().position(|&visible_id| visible_id == id))
        .collect();
    if let Some(id) = cursor_id
        && let Some(index) = visible_ids.iter().position(|&visible_id| visible_id == id)
    {
        app.cursor = index;
    }
    app.clamp_cursor();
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
        let need_trackers = self
            .filter_input
            .trim()
            .to_lowercase()
            .starts_with("tracker:")
            || self.has_tracker_event_rule();
        let fields = torrent_list_fields(need_trackers);
        match self.client.get_torrents(fields) {
            Ok(list) => {
                replace_torrent_list(self, list);
                self.have_full_snapshot = true;
                self.last_sync_at = Some(Instant::now());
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
        let Some(tid) = self.detail_torrent.as_ref().map(|t| t.id) else {
            return;
        };
        match self.client.get_torrent(tid, TORRENT_DETAIL_FIELDS) {
            Ok(Some(t)) => {
                self.detail_torrent = Some(t);
                self.clamp_file_cursor();
            }
            Ok(None) => {
                self.detail_torrent = None;
                self.file_cursor = 0;
                self.file_selected.clear();
                self.view = View::TorrentList;
            }
            Err(e) => {
                if is_auth_error(&e) {
                    self.pending_credentials_save = None;
                }
                self.set_error(e);
            }
        }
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
        let detail_id = self.detail_torrent.as_ref().map(|t| t.id);
        let free_tick = self.free_space_tick;
        let default_dir = self.default_download_dir.clone();
        let need_dir = default_dir.is_none();
        let need_full = !self.have_full_snapshot
            || self.client.session_epoch() != self.last_session_epoch
            || self
                .last_sync_at
                .is_none_or(|t| t.elapsed() >= FULL_RESYNC_GAP);
        let need_trackers = self
            .filter_input
            .trim()
            .to_lowercase()
            .starts_with("tracker:")
            || self.has_tracker_event_rule();
        let list_fields = torrent_list_fields(need_trackers);

        std::thread::spawn(move || {
            let mut discovered_dir: Option<String> = None;
            match view {
                View::TorrentList => {
                    fetch_torrent_list(
                        &client,
                        &tx,
                        need_full,
                        need_dir,
                        list_fields,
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
                        list_fields,
                        &mut discovered_dir,
                    );
                }
                View::Files | View::Details => {
                    if let Some(id) = detail_id {
                        let r = client.get_torrent(id, TORRENT_DETAIL_FIELDS);
                        let _ = tx.send(RefreshMsg::Detail(Box::new(r)));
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
                RefreshMsg::Torrents(result) => match result {
                    Ok(list) => {
                        replace_torrent_list(self, list);
                        self.have_full_snapshot = true;
                        self.last_session_epoch = self.client.session_epoch();
                        self.last_sync_at = Some(Instant::now());
                        self.dirty = true;
                        self.last_error = None;
                        self.error_since = None;
                        persist_pending_credentials(self);
                        if let Some(url) = self.pending_url_save.take() {
                            let mut cfg = crate::config::Config::load();
                            cfg.connection.url = Some(url);
                            if let Err(e) = cfg.save() {
                                self.set_error(format!("failed to save config: {e}"));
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
                RefreshMsg::TorrentsDelta(result) => match result {
                    Ok(delta) => {
                        // If the daemon restarted mid-flight (new session ID), discard
                        // the delta and force a full resync on the next tick.
                        if self.client.session_epoch() != self.last_session_epoch {
                            self.have_full_snapshot = false;
                        } else {
                            let changed = apply_torrent_delta(self, delta);
                            self.last_sync_at = Some(Instant::now());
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
                RefreshMsg::Detail(result) => match *result {
                    Ok(Some(t)) => {
                        self.detail_torrent = Some(t);
                        self.clamp_file_cursor();
                        self.dirty = true;
                    }
                    Ok(None) => {
                        self.detail_torrent = None;
                        self.view = View::TorrentList;
                        self.dirty = true;
                    }
                    Err(e) => {
                        if is_auth_error(&e) {
                            self.pending_credentials_save = None;
                        }
                        self.set_error(e);
                        self.dirty = true;
                    }
                },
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
                    torrent_id,
                    kind: _,
                    result,
                } => match result {
                    Ok(progress) => {
                        self.event_scheduler.complete(torrent_id, true, progress);
                        self.start_ready_event_actions();
                    }
                    Err(failure) => {
                        self.event_scheduler.fail(torrent_id, failure);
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
    }

    fn trigger_event_snapshot(&mut self) {
        if self.event_snapshot_in_flight {
            return;
        }
        self.event_snapshot_in_flight = true;
        let client = Arc::clone(&self.client);
        let tx = self.refresh_tx.clone();
        std::thread::spawn(move || {
            let result = client.get_torrents(crate::protocol::TORRENT_LIST_FIELDS);
            let _ = tx.send(crate::app::RefreshMsg::EventSnapshot(result));
        });
    }
}

#[cfg(test)]
mod tests;
