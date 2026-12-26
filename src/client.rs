use base64::Engine as _;
use serde_json::{Value, json};
use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::protocol::*;
use ureq::unversioned::transport::Connector;

#[derive(Debug, Default)]
struct InterruptedReadConnector;

impl<In: ureq::unversioned::transport::Transport> ureq::unversioned::transport::Connector<In>
    for InterruptedReadConnector
{
    type Out = InterruptedReadTransport<In>;

    fn connect(
        &self,
        _details: &ureq::unversioned::transport::ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        Ok(chained.map(InterruptedReadTransport::new))
    }
}

struct InterruptedReadTransport<T> {
    inner: T,
}

impl<T> fmt::Debug for InterruptedReadTransport<T>
where
    T: ureq::unversioned::transport::Transport,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("InterruptedReadTransport")
            .field(&self.inner)
            .finish()
    }
}

impl<T: ureq::unversioned::transport::Transport> InterruptedReadTransport<T> {
    fn new(inner: T) -> Self {
        Self { inner }
    }

    fn await_input_with_clock<F>(
        &mut self,
        timeout: ureq::unversioned::transport::NextTimeout,
        mut now: F,
    ) -> Result<bool, ureq::Error>
    where
        F: FnMut() -> Instant,
    {
        let Some(budget) = timeout.not_zero() else {
            return self.inner.await_input(timeout);
        };
        let deadline = now() + *budget;

        loop {
            let remaining = deadline.saturating_duration_since(now());
            if remaining.is_zero() {
                return Err(ureq::Error::Timeout(timeout.reason));
            }
            let attempt = ureq::unversioned::transport::NextTimeout {
                after: remaining.into(),
                ..timeout
            };
            match self.inner.await_input(attempt) {
                Err(ureq::Error::Io(error)) if error.kind() == std::io::ErrorKind::Interrupted => {}
                result => return result,
            }
        }
    }
}

impl<T> ureq::unversioned::transport::Transport for InterruptedReadTransport<T>
where
    T: ureq::unversioned::transport::Transport,
{
    fn buffers(&mut self) -> &mut dyn ureq::unversioned::transport::Buffers {
        self.inner.buffers()
    }

    fn transmit_output(
        &mut self,
        amount: usize,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<(), ureq::Error> {
        self.inner.transmit_output(amount, timeout)
    }

    fn await_input(
        &mut self,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<bool, ureq::Error> {
        self.await_input_with_clock(timeout, Instant::now)
    }

    fn is_open(&mut self) -> bool {
        self.inner.is_open()
    }

    fn is_tls(&self) -> bool {
        self.inner.is_tls()
    }
}

/// Upper bound for RPC JSON responses (128 MB) so 50k+ torrent lists do not fail ureq's 10 MB default.
const MAX_RPC_RESPONSE_BYTES: u64 = 128 * 1024 * 1024;

/// HTTP client wrapper for Transmission JSON-RPC protocol over HTTP/HTTPS.
pub struct TransmissionClient {
    agent: ureq::Agent,
    pub url: String,
    auth_header: Mutex<Option<String>>,
    session_id: Mutex<Option<String>>,
    session_epoch: AtomicU64,
}

impl TransmissionClient {
    /// Creates a new `TransmissionClient` targeting `url`, with optional HTTP Basic auth and connection timeout.
    pub fn new(url: &str, auth: Option<(&str, &str)>, timeout: Option<u64>) -> Self {
        let timeout = timeout.unwrap_or(10);
        let config = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(timeout)))
            .http_status_as_error(false)
            .build();
        // The pre-TLS adapter handles ureq Interrupted reads and never replays POST writes.
        let connector = ()
            .chain(ureq::unversioned::transport::ConnectProxyConnector::default())
            .chain(ureq::unversioned::transport::TcpConnector::default())
            .chain(InterruptedReadConnector)
            .chain(ureq::unversioned::transport::RustlsConnector::default());
        let agent = ureq::Agent::with_parts(
            config,
            connector,
            ureq::unversioned::resolver::DefaultResolver::default(),
        );

        let auth_header = auth.map(|(u, p)| {
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}"))
            )
        });
        Self {
            agent,
            url: url.to_string(),
            auth_header: Mutex::new(auth_header),
            session_id: Mutex::new(None),
            session_epoch: AtomicU64::new(0),
        }
    }

    /// Monotonic counter incremented when the daemon issues a new session ID after 409.
    pub fn session_epoch(&self) -> u64 {
        self.session_epoch.load(Ordering::Relaxed)
    }

    /// Sets or replaces the HTTP Basic authentication header credentials.
    pub fn set_auth(&self, username: &str, password: &str) {
        let encoded =
            base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
        *self.auth_header.lock().unwrap() = Some(format!("Basic {encoded}"));
    }

    fn rpc(&self, method: &str, args: Option<Value>) -> Result<RpcResponse, String> {
        let env: RpcResponse = self.rpc_raw(method, args)?;
        if env.result != "success" {
            return Err(format!("RPC error: {}", env.result));
        }
        Ok(env)
    }

    fn rpc_typed<T: serde::de::DeserializeOwned + Default>(
        &self,
        method: &str,
        args: Option<Value>,
    ) -> Result<T, String> {
        let env: RpcEnvelope<T> = self.rpc_raw(method, args)?;
        if env.result != "success" {
            return Err(format!("RPC error: {}", env.result));
        }
        Ok(env.arguments)
    }

    fn rpc_raw<R: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        args: Option<Value>,
    ) -> Result<R, String> {
        let body = RpcRequest {
            method,
            arguments: args,
            tag: None,
        };
        let body_str =
            serde_json::to_string(&body).map_err(|e: serde_json::Error| e.to_string())?;

        for _ in 0..2 {
            let mut req = self
                .agent
                .post(&self.url)
                .header("Content-Type", "application/json");

            if let Some(auth) = self.auth_header.lock().unwrap().clone() {
                req = req.header("Authorization", auth);
            }
            if let Some(sid) = self.session_id.lock().unwrap().as_deref() {
                req = req.header("X-Transmission-Session-Id", sid);
            }

            match req.send(&body_str) {
                Ok(mut resp) => {
                    if resp.status() == 409 {
                        if let Some(sid) = resp.headers().get("X-Transmission-Session-Id") {
                            let sid_str = sid.to_str().unwrap_or_default();
                            if sid_str.is_empty()
                                || sid_str.bytes().any(|b| !(0x20..0x7f).contains(&b))
                            {
                                return Err("malformed session ID in response header".into());
                            }
                            let mut guard = self.session_id.lock().unwrap();
                            if guard.as_deref() != Some(sid_str) {
                                if guard.is_some() {
                                    self.session_epoch.fetch_add(1, Ordering::Relaxed);
                                }
                                *guard = Some(sid_str.to_string());
                            }
                            continue;
                        }
                        return Err("409 without session ID header".into());
                    }

                    if !resp.status().is_success() {
                        return Err(format!("HTTP {}", resp.status()));
                    }

                    let bytes = resp
                        .body_mut()
                        .with_config()
                        .limit(MAX_RPC_RESPONSE_BYTES)
                        .read_to_vec()
                        .map_err(|e: ureq::Error| e.to_string())?;

                    let parsed: R = serde_json::from_slice(&bytes)
                        .map_err(|e: serde_json::Error| e.to_string())?;
                    return Ok(parsed);
                }
                Err(e) => return Err(e.to_string()),
            }
        }

        Err("session ID negotiation failed".into())
    }

    /// Fetches all torrents with the requested JSON-RPC fields in a single parse pass.
    pub fn get_torrents(&self, fields: &[&str]) -> Result<Vec<Torrent>, String> {
        let args = json!({ "fields": fields });
        let parsed: TorrentsArgs = self.rpc_typed("torrent-get", Some(args))?;
        Ok(parsed.torrents)
    }

    /// Fetches only recently-active torrents and removed IDs since Transmission's active window.
    pub fn get_torrents_delta(&self, fields: &[&str]) -> Result<TorrentsArgs, String> {
        let args = json!({ "ids": "recently-active", "fields": fields });
        self.rpc_typed("torrent-get", Some(args))
    }

    /// Fetches a single torrent by ID with the requested JSON-RPC fields.
    pub fn get_torrent(&self, id: i64, fields: &[&str]) -> Result<Option<Torrent>, String> {
        let args = json!({ "ids": [id], "fields": fields });
        let parsed: TorrentsArgs = self.rpc_typed("torrent-get", Some(args))?;
        Ok(parsed.torrents.into_iter().next())
    }

    fn torrent_action(&self, method: &str, ids: &[i64]) -> Result<(), String> {
        let args = json!({ "ids": ids });
        self.rpc(method, Some(args))?;
        Ok(())
    }

    /// Starts downloading/seeding for the specified torrent IDs.
    pub fn start(&self, ids: &[i64]) -> Result<(), String> {
        self.torrent_action("torrent-start", ids)
    }

    /// Stops downloading/seeding for the specified torrent IDs.
    pub fn stop(&self, ids: &[i64]) -> Result<(), String> {
        self.torrent_action("torrent-stop", ids)
    }

    /// Triggers local piece verification for the specified torrent IDs.
    pub fn verify(&self, ids: &[i64]) -> Result<(), String> {
        self.torrent_action("torrent-verify", ids)
    }

    /// Re-announces the specified torrent IDs to trackers.
    pub fn reannounce(&self, ids: &[i64]) -> Result<(), String> {
        self.torrent_action("torrent-reannounce", ids)
    }

    /// Removes the specified torrent IDs, optionally deleting downloaded data files from disk.
    pub fn remove(&self, ids: &[i64], delete_local: bool) -> Result<(), String> {
        let args = json!({
            "ids": ids,
            "delete-local-data": delete_local,
        });
        self.rpc("torrent-remove", Some(args))?;
        Ok(())
    }

    /// Removes the specified torrents by stable `TorrentRef` (hash when known).
    pub fn remove_refs(&self, refs: &[TorrentRef], delete_local: bool) -> Result<(), String> {
        let args = json!({
            "ids": refs,
            "delete-local-data": delete_local,
        });
        self.rpc("torrent-remove", Some(args))?;
        Ok(())
    }

    /// Adds a torrent by magnet link, HTTP URL, or remote file path.
    pub fn add(&self, location: &str, download_dir: Option<&str>) -> Result<(), String> {
        let mut args = json!({ "filename": location });
        if let Some(dir) = download_dir
            && let Some(obj) = args.as_object_mut()
        {
            obj.insert("download-dir".to_string(), json!(dir));
        }
        self.rpc("torrent-add", Some(args))?;
        Ok(())
    }

    /// Add a torrent from raw `.torrent` file bytes by base64-encoding them as `metainfo`.
    ///
    /// Use this instead of `add` when the `.torrent` file lives on the client side, since
    /// `filename` is resolved by the daemon and the client's local path may not exist there.
    pub fn add_metainfo(&self, content: &[u8], download_dir: Option<&str>) -> Result<(), String> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(content);
        let mut args = json!({ "metainfo": b64 });
        if let Some(dir) = download_dir
            && let Some(obj) = args.as_object_mut()
        {
            obj.insert("download-dir".to_string(), json!(dir));
        }
        self.rpc("torrent-add", Some(args))?;
        Ok(())
    }

    /// Sets file priority levels and wanted/unwanted flags for files inside a torrent.
    pub fn set_file_priorities(
        &self,
        torrent_id: i64,
        priorities: &[(usize, FilePriority)],
    ) -> Result<(), String> {
        let mut high = vec![];
        let mut normal = vec![];
        let mut low = vec![];
        let mut wanted = vec![];
        let mut unwanted = vec![];

        for &(idx, prio) in priorities {
            match prio {
                FilePriority::High => {
                    high.push(idx);
                    wanted.push(idx);
                }
                FilePriority::Normal => {
                    normal.push(idx);
                    wanted.push(idx);
                }
                FilePriority::Low => {
                    low.push(idx);
                    wanted.push(idx);
                }
                FilePriority::Unwanted => {
                    unwanted.push(idx);
                }
            }
        }

        let mut args = json!({ "ids": [torrent_id] });
        let obj = args.as_object_mut().unwrap();
        if !high.is_empty() {
            obj.insert("priority-high".into(), json!(high));
        }
        if !normal.is_empty() {
            obj.insert("priority-normal".into(), json!(normal));
        }
        if !low.is_empty() {
            obj.insert("priority-low".into(), json!(low));
        }
        if !wanted.is_empty() {
            obj.insert("files-wanted".into(), json!(wanted));
        }
        if !unwanted.is_empty() {
            obj.insert("files-unwanted".into(), json!(unwanted));
        }

        self.rpc("torrent-set", Some(args))?;
        Ok(())
    }

    /// Enables or disables sequential download mode for the specified torrent IDs.
    pub fn set_sequential(&self, ids: &[i64], sequential: bool) -> Result<(), String> {
        let args = json!({
            "ids": ids,
            "sequential_download": sequential,
        });
        self.rpc("torrent-set", Some(args))?;
        Ok(())
    }

    /// Moves torrents up, down, to top, or to bottom in Transmission's download queue.
    pub fn queue_move(&self, method: &str, ids: &[i64]) -> Result<(), String> {
        self.torrent_action(method, ids)
    }

    /// Sets labels on the specified torrent IDs.
    pub fn set_labels(&self, ids: &[i64], labels: &[String]) -> Result<(), String> {
        let args = serde_json::json!({ "ids": ids, "labels": labels });
        self.rpc("torrent-set", Some(args))?;
        Ok(())
    }

    /// Sets labels on the specified torrents by stable `TorrentRef` (hash when known).
    pub fn set_labels_refs(&self, refs: &[TorrentRef], labels: &[String]) -> Result<(), String> {
        let args = serde_json::json!({ "ids": refs, "labels": labels });
        self.rpc("torrent-set", Some(args))?;
        Ok(())
    }

    /// Changes the storage location for torrents, optionally moving downloaded files.
    pub fn set_location(
        &self,
        ids: &[i64],
        location: &str,
        move_files: bool,
    ) -> Result<(), String> {
        let args = json!({
            "ids": ids,
            "location": location,
            "move": move_files,
        });
        // The spec documents the method name as `torrent_set_location` (with underscores),
        // but other methods use hyphens. Both are usually supported, but we'll use hyphens
        // to match the others. If it fails, we'll try underscores.
        self.rpc("torrent-set-location", Some(args))?;
        Ok(())
    }

    /// Changes the storage location for torrents by stable `TorrentRef` (hash when known).
    pub fn set_location_refs(
        &self,
        refs: &[TorrentRef],
        location: &str,
        move_files: bool,
    ) -> Result<(), String> {
        let args = json!({
            "ids": refs,
            "location": location,
            "move": move_files,
        });
        self.rpc("torrent-set-location", Some(args))?;
        Ok(())
    }

    /// Fetches global session transfer statistics (download/upload speed, torrent counts).
    pub fn session_stats(&self) -> Result<SessionStats, String> {
        let resp = self.rpc("session-stats", None)?;
        serde_json::from_value(resp.arguments).map_err(|e: serde_json::Error| e.to_string())
    }

    /// Queries remaining free space on the Transmission daemon storage filesystem at `path`.
    pub fn free_space(&self, path: &str) -> Result<FreeSpace, String> {
        let args = json!({ "path": path });
        let resp = self.rpc("free-space", Some(args))?;
        serde_json::from_value(resp.arguments).map_err(|e: serde_json::Error| e.to_string())
    }
}

#[cfg(test)]
mod tests;
