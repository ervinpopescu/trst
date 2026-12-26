mod details;
mod files;
mod help;
#[cfg(feature = "rsync")]
mod rsync_panel;
mod torrent_list;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::app::*;
use crate::config::parse_color;
use crate::protocol::Torrent;
use crate::util;

pub fn draw(f: &mut Frame, app: &App) {
    let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(f.area());

    if app.help.is_some() {
        help::draw(f, app, chunks[0]);
    } else {
        match app.view {
            View::TorrentList => torrent_list::draw(f, app, chunks[0]),
            View::Files => files::draw(f, app, chunks[0]),
            View::Details => details::draw(f, app, chunks[0]),
            #[cfg(feature = "rsync")]
            View::Rsync => rsync_panel::draw(f, app, chunks[0]),
        }
    }

    draw_status_bar(f, app, chunks[1]);

    if app.label_editing {
        draw_input(
            f,
            "Labels (comma-separated):",
            &app.label_input,
            f.area(),
            None,
        );
    }

    match &app.modal {
        Some(Modal::Confirm { kind, .. }) => draw_confirm(f, app, *kind, f.area()),
        Some(Modal::AddUrl(s)) => {
            let suggestions = if s.starts_with('/') || s.starts_with("./") || s.starts_with("~/") {
                Some(util::get_torrent_file_suggestions(s))
            } else {
                None
            };
            draw_input(
                f,
                "Add torrent (magnet/URL/file):",
                s,
                f.area(),
                suggestions,
            )
        }
        Some(Modal::AddLocation { location, .. }) => {
            let suggestions = location_suggestions(location, app);
            draw_input(
                f,
                "Download location:",
                location,
                f.area(),
                Some(suggestions),
            )
        }
        Some(Modal::ChangeLocation { location, .. }) => {
            let suggestions = location_suggestions(location, app);
            draw_input(
                f,
                "Change location to:",
                location,
                f.area(),
                Some(suggestions),
            )
        }
        Some(Modal::Filter) => draw_input(f, "Filter:", &app.filter_input, f.area(), None),
        Some(Modal::Auth {
            username,
            password,
            focused,
        }) => draw_auth_modal(f, username, password, *focused, f.area()),
        None => {}
    }
}

fn draw_status_bar(f: &mut Frame, app: &App, area: Rect) {
    let th = &app.theme;
    let bar_bg = parse_color(&th.status_bar_bg);
    let bar_fg = parse_color(&th.status_bar_fg);
    let bar_style = Style::default().bg(bar_bg).fg(bar_fg);

    let mut left_parts: Vec<Span> = vec![];

    if let Some(stats) = &app.stats {
        left_parts.push(Span::styled(
            format!(" {} torrents", stats.torrent_count),
            Style::default().fg(bar_fg),
        ));
        left_parts.push(Span::raw("  "));
        left_parts.push(Span::styled(
            format!("↓ {}", util::human_speed(stats.download_speed)),
            Style::default().fg(parse_color(&th.speed_down)),
        ));
        left_parts.push(Span::raw("  "));
        left_parts.push(Span::styled(
            format!("↑ {}", util::human_speed(stats.upload_speed)),
            Style::default().fg(parse_color(&th.speed_up)),
        ));
    }

    if let Some(err) = &app.last_error {
        left_parts.push(Span::raw("  "));
        left_parts.push(Span::styled(
            format!("err: {err}"),
            Style::default().fg(parse_color(&th.error)),
        ));
    }

    let right = if let Some(free) = &app.free {
        format!("free: {} ", util::human_bytes(free.size_bytes))
    } else {
        String::new()
    };

    let sort_info = format!(
        " sort: {}{}",
        app.sort_column.label(),
        if app.sort_ascending { "↑" } else { "↓" }
    );
    left_parts.push(Span::styled(sort_info, Style::default().fg(bar_fg)));

    let left = Line::from(left_parts);
    let right = Line::from(Span::styled(right, Style::default().fg(bar_fg)));

    let halves =
        Layout::horizontal([Constraint::Percentage(70), Constraint::Percentage(30)]).split(area);

    f.render_widget(Paragraph::new(left).style(bar_style), halves[0]);
    f.render_widget(
        Paragraph::new(right)
            .style(bar_style)
            .alignment(ratatui::layout::Alignment::Right),
        halves[1],
    );
}

fn draw_confirm(f: &mut Frame, app: &App, confirm: Confirm, area: Rect) {
    let msg = match confirm {
        Confirm::Remove => "Remove torrent? (y/N)".to_string(),
        Confirm::DeleteFiles => "Remove torrent AND delete files? (y/N)".to_string(),
        Confirm::DeleteFileFromDisk => {
            let name = app.detail_torrent.as_ref().map_or("", |t| t.name.as_str());
            format!(
                "Delete selected file(s) of \"{}\" from disk? (y/N)",
                truncate_input(name, 30)
            )
        }
    };
    draw_centered_popup(f, &msg, area);
}

pub(crate) fn truncate_input(input: &str, max_len: usize) -> String {
    let char_count = input.chars().count();
    if char_count > max_len {
        if max_len > 3 {
            let take = max_len - 3;
            let tail: String = input.chars().skip(char_count - take).collect();
            format!("...{tail}")
        } else {
            input.chars().take(max_len).collect()
        }
    } else {
        input.to_string()
    }
}

fn draw_input(
    f: &mut Frame,
    label: &str,
    input: &str,
    area: Rect,
    completions: Option<Vec<String>>,
) {
    let max_input_len = area.width.saturating_sub(label.width() as u16 + 10) as usize;

    let display_input = truncate_input(input, max_input_len);

    let text = format!("{label} {display_input}█");

    let width = (text.width() as u16 + 4).min(area.width);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + area.height / 2;
    let popup = Rect::new(x, y, width, 3);

    f.render_widget(Clear, popup);
    f.render_widget(
        Paragraph::new(text)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .style(Style::default().fg(Color::Yellow)),
            )
            .alignment(ratatui::layout::Alignment::Center),
        popup,
    );

    if let Some(mut comps) = completions
        && !comps.is_empty()
    {
        // Cap the number of completions shown
        comps.truncate(10);
        let lines: Vec<Line> = comps.into_iter().map(Line::from).collect();

        // Calculate width based on the longest completion string
        let max_comp_len = lines.iter().map(|l| l.width()).max().unwrap_or(0);
        let comp_width = (max_comp_len as u16 + 4).min(area.width);
        let comp_height = lines.len() as u16 + 2; // +2 for borders

        // Center the dropdown below the input box
        let comp_x = area.x + (area.width.saturating_sub(comp_width)) / 2;
        let comp_popup = Rect::new(comp_x, y + 3, comp_width, comp_height);

        f.render_widget(Clear, comp_popup);
        f.render_widget(
            Paragraph::new(lines)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .style(Style::default().fg(Color::DarkGray)),
                )
                .alignment(ratatui::layout::Alignment::Left),
            comp_popup,
        );
    }
}

fn draw_auth_modal(f: &mut Frame, username: &str, password: &str, focused: AuthField, area: Rect) {
    let masked: String = "•".repeat(password.chars().count());
    let user_cursor = if focused == AuthField::Username {
        "█"
    } else {
        " "
    };
    let pass_cursor = if focused == AuthField::Password {
        "█"
    } else {
        " "
    };
    let user_line = format!(" Username: {username}{user_cursor}");
    let pass_line = format!(" Password: {masked}{pass_cursor}");

    let width = (user_line.width().max(pass_line.width()) as u16 + 4)
        .max(44)
        .min(area.width);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let height = 4.min(area.height);
    let y = area.y + area.height.saturating_sub(height) / 2;
    let popup = Rect::new(x, y, width, height);

    f.render_widget(Clear, popup);
    f.render_widget(
        Paragraph::new(vec![
            Line::from(Span::raw(user_line)),
            Line::from(Span::raw(pass_line)),
        ])
        .block(
            Block::default()
                .title("Authentication required")
                .borders(Borders::ALL)
                .style(Style::default().fg(Color::Yellow)),
        )
        .alignment(ratatui::layout::Alignment::Left),
        popup,
    );
}

#[cfg(test)]
mod tests;

/// Returns location suggestions for the modal dropdown.
///
/// Priority order for **localhost** (no SSH host):
/// 1. Local filesystem via `get_path_suggestions`
/// 2. Download directories already known from existing torrents
///
/// Priority order for **remote hosts**:
/// 1. SSH-populated directory cache (accurate remote dirs, filled on Tab press)
/// 2. Download directories already known from existing torrents
/// 3. Local filesystem — fallback before the first Tab press populates the cache
fn location_suggestions(input: &str, app: &App) -> Vec<String> {
    // For localhost the remote host is None and SSH is never used, so local
    // filesystem suggestions are always the most relevant source.
    if app.ssh_host().is_none() {
        let parent = util::location_parent_dir(input);
        let fs_suggestions: Vec<String> = util::get_path_suggestions(input)
            .into_iter()
            .map(|name| format!("{}{}", parent, name))
            .collect();
        if !fs_suggestions.is_empty() {
            return fs_suggestions;
        }
        return util::get_remote_dir_suggestions(input, &remote_download_dirs(&app.torrents));
    }

    if let Some((cached_dir, listing)) = &app.location_dir_cache {
        let input_parent = util::location_parent_dir(input);
        if *cached_dir == input_parent {
            let suggestions = util::get_remote_dir_suggestions(input, listing);
            if !suggestions.is_empty() || listing.iter().any(|d| d.starts_with(input)) {
                return suggestions;
            }
            // SSH was attempted for this directory (cache is present). Don't fall through
            // to the local filesystem — those paths belong to this machine, not the
            // remote host. Known torrent download dirs are still valid: the daemon
            // reported them, so they exist on the remote side.
            return util::get_remote_dir_suggestions(input, &remote_download_dirs(&app.torrents));
        }
    }
    let known = remote_download_dirs(&app.torrents);
    let torrent_suggestions = util::get_remote_dir_suggestions(input, &known);
    if !torrent_suggestions.is_empty() {
        return torrent_suggestions;
    }
    // Local filesystem: prefix bare names with the parent directory so the
    // dropdown shows full paths, consistent with every other branch.
    let parent = util::location_parent_dir(input);
    util::get_path_suggestions(input)
        .into_iter()
        .map(|name| format!("{}{}", parent, name))
        .collect()
}

/// Collects the unique, sorted download directories known to the remote daemon.
fn remote_download_dirs(torrents: &[Torrent]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut dirs: Vec<String> = torrents
        .iter()
        .filter(|t| !t.download_dir.is_empty())
        .filter(|t| seen.insert(t.download_dir.clone()))
        .map(|t| t.download_dir.clone())
        .collect();
    dirs.sort();
    dirs
}

fn draw_centered_popup(f: &mut Frame, text: &str, area: Rect) {
    let width = (text.width() as u16 + 4).min(area.width);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + area.height / 2;
    let popup = Rect::new(x, y, width, 3);

    f.render_widget(Clear, popup);
    f.render_widget(
        Paragraph::new(text)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .style(Style::default().fg(Color::Yellow)),
            )
            .alignment(ratatui::layout::Alignment::Center),
        popup,
    );
}
