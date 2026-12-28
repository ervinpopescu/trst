use super::*;
use crate::protocol::{Torrent, TrackerStats};
use crate::test_support::{assert_buffer_contains, buffer_text, make_app, render_buffer};

#[test]
fn test_format_timestamp_zero() {
    assert_eq!(format_timestamp(0), "—");
    assert_eq!(format_timestamp(-1), "—");
}

#[test]
fn test_format_timestamp_epoch() {
    // Unix epoch + 1 day = 1970-01-02
    assert_eq!(format_timestamp(86400), "1970-01-02");
    // 2024-01-01 = 1704067200
    assert_eq!(format_timestamp(1704067200), "2024-01-01");
}

#[test]
fn test_days_to_ymd() {
    // day 0 = 1970-01-01
    assert_eq!(days_to_ymd(0), (1970, 1, 1));
    // day 365 = 1971-01-01
    assert_eq!(days_to_ymd(365), (1971, 1, 1));
    // day 19722 = 2023-12-31
    assert_eq!(days_to_ymd(19722), (2023, 12, 31));
    assert_eq!(days_to_ymd(i64::MIN), (-25252734927764585, 6, 7));
    assert_eq!(days_to_ymd(i64::MAX), (25252734927768524, 7, 27));
    assert_eq!(format_timestamp(i64::MAX), "292277026596-12-04");
}

#[test]
fn test_format_trackers_empty() {
    let t = Torrent::default();
    assert_eq!(format_trackers(&t), "—");
}

#[test]
fn test_format_trackers_one() {
    let mut t = Torrent::default();
    t.tracker_stats.push(TrackerStats {
        host: "tracker.example.com".into(),
        seeder_count: 5,
        leecher_count: 3,
        ..Default::default()
    });
    assert_eq!(format_trackers(&t), "tracker.example.com (S:5 L:3)");
}

#[test]
fn details_render_metadata_and_omit_absent_errors() {
    let mut app = make_app();
    let render = |app: &App| render_buffer(100, 40, |f| draw(f, app, f.area()));
    assert!(buffer_text(&render(&app)).trim().is_empty());

    let mut t = Torrent {
        id: 1,
        name: "Some Movie (2024)".into(),
        hash_string: "abc123def456".into(),
        status: 6,
        download_dir: "/downloads".into(),
        total_size: 4 * 1024 * 1024 * 1024,
        downloaded_ever: 4 * 1024 * 1024 * 1024,
        uploaded_ever: 2 * 1024 * 1024 * 1024,
        upload_ratio: 0.5,
        percent_done: 1.0,
        rate_download: 0,
        rate_upload: 512 * 1024,
        eta: -1,
        sequential_download: true,
        peers_connected: 10,
        peers_sending_to_us: 3,
        peers_getting_from_us: 5,
        added_date: 1704067200,
        done_date: 1704153600,
        queue_position: 0,
        comment: "Great movie".into(),
        labels: vec!["movies".into(), "hd".into()],
        error: 1,
        error_string: "connection error".into(),
        ..Default::default()
    };
    t.tracker_stats.push(TrackerStats {
        host: "tracker.example.com".into(),
        seeder_count: 100,
        leecher_count: 20,
        ..Default::default()
    });
    app.detail_torrent = Some(t);

    let buffer = render(&app);
    assert_buffer_contains(
        &buffer,
        &[
            "Some Movie (2024)",
            "abc123def456",
            "2024-01-02",
            "movies, hd",
            "Great movie",
            "connection error",
            "tracker.example.com (S:100 L:20)",
            "yes",
        ],
    );

    app.detail_torrent = Some(Torrent {
        name: "Minimal Torrent".into(),
        ..Default::default()
    });
    let buffer = render(&app);
    assert_buffer_contains(
        &buffer,
        &[
            "Minimal Torrent",
            "Comment        \u{2014}",
            "Labels         \u{2014}",
        ],
    );
    assert!(!buffer_text(&buffer).contains("  Error "));
}

#[test]
fn test_format_trackers_multiple() {
    let mut t = Torrent::default();
    t.tracker_stats.push(TrackerStats {
        host: "a.example.com".into(),
        seeder_count: 1,
        leecher_count: 0,
        ..Default::default()
    });
    t.tracker_stats.push(TrackerStats {
        host: "b.example.com".into(),
        seeder_count: 2,
        leecher_count: 1,
        ..Default::default()
    });
    assert_eq!(
        format_trackers(&t),
        "a.example.com (S:1 L:0), b.example.com (S:2 L:1)"
    );
}

use proptest::prelude::*;

proptest! {
    #[test]
    fn prop_format_timestamp_does_not_panic(ts in any::<i64>()) {
        let result = format_timestamp(ts);
        assert!(!result.is_empty());
        if ts <= 0 {
            assert_eq!(result, "—");
        }
    }

}
