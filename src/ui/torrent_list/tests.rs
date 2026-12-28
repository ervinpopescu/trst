use super::*;
use crate::config::ThemeConfig;
use crate::protocol::Torrent;
use crate::test_support::{assert_buffer_contains, buffer_text, make_app, render_buffer};

#[test]
fn test_style_for_status_produces_fg() {
    let th = ThemeConfig::default();
    // Just verify each status variant returns a style without panicking
    for status in [0i64, 1, 2, 3, 4, 5, 6, 99] {
        let style = style_for_status(status, &th);
        assert!(style.fg.is_some(), "status {status} should have fg color");
    }
}

#[test]
fn test_style_for_status_distinct_colors() {
    let th = ThemeConfig::default();
    let stopped = style_for_status(0, &th);
    let downloading = style_for_status(4, &th);
    let seeding = style_for_status(6, &th);
    // All three should be visually distinct (different fg colors)
    assert_ne!(stopped.fg, downloading.fg);
    assert_ne!(downloading.fg, seeding.fg);
}

#[test]
fn list_shows_status_sort_and_selection_styles() {
    let mut app = make_app();
    let render = |app: &App| render_buffer(120, 30, |f| draw(f, app, f.area()));
    assert_buffer_contains(&render(&app), &["Torrents (0)", "Status", "Name"]);

    app.torrents = vec![
        Torrent {
            id: 1,
            name: "alpha".into(),
            status: 4,
            rate_download: 1024,
            ..Default::default()
        },
        Torrent {
            id: 2,
            name: "beta".into(),
            status: 6,
            upload_ratio: 1.5,
            ..Default::default()
        },
        Torrent {
            id: 3,
            name: "gamma".into(),
            status: 0,
            ..Default::default()
        },
    ];
    app.rebuild_filter();
    app.cursor = 1;
    app.selected.insert(0);
    app.sort_column = SortColumn::Name;
    app.sort_ascending = false;

    let buffer = render(&app);
    assert_buffer_contains(
        &buffer,
        &[
            "Torrents (3)",
            "Name▼",
            "Downloading",
            "alpha",
            "Seeding",
            "beta",
            "Stopped",
            "gamma",
            "1.50",
        ],
    );
    assert_eq!(buffer[(1, 2)].bg, parse_color(&app.theme.selected.bg));
    assert_eq!(buffer[(1, 3)].bg, parse_color(&app.theme.cursor.bg));
    assert_eq!(
        buffer[(1, 4)].fg,
        style_for_status(0, &app.theme).fg.unwrap()
    );
    app.cursor = 0;
    assert_eq!(
        render(&app)[(1, 2)].bg,
        parse_color(&app.theme.selected_cursor.bg)
    );
}

#[test]
fn test_draw_scrolls_viewport_to_keep_cursor_visible() {
    let mut app = make_app();
    app.torrents = (0..60)
        .map(|i| Torrent {
            id: i as i64 + 1,
            name: format!("torrent-{i:03}"),
            status: 6,
            ..Default::default()
        })
        .collect();
    app.rebuild_filter();

    // 10 rows total -> 3 for border/header, 7 visible torrent rows.
    let render = |app: &App| render_buffer(100, 10, |f| draw(f, app, f.area()));

    app.cursor = 50;
    let screen = buffer_text(&render(&app));
    assert!(screen.contains("torrent-050"), "cursor row must be visible");
    assert!(
        !screen.contains("torrent-000"),
        "row 0 must be scrolled off screen"
    );
    assert_eq!(app.list_scroll.get(), 44);

    // Scroll back up to row 0.
    app.cursor = 0;
    let screen = buffer_text(&render(&app));
    assert!(screen.contains("torrent-000"), "row 0 must be visible");
    assert!(!screen.contains("torrent-050"));
    assert_eq!(app.list_scroll.get(), 0);

    // Shrinking the list below an existing scroll offset clamps to max_scroll.
    app.torrents.truncate(10);
    app.rebuild_filter();
    app.cursor = 9;
    app.list_scroll.set(50);
    assert_buffer_contains(&render(&app), &["torrent-009"]);
    assert_eq!(app.list_scroll.get(), 3);
}
