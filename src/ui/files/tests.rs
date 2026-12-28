use super::*;
use crate::protocol::{FileStats, Torrent, TorrentFile};
use crate::test_support::{assert_buffer_contains, buffer_text, make_app, render_buffer};

#[test]
fn file_rows_show_priorities_progress_names_and_selection() {
    let mut app = make_app();
    let render = |app: &App| render_buffer(120, 30, |f| draw(f, app, f.area()));
    assert!(buffer_text(&render(&app)).trim().is_empty());

    let cases = [
        ("archive/high.bin", 1024, 512, true, 1),
        ("archive/normal.bin", 2048, 2048, true, 0),
        ("archive/low.bin", 512, 0, true, -1),
        ("archive/skip.bin", 256, 0, false, 0),
        ("other/empty.bin", 0, 0, true, 0),
    ];
    app.detail_torrent = Some(Torrent {
        name: "archive".into(),
        sequential_download: true,
        files: cases
            .iter()
            .map(|&(name, length, bytes_completed, _, _)| TorrentFile {
                name: name.into(),
                length,
                bytes_completed,
            })
            .collect(),
        file_stats: cases
            .iter()
            .map(|&(_, _, bytes_completed, wanted, priority)| FileStats {
                bytes_completed,
                wanted,
                priority,
            })
            .collect(),
        ..Default::default()
    });
    app.file_cursor = 1;
    app.file_selected.insert(0);

    let buffer = render(&app);
    assert_buffer_contains(
        &buffer,
        &[
            "[seq]",
            "high.bin",
            "normal.bin",
            "low.bin",
            "skip.bin",
            "other/empty.bin",
        ],
    );
    let text = buffer_text(&buffer);
    assert!(!text.contains("archive/high.bin"));
    for (line, (label, progress)) in text.lines().skip(2).zip([
        ("high", "50.0%"),
        ("normal", "100.0%"),
        ("low", "0.0%"),
        ("skip", "0.0%"),
        ("normal", "100.0%"),
    ]) {
        assert!(line.starts_with(&format!("│{label}")), "{line}");
        assert!(line.contains(progress), "{line}");
    }
    assert_eq!(buffer[(1, 2)].bg, parse_color(&app.theme.selected.bg));
    assert_eq!(buffer[(1, 3)].bg, parse_color(&app.theme.cursor.bg));

    app.file_cursor = 0;
    app.detail_torrent.as_mut().unwrap().sequential_download = false;
    let buffer = render(&app);
    assert_buffer_contains(&buffer, &["[no-seq]"]);
    assert_eq!(
        buffer[(1, 2)].bg,
        parse_color(&app.theme.selected_cursor.bg)
    );
}
