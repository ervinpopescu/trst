//! Loopback mock Transmission RPC server and scale benchmark.
//!
//! Run in release mode:
//!   cargo run --release --example bench_scale -- [100|5000|50000] [delay_ms]
//!
//! Never connects to a real Transmission daemon.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::{Value, json};

use trst::app::{App, AppFilter, AppRefresh, SortColumn};
use trst::client::TransmissionClient;
use trst::config::Config;
use trst::protocol::{RpcEnvelope, TORRENT_LIST_FIELDS, Torrent, TorrentsArgs};
use trst::ui;

struct MockState {
    count: usize,
    delay_ms: u64,
    requests: AtomicUsize,
    delta_requests: AtomicUsize,
    resp_bytes: AtomicU64,
    req_bytes: AtomicU64,
    tick: AtomicUsize,
    stop: AtomicBool,
}

fn torrent_json(i: usize, tick: usize, fields: &[String], table: bool) -> Value {
    let status = match i % 100 {
        0..=1 => 4, // Downloading
        2 => 2,     // Verifying
        3..=9 => 0, // Stopped
        _ => 6,     // Seeding
    };
    let active = status == 4 || status == 2;
    let total_size = 100_000_000_i64 + (i as i64 * 1_048_576);
    let percent_done = if status == 6 {
        1.0
    } else if active {
        ((i + tick) % 100) as f64 / 100.0
    } else {
        0.5
    };
    let rate_down = if status == 4 {
        1_200_000 + ((i + tick) % 500) as i64 * 100
    } else {
        0
    };
    let rate_up = if status == 6 && i.is_multiple_of(50) {
        250_000 + ((i + tick) % 200) as i64 * 50
    } else {
        0
    };
    let ratio = 1.0 + (i % 50) as f64 * 0.1;
    let eta = if status == 4 { 3600 } else { -1 };
    let peers_conn = if active { 12 } else { 0 };
    let peers_send = if status == 4 { 8 } else { 0 };
    let peers_get = if status == 6 && i.is_multiple_of(50) {
        2
    } else {
        0
    };
    let name = format!("Linux-Distro-Release-2026-x86_64-DVD-Image-{i:05}.iso");
    let hash = format!("{i:040x}");
    let dir = format!("/mnt/storage/torrents/bucket-{:02}", i % 20);
    let labels = if i.is_multiple_of(4) {
        json!(["linux", "iso"])
    } else {
        json!([])
    };
    let tracker_stats = json!([
        {
            "announce": "https://tracker-a.example.invalid/announce",
            "host": "tracker-a.example.invalid",
            "seederCount": 120,
            "leecherCount": 14,
            "lastAnnounceResult": "Success",
            "lastAnnounceTime": 1_760_000_000
        },
        {
            "announce": "https://tracker-b.example.invalid/announce",
            "host": "tracker-b.example.invalid",
            "seederCount": 95,
            "leecherCount": 9,
            "lastAnnounceResult": "Success",
            "lastAnnounceTime": 1_760_000_010
        }
    ]);

    let field_val = |f: &str| -> Value {
        match f {
            "id" => json!(i as i64 + 1),
            "name" => json!(name),
            "status" => json!(status),
            "totalSize" => json!(total_size),
            "percentDone" => json!(percent_done),
            "rateDownload" => json!(rate_down),
            "rateUpload" => json!(rate_up),
            "uploadRatio" => json!(ratio),
            "eta" => json!(eta),
            "peersConnected" => json!(peers_conn),
            "peersSendingToUs" => json!(peers_send),
            "peersGettingFromUs" => json!(peers_get),
            "hashString" => json!(hash),
            "downloadDir" => json!(dir),
            "addedDate" => json!(1_750_000_000_i64 + i as i64),
            "doneDate" => json!(1_750_001_000_i64 + i as i64),
            "error" => json!(0),
            "errorString" => json!(""),
            "sizeWhenDone" => json!(total_size),
            "leftUntilDone" => json!(if status == 6 { 0 } else { total_size / 2 }),
            "queuePosition" => json!(i as i64),
            "isFinished" => json!(status == 6),
            "sequential_download" => json!(false),
            "trackerStats" => tracker_stats.clone(),
            "labels" => labels.clone(),
            _ => Value::Null,
        }
    };

    if table {
        Value::Array(fields.iter().map(|f| field_val(f)).collect())
    } else {
        let mut map = serde_json::Map::with_capacity(fields.len());
        for f in fields {
            map.insert(f.clone(), field_val(f));
        }
        Value::Object(map)
    }
}

fn build_torrent_get_response(state: &MockState, args: &Value) -> String {
    let fields: Vec<String> = args
        .get("fields")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let table = args
        .get("format")
        .and_then(Value::as_str)
        .is_some_and(|s| s == "table");
    let recently_active = args
        .get("ids")
        .and_then(Value::as_str)
        .is_some_and(|s| s == "recently-active");
    if recently_active {
        state.delta_requests.fetch_add(1, Ordering::Relaxed);
    }
    let tick = state.tick.load(Ordering::Relaxed);

    let mut out = String::with_capacity(if recently_active { 16_384 } else { 4_000_000 });
    out.push_str(r#"{"result":"success","arguments":{"torrents":["#);
    let mut first = true;
    if table {
        let header = serde_json::to_string(&fields).unwrap();
        out.push_str(&header);
        first = false;
    }

    for i in 0..state.count {
        if recently_active {
            // Realistic change rate: ~4% active/changed (downloading, verifying, active seeders).
            let status = i % 100;
            let changed = status <= 2 || i % 50 == 0 || (i == (tick * 7) % state.count);
            if !changed {
                continue;
            }
        }
        if !first {
            out.push(',');
        }
        first = false;
        let v = torrent_json(i, tick, &fields, table);
        out.push_str(&v.to_string());
    }

    out.push(']');
    if recently_active {
        out.push_str(r#","removed":[]"#);
    }
    out.push_str("}}");
    out
}

fn spawn_mock_server(state: Arc<MockState>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    listener.set_nonblocking(true).expect("nonblocking");
    let addr = listener.local_addr().expect("local addr");
    let url = format!("http://{addr}/transmission/rpc");

    let handle = thread::spawn(move || {
        while !state.stop.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(2));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));

            let mut buf = Vec::with_capacity(4096);
            let mut tmp = [0u8; 4096];
            let header_end = loop {
                match stream.read(&mut tmp) {
                    Ok(0) => return,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    }
                    Err(_) => break 0,
                }
            };
            if header_end == 0 {
                continue;
            }
            let headers = String::from_utf8_lossy(&buf[..header_end]);
            let content_len: usize = headers
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse().ok())?
                })
                .unwrap_or(0);
            while buf.len() < header_end + content_len {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            let body_bytes = &buf[header_end..buf.len().min(header_end + content_len)];
            state.requests.fetch_add(1, Ordering::Relaxed);
            state
                .req_bytes
                .fetch_add(body_bytes.len() as u64, Ordering::Relaxed);

            if state.delay_ms > 0 {
                thread::sleep(Duration::from_millis(state.delay_ms));
            }

            let req: Value = serde_json::from_slice(body_bytes).unwrap_or(Value::Null);
            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
            let args = req.get("arguments").cloned().unwrap_or(Value::Null);

            let resp_body = match method {
                "torrent-get" => build_torrent_get_response(&state, &args),
                "session-stats" => json!({
                    "result": "success",
                    "arguments": {
                        "activeTorrentCount": state.count / 50,
                        "pausedTorrentCount": state.count / 10,
                        "torrentCount": state.count,
                        "downloadSpeed": 2_400_000,
                        "uploadSpeed": 500_000
                    }
                })
                .to_string(),
                "free-space" => json!({
                    "result": "success",
                    "arguments": {
                        "size-bytes": 5_000_000_000_000_i64,
                        "path": "/mnt/storage"
                    }
                })
                .to_string(),
                _ => json!({"result": "success", "arguments": {}}).to_string(),
            };

            state
                .resp_bytes
                .fetch_add(resp_body.len() as u64, Ordering::Relaxed);
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                resp_body.len()
            );
            let _ = stream.write_all(http.as_bytes());
            let _ = stream.write_all(resp_body.as_bytes());
        }
    });

    (url, handle)
}

fn rss_bytes() -> u64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: getrusage writes a valid rusage struct on success.
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if rc == 0 {
        #[cfg(target_os = "macos")]
        {
            unsafe { usage.assume_init() }.ru_maxrss as u64
        }
        #[cfg(not(target_os = "macos"))]
        {
            unsafe { usage.assume_init() }.ru_maxrss as u64 * 1024
        }
    } else {
        0
    }
}

fn median_ms(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

fn run_bench(count: usize, delay_ms: u64) {
    let state = Arc::new(MockState {
        count,
        delay_ms,
        requests: AtomicUsize::new(0),
        delta_requests: AtomicUsize::new(0),
        resp_bytes: AtomicU64::new(0),
        req_bytes: AtomicU64::new(0),
        tick: AtomicUsize::new(0),
        stop: AtomicBool::new(false),
    });

    let (url, handle) = spawn_mock_server(Arc::clone(&state));
    let client = TransmissionClient::new(&url, None, Some(30));

    let fields: Vec<String> = TORRENT_LIST_FIELDS.iter().map(|s| s.to_string()).collect();
    let full_json = build_torrent_get_response(&state, &json!({ "fields": fields }));
    let full_bytes = full_json.len();

    let mut parse_ms = Vec::new();
    let mut parsed_torrents: Vec<Torrent> = Vec::new();
    for _ in 0..3 {
        let t0 = Instant::now();
        let env: RpcEnvelope<TorrentsArgs> =
            serde_json::from_str(&full_json).expect("parse rpc envelope");
        parse_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        parsed_torrents = env.arguments.torrents;
    }

    let reqs_before = state.requests.load(Ordering::Relaxed);
    let bytes_before = state.resp_bytes.load(Ordering::Relaxed);
    let t0 = Instant::now();
    let client_res = client.get_torrents(TORRENT_LIST_FIELDS);
    let client_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let client_reqs = state.requests.load(Ordering::Relaxed) - reqs_before;
    let client_bytes = state.resp_bytes.load(Ordering::Relaxed) - bytes_before;

    let delta_reqs_before = state.requests.load(Ordering::Relaxed);
    let delta_bytes_before = state.resp_bytes.load(Ordering::Relaxed);
    let t0 = Instant::now();
    let (delta_ok, delta_err, delta_count) =
        match client.get_torrents_delta_with_epoch(TORRENT_LIST_FIELDS) {
            Ok((d, _)) => (true, None, d.torrents.len()),
            Err(e) => (false, Some(e), 0),
        };
    let delta_rpc_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let delta_reqs = state.requests.load(Ordering::Relaxed) - delta_reqs_before;
    let delta_bytes = state.resp_bytes.load(Ordering::Relaxed) - delta_bytes_before;

    let mut app = App::try_new(client, Config::default()).expect("default config");
    app.torrents = parsed_torrents;
    app.rebuild_filter();

    let mut sort_ms = Vec::new();
    for _ in 0..3 {
        app.sort_column = SortColumn::Name;
        let mut list = std::mem::take(&mut app.torrents);
        let t0 = Instant::now();
        app.sort_torrents(&mut list);
        sort_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        app.torrents = list;
    }

    let mut filter_ms = Vec::new();
    for q in ["0042", "status:seeding", "label:linux"] {
        app.filter_input = q.to_string();
        let t0 = Instant::now();
        app.rebuild_filter();
        filter_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    app.filter_input.clear();
    app.rebuild_filter();

    let backend = TestBackend::new(120, 40);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut draw_ms = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        terminal.draw(|f| ui::draw(f, &app)).expect("draw frame");
        draw_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    // Measure combined delta refresh + apply + O(N) selection restore + redraw.
    app.refresh_torrents();
    let full_refresh_err = app.last_error.clone();
    let prev_percent_id1 = app
        .torrents
        .iter()
        .find(|t| t.id == 1)
        .map(|t| t.percent_done);
    app.selected = (0..app.torrents.len()).collect();
    app.dirty = false;
    state.tick.fetch_add(1, Ordering::Relaxed);
    let delta_served_before = state.delta_requests.load(Ordering::Relaxed);
    let combined_t0 = Instant::now();
    app.trigger_refresh();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !app.dirty && Instant::now() < deadline {
        app.drain_results();
        if !app.dirty {
            thread::yield_now();
        }
    }
    let delta_timed_out = !app.dirty;
    let delta_apply_err = app.last_error.clone();
    let delta_served = state.delta_requests.load(Ordering::Relaxed) - delta_served_before;
    let new_percent_id1 = app
        .torrents
        .iter()
        .find(|t| t.id == 1)
        .map(|t| t.percent_done);
    let delta_applied = prev_percent_id1.is_some()
        && new_percent_id1.is_some()
        && new_percent_id1 != prev_percent_id1;
    terminal
        .draw(|f| ui::draw(f, &app))
        .expect("draw after delta");
    let delta_apply_draw_ms = combined_t0.elapsed().as_secs_f64() * 1000.0;
    let preserved_selected = app.selected.len();
    app.selected.clear();

    println!(
        "AFTER count={count} delay_ms={delay_ms} full_json_mb={:.2} parse_1pass_ms={:.2} client_ok={} client_ms={:.2} client_reqs={client_reqs} client_bytes={client_bytes} delta_ok={delta_ok} delta_count={delta_count} delta_rpc_ms={delta_rpc_ms:.2} delta_apply_draw_ms={delta_apply_draw_ms:.2} delta_applied={delta_applied} preserved_selected={preserved_selected} delta_reqs={delta_reqs} delta_bytes={delta_bytes} sort_name_ms={:.2} filter_ms={:.2} draw_ms={:.2} rss_mb={:.1}",
        full_bytes as f64 / (1024.0 * 1024.0),
        median_ms(parse_ms),
        client_res.is_ok(),
        client_ms,
        median_ms(sort_ms),
        median_ms(filter_ms),
        median_ms(draw_ms),
        rss_bytes() as f64 / (1024.0 * 1024.0),
    );
    let mut failed = false;
    if let Err(e) = &client_res {
        eprintln!("  client_err={e}");
        failed = true;
    }
    if let Some(e) = &delta_err {
        eprintln!("  delta_rpc_err={e}");
        failed = true;
    }
    if let Some(e) = &full_refresh_err {
        eprintln!("  full_refresh_err={e}");
        failed = true;
    }
    if delta_timed_out
        || delta_apply_err.is_some()
        || delta_served == 0
        || !delta_applied
        || preserved_selected != count
    {
        eprintln!(
            "  delta_check_failed: timed_out={delta_timed_out} err={delta_apply_err:?} served={delta_served} applied={delta_applied} preserved_selected={preserved_selected}/{count}"
        );
        failed = true;
    }

    if state.count <= 5000 && !failed {
        state.tick.fetch_add(1, Ordering::Relaxed);
        let reqs_before = state.requests.load(Ordering::Relaxed);
        let bytes_before = state.resp_bytes.load(Ordering::Relaxed);
        let t0 = Instant::now();
        app.refresh_torrents();
        let refresh_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let refresh_reqs = state.requests.load(Ordering::Relaxed) - reqs_before;
        let refresh_bytes = state.resp_bytes.load(Ordering::Relaxed) - bytes_before;
        println!(
            "  refresh_torrents: ms={refresh_ms:.2} reqs={refresh_reqs} resp_bytes={refresh_bytes} err={:?}",
            app.last_error
        );
    }

    state.stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    if failed {
        std::process::exit(1);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let count: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let delay_ms: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    if count > 0 {
        run_bench(count, delay_ms);
    } else {
        for &c in &[100, 5000, 50_000] {
            run_bench(c, delay_ms);
        }
    }
}
