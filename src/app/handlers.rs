use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Trait for handling keyboard events, periodic ticks, and modal inputs across TUI views.
pub trait AppHandlers {
    /// Handles top-level key events, routing to active modals, views, or global shortcuts.
    fn handle_key(&mut self, key: KeyEvent);

    /// Handles periodic timer tick events, triggering refresh threads and error timeouts.
    fn handle_tick(&mut self);

    /// Handles keyboard events when viewing the main torrent list.
    fn handle_torrent_list_key(&mut self, key: KeyEvent);

    /// Handles keyboard events when viewing torrent file details.
    fn handle_files_key(&mut self, key: KeyEvent);

    /// Handles keyboard events when viewing torrent general details.
    fn handle_details_key(&mut self, key: KeyEvent);

    /// Handles keyboard events when viewing the help overlay.
    fn handle_help_key(&mut self, key: KeyEvent);

    /// Handles keyboard events for URL, location, and path inputs in modals.
    fn handle_add_input(&mut self, key: KeyEvent);

    /// Handles keyboard events when typing filter text in the filter modal.
    fn handle_filter_input(&mut self, key: KeyEvent);

    /// Handles keyboard events when typing credentials in the authentication modal.
    /// Credentials are persisted only after a successful authentication request.
    fn handle_auth_input(&mut self, key: KeyEvent);

    /// Handles submit/completion for editing torrent labels.
    fn handle_label_input(&mut self);

    /// Handles keyboard events when viewing the rsync panel.
    #[cfg(feature = "rsync")]
    fn handle_rsync_key(&mut self, key: KeyEvent);
}

impl App {
    /// The detail torrent can be older than the daemon session, so only its hash is safe.
    fn reannounce_detail(&mut self) {
        let Some(t) = &self.detail_torrent else {
            return;
        };
        let target = TorrentRef::from_torrent(t);
        if matches!(target, TorrentRef::Id(_)) {
            self.set_error("cannot reannounce torrent: missing hashString");
        } else if let Err(e) = self.client.reannounce_refs(&[target], None) {
            self.set_error(e);
        }
    }
}

impl AppHandlers for App {
    fn handle_tick(&mut self) {
        if self.help.is_none() && !matches!(self.modal, Some(Modal::Auth { .. })) {
            self.trigger_refresh();
            let is_torrent_list = match self.view {
                View::TorrentList => true,
                #[cfg(feature = "rsync")]
                View::Rsync => true,
                _ => false,
            };
            if !is_torrent_list {
                self.trigger_event_snapshot();
            }
            #[cfg(feature = "rsync")]
            if self.view == View::Rsync {
                self.refresh_rsync();
            }
        }
        self.tick_autoclear();
    }

    #[cfg(feature = "rsync")]
    fn handle_rsync_key(&mut self, key: KeyEvent) {
        let (code, mods) = (key.code, key.modifiers);
        let b = &self.bindings;
        if b.back.matches(code, mods) || b.quit.matches(code, mods) || code == KeyCode::Esc {
            self.view = View::TorrentList;
        } else if code == KeyCode::Char('R') && mods == KeyModifiers::SHIFT {
            self.refresh_rsync();
        }
    }

    fn handle_torrent_list_key(&mut self, key: KeyEvent) {
        match &self.modal {
            Some(Modal::Auth { .. }) => {
                self.handle_auth_input(key);
                return;
            }
            Some(Modal::AddUrl(_))
            | Some(Modal::AddLocation { .. })
            | Some(Modal::ChangeLocation { .. }) => {
                self.handle_add_input(key);
                return;
            }
            _ => {}
        }

        if self.label_editing {
            match key.code {
                KeyCode::Enter => self.handle_label_input(),
                KeyCode::Esc => {
                    self.label_editing = false;
                    self.label_input.clear();
                    self.label_targets.clear();
                }
                KeyCode::Backspace => {
                    self.label_input.pop();
                }
                KeyCode::Char(c) => {
                    self.label_input.push(c);
                }
                _ => {}
            }
            return;
        }

        match &self.modal {
            Some(Modal::Filter) => {
                self.handle_filter_input(key);
                return;
            }
            Some(Modal::Confirm {
                kind: confirm @ (Confirm::Remove | Confirm::DeleteFiles),
                targets,
            }) => {
                let confirm = *confirm;
                match key.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') => {
                        let targets = targets.clone();
                        let delete = matches!(confirm, Confirm::DeleteFiles);
                        if !targets.is_empty()
                            && let Err(e) = self.client.remove_refs(&targets, delete)
                        {
                            self.set_error(e);
                        }
                        self.selected.clear();
                        self.modal = None;
                    }
                    _ => self.modal = None,
                }
                return;
            }
            _ => {}
        }

        let visible_len = self.filtered_torrents().len();
        let (code, mods) = (key.code, key.modifiers);
        let b = &self.bindings;

        let is_down = b.down.matches(code, mods) || code == KeyCode::Down;
        let is_select_down = b.select_down.matches(code, mods)
            || (code == KeyCode::Down && mods.contains(KeyModifiers::SHIFT));
        let is_up = b.up.matches(code, mods) || code == KeyCode::Up;
        let is_select_up = b.select_up.matches(code, mods)
            || (code == KeyCode::Up && mods.contains(KeyModifiers::SHIFT));

        if b.quit.matches(code, mods) || code == KeyCode::Esc {
            self.running = false;
        } else if b.help.matches(code, mods) {
            self.help = Some(0);
        } else if is_down || is_select_down {
            Self::move_down(
                &mut self.cursor,
                &mut self.selected,
                visible_len,
                is_select_down,
            );
        } else if is_up || is_select_up {
            Self::move_up(
                &mut self.cursor,
                &mut self.selected,
                visible_len,
                is_select_up,
            );
        } else if b.top.matches(code, mods) || code == KeyCode::Home {
            self.cursor = 0;
        } else if b.bottom.matches(code, mods) || code == KeyCode::End {
            if visible_len > 0 {
                self.cursor = visible_len - 1;
            }
        } else if b.select_toggle.matches(code, mods) {
            if self.selected.contains(&self.cursor) {
                self.selected.remove(&self.cursor);
            } else {
                self.selected.insert(self.cursor);
            }
        } else if b.enter.matches(code, mods) {
            let visible = self.filtered_torrents();
            if let Some(&torrent) = visible.get(self.cursor) {
                let tid = torrent.id;
                match self.client.get_torrent(tid, TORRENT_DETAIL_FIELDS) {
                    Ok(Some(t)) => {
                        self.detail_torrent = Some(t);
                        self.file_cursor = 0;
                        self.file_selected.clear();
                        self.view = View::Files;
                    }
                    Ok(None) => self.set_error("torrent not found"),
                    Err(e) => self.set_error(e),
                }
            }
        } else if b.details.matches(code, mods) {
            let visible = self.filtered_torrents();
            if let Some(&torrent) = visible.get(self.cursor) {
                let tid = torrent.id;
                match self.client.get_torrent(tid, TORRENT_DETAIL_FIELDS) {
                    Ok(Some(t)) => {
                        self.detail_torrent = Some(t);
                        self.view = View::Details;
                    }
                    Ok(None) => self.set_error("torrent not found"),
                    Err(e) => self.set_error(e),
                }
            }
        } else if b.pause.matches(code, mods) {
            let mut stopped_refs: Vec<TorrentRef> = Vec::new();
            let mut running_refs: Vec<TorrentRef> = Vec::new();
            for t in targeted_torrents(self) {
                let target = TorrentRef::from_torrent(t);
                if t.is_stopped() {
                    stopped_refs.push(target);
                } else {
                    running_refs.push(target);
                }
            }
            if !stopped_refs.is_empty() || !running_refs.is_empty() {
                let epoch = Some(self.last_session_epoch);
                if !stopped_refs.is_empty()
                    && let Err(e) = self.client.start_refs(&stopped_refs, epoch)
                {
                    self.set_error(e);
                }
                if !running_refs.is_empty()
                    && let Err(e) = self.client.stop_refs(&running_refs, epoch)
                {
                    self.set_error(e);
                }
                self.selected.clear();
            }
        } else if b.remove.matches(code, mods) || b.delete.matches(code, mods) {
            let kind = if b.delete.matches(code, mods) {
                Confirm::DeleteFiles
            } else {
                Confirm::Remove
            };
            let targets = self.target_refs();
            if targets.iter().any(|r| matches!(r, TorrentRef::Id(_))) {
                self.set_error("cannot remove torrent: missing hashString");
            } else if !targets.is_empty() {
                self.modal = Some(Modal::Confirm { kind, targets });
            }
        } else if b.add.matches(code, mods) {
            self.modal = Some(Modal::AddUrl(String::new()));
        } else if b.change_location.matches(code, mods) {
            let targets = self.target_refs();
            if targets.iter().any(|r| matches!(r, TorrentRef::Id(_))) {
                self.set_error("cannot move torrent: missing hashString");
            } else if !targets.is_empty() {
                // If only one torrent is selected, pre-fill its current location.
                let mut initial_loc = String::new();
                if targets.len() == 1
                    && let Some(t) = self.filtered_get(self.cursor)
                    && self.selected.is_empty()
                {
                    initial_loc = t.download_dir.clone();
                } else if targets.len() == 1
                    && let Some(&first_idx) = self.selected.first()
                    && let Some(t) = self.filtered_get(first_idx)
                {
                    initial_loc = t.download_dir.clone();
                }
                self.modal = Some(Modal::ChangeLocation {
                    location: initial_loc,
                    targets,
                });
            }
        } else if b.reannounce.matches(code, mods) {
            let targets = self.target_refs();
            if targets.is_empty() {
                return;
            }
            if let Err(e) = self
                .client
                .reannounce_refs(&targets, Some(self.last_session_epoch))
            {
                self.set_error(e);
            }
            self.selected.clear();
        } else if b.verify.matches(code, mods) {
            let targets = self.target_refs();
            if targets.is_empty() {
                return;
            }
            if let Err(e) = self
                .client
                .verify_refs(&targets, Some(self.last_session_epoch))
            {
                self.set_error(e);
            }
            self.selected.clear();
        } else if b.queue_up.matches(code, mods) {
            let targets = self.target_refs();
            if targets.is_empty() {
                return;
            }
            if let Err(e) = self.client.queue_move_refs(
                "queue-move-up",
                &targets,
                Some(self.last_session_epoch),
            ) {
                self.set_error(e);
            }
        } else if b.queue_down.matches(code, mods) {
            let targets = self.target_refs();
            if targets.is_empty() {
                return;
            }
            if let Err(e) = self.client.queue_move_refs(
                "queue-move-down",
                &targets,
                Some(self.last_session_epoch),
            ) {
                self.set_error(e);
            }
        } else if b.filter.matches(code, mods) {
            self.modal = Some(Modal::Filter);
            self.filter_input.clear();
            self.rebuild_filter();
        } else if b.sort.matches(code, mods) {
            self.sort_column = self.sort_column.next();
            self.selected.clear();
            let mut list = std::mem::take(&mut self.torrents);
            self.sort_torrents(&mut list);
            self.torrents = list;
            self.rebuild_filter();
        } else if b.sort_reverse.matches(code, mods) {
            self.sort_ascending = !self.sort_ascending;
            self.selected.clear();
            let mut list = std::mem::take(&mut self.torrents);
            self.sort_torrents(&mut list);
            self.torrents = list;
            self.rebuild_filter();
        } else if b.edit_labels.matches(code, mods) {
            let targets = self.target_refs();
            if targets.iter().any(|r| matches!(r, TorrentRef::Id(_))) {
                self.set_error("cannot edit labels: missing hashString");
            } else if let Some(t) = self.filtered_get(self.cursor) {
                self.label_input = t.labels.join(", ");
                self.label_targets = targets;
                self.label_editing = true;
            }
        } else if b.sequential.matches(code, mods) {
            let mut targets: Vec<TorrentRef> = Vec::new();
            let mut any_sequential = false;
            for t in targeted_torrents(self) {
                any_sequential |= t.sequential_download;
                targets.push(TorrentRef::from_torrent(t));
            }
            if !targets.is_empty() {
                if let Err(e) = self.client.set_sequential_refs(
                    &targets,
                    !any_sequential,
                    Some(self.last_session_epoch),
                ) {
                    self.set_error(e);
                }
                self.selected.clear();
            }
        }
        #[cfg(feature = "rsync")]
        if code == KeyCode::Char('R') && mods == KeyModifiers::SHIFT {
            self.refresh_rsync();
            self.view = View::Rsync;
        }
    }

    fn handle_filter_input(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter | KeyCode::Esc => {
                self.modal = None;
                self.cursor = 0;
                self.selected.clear();
            }
            KeyCode::Backspace => {
                self.filter_input.pop();
                self.rebuild_filter();
            }
            KeyCode::Char(c) => {
                self.filter_input.push(c);
                self.rebuild_filter();
            }
            _ => {}
        }
    }

    fn handle_add_input(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter => match self.modal.take() {
                Some(Modal::AddUrl(s)) => {
                    let url = s.trim().to_string();
                    if url.is_empty() {
                        self.modal = None;
                    } else {
                        self.modal = Some(Modal::AddLocation {
                            url,
                            location: self.default_download_dir.clone().unwrap_or_default(),
                        });
                    }
                }
                Some(Modal::AddLocation { url, location }) => {
                    let location = location.trim().to_string();
                    let dir = if location.is_empty() {
                        None
                    } else {
                        Some(location.as_str())
                    };
                    // If the input is a local .torrent file, send its bytes as base64 metainfo
                    // so the RPC works against both local and remote daemons.
                    let file_bytes = if url.ends_with(".torrent") {
                        std::fs::read(&url).ok()
                    } else {
                        None
                    };
                    if let Some(bytes) = file_bytes {
                        if let Err(e) = self.client.add_metainfo(&bytes, dir) {
                            self.set_error(e);
                        }
                    } else if let Err(e) = self.client.add(&url, dir) {
                        self.set_error(e);
                    }
                    self.modal = None;
                }
                Some(Modal::ChangeLocation { location, targets }) => {
                    let location = location.trim().to_string();
                    if !location.is_empty() && !targets.is_empty() {
                        // we move the files by default when changing location from UI
                        if let Err(e) = self.client.set_location_refs(&targets, &location, true) {
                            self.set_error(e);
                        }
                        self.selected.clear();
                    }
                    self.modal = None;
                }
                _ => self.modal = None,
            },
            KeyCode::Esc => {
                self.modal = None;
            }
            KeyCode::Backspace => match self.modal {
                Some(Modal::AddUrl(ref mut s)) => {
                    s.pop();
                }
                Some(Modal::AddLocation {
                    ref mut location, ..
                }) => {
                    location.pop();
                }
                Some(Modal::ChangeLocation {
                    ref mut location, ..
                }) => {
                    location.pop();
                }
                _ => {}
            },
            KeyCode::Char(c) => match self.modal {
                Some(Modal::AddUrl(ref mut s)) => {
                    s.push(c);
                }
                Some(Modal::AddLocation {
                    ref mut location, ..
                }) => {
                    location.push(c);
                }
                Some(Modal::ChangeLocation {
                    ref mut location, ..
                }) => {
                    location.push(c);
                }
                _ => {}
            },
            KeyCode::Tab => {
                // For location modals, extract the current input first so we can call
                // complete_location (which needs &mut self) without a borrow conflict.
                let location_completion: Option<String> = if matches!(
                    self.modal,
                    Some(Modal::AddLocation { .. }) | Some(Modal::ChangeLocation { .. })
                ) {
                    let current = match &self.modal {
                        Some(Modal::AddLocation { location, .. })
                        | Some(Modal::ChangeLocation { location, .. }) => location.clone(),
                        _ => unreachable!(),
                    };
                    self.complete_location(&current)
                } else {
                    None
                };

                match self.modal {
                    Some(Modal::AddUrl(ref mut s)) => {
                        if let Some(completed) = util::autocomplete_torrent_path(s) {
                            *s = completed;
                        }
                    }
                    Some(Modal::AddLocation {
                        ref mut location, ..
                    })
                    | Some(Modal::ChangeLocation {
                        ref mut location, ..
                    }) => {
                        if let Some(completed) = location_completion {
                            *location = completed;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn handle_auth_input(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.modal = None;
            }
            KeyCode::Tab => {
                if let Some(Modal::Auth {
                    ref mut focused, ..
                }) = self.modal
                {
                    *focused = match *focused {
                        AuthField::Username => AuthField::Password,
                        AuthField::Password => AuthField::Username,
                    };
                }
            }
            KeyCode::Down => {
                if let Some(Modal::Auth {
                    ref mut focused, ..
                }) = self.modal
                    && *focused == AuthField::Username
                {
                    *focused = AuthField::Password;
                }
            }
            KeyCode::Up => {
                if let Some(Modal::Auth {
                    ref mut focused, ..
                }) = self.modal
                    && *focused == AuthField::Password
                {
                    *focused = AuthField::Username;
                }
            }
            KeyCode::Enter => {
                if matches!(
                    self.modal,
                    Some(Modal::Auth {
                        focused: AuthField::Username,
                        ..
                    })
                ) {
                    if let Some(Modal::Auth {
                        ref mut focused, ..
                    }) = self.modal
                    {
                        *focused = AuthField::Password;
                    }
                    return;
                }
                let (username, password) = match self.modal.take() {
                    Some(Modal::Auth {
                        username, password, ..
                    }) => (username, password),
                    _ => return,
                };
                self.client.set_auth(&username, &password);
                self.pending_credentials_save = Some((username, password));
                self.refresh_torrents();
            }
            KeyCode::Backspace => {
                if let Some(Modal::Auth {
                    ref mut username,
                    ref mut password,
                    focused,
                }) = self.modal
                {
                    match focused {
                        AuthField::Username => {
                            username.pop();
                        }
                        AuthField::Password => {
                            password.pop();
                        }
                    }
                }
            }
            KeyCode::Char(c) => {
                if let Some(Modal::Auth {
                    ref mut username,
                    ref mut password,
                    focused,
                }) = self.modal
                {
                    match focused {
                        AuthField::Username => username.push(c),
                        AuthField::Password => password.push(c),
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_label_input(&mut self) {
        let targets = std::mem::take(&mut self.label_targets);
        if !targets.is_empty() {
            let labels: Vec<String> = self
                .label_input
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if let Err(e) = self.client.set_labels_refs(&targets, &labels) {
                self.set_error(e);
            } else {
                self.refresh_torrents();
            }
        }
        self.label_editing = false;
        self.label_input.clear();
    }

    fn handle_files_key(&mut self, key: KeyEvent) {
        if matches!(
            self.modal,
            Some(Modal::Confirm {
                kind: Confirm::DeleteFileFromDisk,
                ..
            })
        ) {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.delete_files_from_disk();
                    self.modal = None;
                }
                _ => self.modal = None,
            }
            return;
        }

        let file_count = self
            .detail_torrent
            .as_ref()
            .map(|t| t.files.len())
            .unwrap_or(0);

        let (code, mods) = (key.code, key.modifiers);
        let b = &self.bindings;

        let is_down = b.down.matches(code, mods) || code == KeyCode::Down;
        let is_select_down = b.select_down.matches(code, mods)
            || (code == KeyCode::Down && mods.contains(KeyModifiers::SHIFT));
        let is_up = b.up.matches(code, mods) || code == KeyCode::Up;
        let is_select_up = b.select_up.matches(code, mods)
            || (code == KeyCode::Up && mods.contains(KeyModifiers::SHIFT));

        if b.back.matches(code, mods) || b.quit.matches(code, mods) {
            self.view = View::TorrentList;
            self.file_selected.clear();
        } else if b.help.matches(code, mods) {
            self.help = Some(0);
        } else if is_down || is_select_down {
            Self::move_down(
                &mut self.file_cursor,
                &mut self.file_selected,
                file_count,
                is_select_down,
            );
        } else if is_up || is_select_up {
            Self::move_up(
                &mut self.file_cursor,
                &mut self.file_selected,
                file_count,
                is_select_up,
            );
        } else if b.top.matches(code, mods) || code == KeyCode::Home {
            self.file_cursor = 0;
        } else if b.bottom.matches(code, mods) || code == KeyCode::End {
            if file_count > 0 {
                self.file_cursor = file_count - 1;
            }
        } else if b.select_toggle.matches(code, mods) {
            if self.file_selected.contains(&self.file_cursor) {
                self.file_selected.remove(&self.file_cursor);
            } else {
                self.file_selected.insert(self.file_cursor);
            }
        } else if b.priority_up.matches(code, mods) {
            self.adjust_file_priority(true);
        } else if b.priority_down.matches(code, mods) {
            self.adjust_file_priority(false);
        } else if b.toggle_wanted.matches(code, mods) {
            self.toggle_file_wanted();
        } else if b.delete.matches(code, mods) {
            self.modal = Some(Modal::Confirm {
                kind: Confirm::DeleteFileFromDisk,
                targets: Vec::new(),
            });
        } else if b.reannounce.matches(code, mods) {
            self.reannounce_detail();
        }
    }

    fn handle_details_key(&mut self, key: KeyEvent) {
        let (code, mods) = (key.code, key.modifiers);
        let b = &self.bindings;

        if b.back.matches(code, mods) || b.quit.matches(code, mods) {
            self.view = View::TorrentList;
        } else if b.help.matches(code, mods) {
            self.help = Some(0);
        } else if b.enter.matches(code, mods) {
            self.file_cursor = 0;
            self.file_selected.clear();
            self.view = View::Files;
        } else if b.reannounce.matches(code, mods) {
            self.reannounce_detail();
        }
    }

    fn handle_help_key(&mut self, key: KeyEvent) {
        let (code, mods) = (key.code, key.modifiers);
        let b = &self.bindings;
        let close = b.quit.matches(code, mods)
            || b.back.matches(code, mods)
            || b.help.matches(code, mods)
            || code == KeyCode::Esc;
        let dn = b.down.matches(code, mods) || code == KeyCode::Down;
        let up = b.up.matches(code, mods) || code == KeyCode::Up;
        let top = b.top.matches(code, mods) || code == KeyCode::Home;

        if close {
            self.help = None;
        } else if let Some(scroll) = &mut self.help {
            if dn {
                *scroll = scroll.saturating_add(1);
            } else if up {
                *scroll = scroll.saturating_sub(1);
            } else if top {
                *scroll = 0;
            } else if code == KeyCode::PageDown {
                *scroll = scroll.saturating_add(10);
            } else if code == KeyCode::PageUp {
                *scroll = scroll.saturating_sub(10);
            }
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        if self.help.is_some() {
            self.handle_help_key(key);
            return;
        }
        match self.view {
            View::TorrentList => self.handle_torrent_list_key(key),
            View::Files => self.handle_files_key(key),
            View::Details => self.handle_details_key(key),
            #[cfg(feature = "rsync")]
            View::Rsync => self.handle_rsync_key(key),
        }
    }
}

fn targeted_torrents(app: &App) -> Vec<&Torrent> {
    if app.selected.is_empty() {
        app.filtered_get(app.cursor).into_iter().collect()
    } else {
        app.selected
            .iter()
            .filter_map(|&i| app.filtered_get(i))
            .collect()
    }
}

#[cfg(test)]
mod tests;
