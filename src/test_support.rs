use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};

use serde_json::Value;

pub fn app_with_url(url: &str) -> crate::app::App {
    use crate::{app::App, client::TransmissionClient, config::Config};
    App::new(TransmissionClient::new(url, None, None), Config::default())
}

pub fn make_app() -> crate::app::App {
    app_with_url("http://dummy.invalid:9091/transmission/rpc")
}

pub fn make_key(
    code: crossterm::event::KeyCode,
    modifiers: crossterm::event::KeyModifiers,
) -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(code, modifiers)
}

pub fn app_for_server(server: &ScriptedServer) -> crate::app::App {
    use crate::{app::App, client::TransmissionClient, config::Config};
    App::new(
        TransmissionClient::new(&server.url, None, Some(2)),
        Config::default(),
    )
}

pub fn render_buffer(
    width: u16,
    height: u16,
    draw: impl FnOnce(&mut ratatui::Frame),
) -> ratatui::buffer::Buffer {
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal.draw(draw).expect("render test frame");
    terminal.backend().buffer().clone()
}

pub fn buffer_text(buffer: &ratatui::buffer::Buffer) -> String {
    let mut text = String::new();
    for row in buffer.content().chunks(usize::from(buffer.area.width)) {
        text.extend(row.iter().map(|cell| cell.symbol()));
        text.push('\n');
    }
    text
}

pub fn assert_buffer_contains(buffer: &ratatui::buffer::Buffer, expected: &[&str]) {
    let text = buffer_text(buffer);
    for fragment in expected {
        assert!(text.contains(fragment), "missing {fragment:?} in:\n{text}");
    }
}

pub struct Response {
    status: u16,
    reason: &'static str,
    headers: Vec<(String, String)>,
    body: String,
}

impl Response {
    pub fn json(body: Value) -> Self {
        Self {
            status: 200,
            reason: "OK",
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.to_string(),
        }
    }

    pub fn status(status: u16, reason: &'static str) -> Self {
        Self {
            status,
            reason,
            headers: Vec::new(),
            body: String::new(),
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn body(mut self, body: &str) -> Self {
        self.body = body.into();
        self
    }
}

#[derive(Debug)]
pub struct Request {
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

impl Request {
    pub fn method(&self) -> &str {
        self.body["method"].as_str().expect("request method")
    }

    pub fn arguments(&self) -> &Value {
        &self.body["arguments"]
    }
}

pub struct ScriptedServer {
    pub url: String,
    requests: Receiver<Request>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ScriptedServer {
    pub fn start(responses: Vec<Response>) -> Self {
        let count = responses.len();
        let mut responses = responses.into_iter();
        Self::start_with(count, move |_| responses.next().expect("scripted response"))
    }

    /// Answers up to `count` requests with the response that `respond` builds for each one.
    pub fn start_with(
        count: usize,
        mut respond: impl FnMut(&Request) -> Response + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind scripted server");
        let address = listener.local_addr().expect("scripted server address");
        listener
            .set_nonblocking(true)
            .expect("configure scripted server");
        let (tx, requests) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            for _ in 0..count {
                let stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            if thread_stop.load(Ordering::Relaxed) {
                                return;
                            }
                            thread::sleep(std::time::Duration::from_millis(2));
                        }
                        Err(error) => panic!("accept scripted request: {error}"),
                    }
                };
                stream
                    .set_nonblocking(false)
                    .expect("configure scripted request stream");
                let request = read_request(stream.try_clone().expect("clone request stream"));
                let response = respond(&request);
                if tx.send(request).is_err() {
                    return;
                }
                write_response(stream, response);
            }
        });
        Self {
            url: format!("http://{address}/transmission/rpc"),
            requests,
            stop,
            thread: Some(thread),
        }
    }

    pub fn request(&self) -> Request {
        self.requests
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("scripted request was not received")
    }

    /// Returns the requests received so far without waiting for more.
    pub fn received(&self) -> Vec<Request> {
        self.requests.try_iter().collect()
    }
}

impl Drop for ScriptedServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read_request(stream: TcpStream) -> Request {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).expect("request line");
    assert!(request_line.starts_with("POST "), "{request_line:?}");

    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).expect("request header");
        if line == "\r\n" || line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').expect("valid request header");
        headers.insert(name.to_ascii_lowercase(), value.trim().to_string());
    }

    let length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("request body");
    Request {
        headers,
        body: serde_json::from_slice(&body).expect("JSON request body"),
    }
}

fn write_response(mut stream: TcpStream, response: Response) {
    write!(
        stream,
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        response.status,
        response.reason,
        response.body.len()
    )
    .expect("response status");
    for (name, value) in response.headers {
        write!(stream, "{name}: {value}\r\n").expect("response header");
    }
    write!(stream, "\r\n{}", response.body).expect("response body");
}

pub fn success(arguments: Value) -> Response {
    Response::json(serde_json::json!({
        "result": "success",
        "arguments": arguments,
    }))
}

pub const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// Daemon that restarted as session `sid-2`: numeric ID 7 was torrent A and is
/// now torrent B, and A has ID 9. Mutations succeed; requests stay recorded.
pub fn restarted_daemon(dir_a: &str, dir_b: &str) -> ScriptedServer {
    let row = |id: i64, hash: &str, name: &str, dir: &str| {
        serde_json::json!({
            "id": id, "hashString": hash, "name": name, "downloadDir": dir,
            "files": [{"name": "data.bin", "length": 1}],
            "fileStats": [{"wanted": true, "priority": 0}]
        })
    };
    let a = row(9, HASH_A, "alpha", dir_a);
    let b = row(7, HASH_B, "beta", dir_b);
    ScriptedServer::start_with(32, move |request| {
        if request
            .headers
            .get("x-transmission-session-id")
            .map(String::as_str)
            != Some("sid-2")
        {
            return Response::status(409, "Conflict").header("X-Transmission-Session-Id", "sid-2");
        }
        if request.method() != "torrent-get" {
            return success(serde_json::json!({}));
        }
        let ids = &request.arguments()["ids"];
        let torrents: Vec<_> = [&a, &b]
            .into_iter()
            .filter(|t| {
                ids.as_array()
                    .is_none_or(|ids| ids.contains(&t["id"]) || ids.contains(&t["hashString"]))
            })
            .collect();
        success(serde_json::json!({ "torrents": torrents }))
    })
}

/// Replaces the `dirs` crate in unit tests: each test thread has its own empty user profile.
pub mod dirs {
    use std::path::PathBuf;

    thread_local! {
        static PROFILE: tempfile::TempDir = tempfile::tempdir().expect("temporary user profile");
    }

    pub fn config_dir() -> Option<PathBuf> {
        Some(PROFILE.with(|dir| dir.path().join("config")))
    }

    #[cfg(feature = "rsync")]
    pub fn config_local_dir() -> Option<PathBuf> {
        config_dir()
    }

    #[cfg(feature = "rsync")]
    pub fn data_local_dir() -> Option<PathBuf> {
        Some(PROFILE.with(|dir| dir.path().join("data")))
    }
}

/// Replaces the `keyring` crate in unit tests: entries stay in the memory of this process.
pub mod keyring {
    pub use ::keyring::Error;
    #[cfg(target_os = "linux")]
    pub use ::keyring::{keyutils_persistent, set_default_credential_builder};
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};

    static ENTRIES: LazyLock<Mutex<HashMap<(String, String), String>>> =
        LazyLock::new(Mutex::default);

    pub struct Entry((String, String));

    impl Entry {
        pub fn new(service: &str, user: &str) -> Result<Self, Error> {
            Ok(Self((service.into(), user.into())))
        }

        pub fn set_password(&self, password: &str) -> Result<(), Error> {
            let mut entries = ENTRIES.lock().unwrap();
            entries.insert(self.0.clone(), password.into());
            Ok(())
        }

        pub fn get_password(&self) -> Result<String, Error> {
            let entries = ENTRIES.lock().unwrap();
            entries.get(&self.0).cloned().ok_or(Error::NoEntry)
        }

        pub fn delete_credential(&self) -> Result<(), Error> {
            let mut entries = ENTRIES.lock().unwrap();
            entries.remove(&self.0).map(|_| ()).ok_or(Error::NoEntry)
        }
    }
}
