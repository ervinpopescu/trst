use super::*;
use crate::config::ThemeConfig;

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
fn test_draw_empty_list() {
    use crate::app::App;
    use crate::client::TransmissionClient;
    use crate::config::Config;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.rebuild_filter();

    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|f| {
            draw(f, &app, f.area());
        })
        .unwrap();
}

#[test]
fn test_draw_with_torrents_and_cursor() {
    use crate::app::{App, SortColumn};
    use crate::client::TransmissionClient;
    use crate::config::Config;
    use crate::protocol::Torrent;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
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

    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|f| {
            draw(f, &app, f.area());
        })
        .unwrap();
}

#[test]
fn test_draw_selected_and_cursor_combined() {
    use crate::app::App;
    use crate::client::TransmissionClient;
    use crate::config::Config;
    use crate::protocol::Torrent;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
    app.torrents = vec![Torrent {
        id: 1,
        status: 1,
        ..Default::default()
    }];
    app.rebuild_filter();
    app.cursor = 0;
    app.selected.insert(0);

    let backend = TestBackend::new(80, 10);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, f.area())).unwrap();
}

#[test]
fn test_draw_scrolls_viewport_to_keep_cursor_visible() {
    use crate::app::App;
    use crate::client::TransmissionClient;
    use crate::config::Config;
    use crate::protocol::Torrent;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut app = App::new(
        TransmissionClient::new("http://dummy", None, None),
        Config::default(),
    );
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
    let backend = TestBackend::new(100, 10);
    let mut terminal = Terminal::new(backend).unwrap();

    // Scroll down to row 50.
    app.cursor = 50;
    terminal.draw(|f| draw(f, &app, f.area())).unwrap();
    let buf_text = |term: &Terminal<TestBackend>| -> String {
        term.backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    };
    let screen = buf_text(&terminal);
    assert!(screen.contains("torrent-050"), "cursor row must be visible");
    assert!(
        !screen.contains("torrent-000"),
        "row 0 must be scrolled off screen"
    );
    assert_eq!(app.list_scroll.get(), 44);

    // Scroll back up to row 0.
    app.cursor = 0;
    terminal.draw(|f| draw(f, &app, f.area())).unwrap();
    let screen = buf_text(&terminal);
    assert!(screen.contains("torrent-000"), "row 0 must be visible");
    assert!(!screen.contains("torrent-050"));
    assert_eq!(app.list_scroll.get(), 0);

    // Shrinking the list below an existing scroll offset clamps to max_scroll.
    app.torrents.truncate(10);
    app.rebuild_filter();
    app.cursor = 9;
    app.list_scroll.set(50);
    terminal.draw(|f| draw(f, &app, f.area())).unwrap();
    assert_eq!(app.list_scroll.get(), 3);
}
