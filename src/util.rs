pub fn human_bytes(bytes: i64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    if bytes == 0 {
        return "0 B".into();
    }
    let mut val = bytes as f64;
    for &unit in UNITS {
        if val.abs() < 1024.0 {
            return if val.fract().abs() < 0.05 {
                format!("{val:.0} {unit}")
            } else {
                format!("{val:.1} {unit}")
            };
        }
        val /= 1024.0;
    }
    format!("{val:.1} PB")
}

pub fn human_speed(bytes_per_sec: i64) -> String {
    if bytes_per_sec == 0 {
        return "0 B/s".into();
    }
    format!("{}/s", human_bytes(bytes_per_sec))
}

pub fn human_eta(seconds: i64) -> String {
    if seconds < 0 {
        return "∞".into();
    }
    if seconds == 0 {
        return "done".into();
    }
    let h = seconds / 3600;
    let m = (seconds % 3600) / 60;
    let s = seconds % 60;
    if h > 24 {
        let days = h / 24;
        format!("{days}d {hh}h", hh = h % 24)
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

pub fn progress_bar(fraction: f64, width: usize) -> String {
    let filled = (fraction * width as f64).round() as usize;
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty),)
}

pub fn percent(ratio: f64) -> String {
    format!("{:.1}%", ratio * 100.0)
}

/// Returns a list of directories and `.torrent` files matching the current input prefix.
///
/// Used by the add-torrent modal to provide completion for local `.torrent` file paths.
pub fn get_torrent_file_suggestions(input: &str) -> Vec<String> {
    local_path_suggestions(input, true)
}

/// Tab-completes a partially typed path, including `.torrent` files.
pub fn autocomplete_torrent_path(input: &str) -> Option<String> {
    autocomplete_local_matches(input, &get_torrent_file_suggestions(input))
}

fn split_local_path(input: &str) -> (&std::path::Path, &str) {
    use std::path::Path;

    let path = Path::new(input);
    if input.ends_with('/') {
        (path, "")
    } else {
        (
            path.parent().unwrap_or_else(|| Path::new(".")),
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default(),
        )
    }
}

fn local_path_suggestions(input: &str, include_torrents: bool) -> Vec<String> {
    if input.is_empty() {
        return vec![];
    }

    let (dir, prefix) = split_local_path(input);
    let dir = if dir.as_os_str().is_empty() {
        "."
    } else {
        dir.to_str().unwrap_or(".")
    };
    let mut matches = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(name) = entry.file_name().into_string()
                && name.starts_with(prefix)
                && name != prefix
                && let Ok(file_type) = entry.file_type()
                && (file_type.is_dir()
                    || file_type.is_symlink()
                    || (include_torrents && file_type.is_file() && name.ends_with(".torrent")))
            {
                matches.push(name);
            }
        }
    }
    matches.sort_unstable();
    matches
}

/// Returns the parent directory of `input` with a trailing slash, used as the
/// cache key and SSH `find` argument for Tab-completion in location modals.
///
/// - Input ending with `/` or empty: returned as-is
/// - Input of the form `/foo`: returns `"/"` (not `"//"`)
/// - Input of the form `/foo/bar`: returns `"/foo/"`
pub fn location_parent_dir(input: &str) -> String {
    if input.ends_with('/') || input.is_empty() {
        return input.to_string();
    }
    std::path::Path::new(input)
        .parent()
        .map(|p| {
            let s = p.to_string_lossy();
            // Avoid returning "//" for top-level paths like "/foo".
            if s.is_empty() || s == "/" {
                "/".to_string()
            } else {
                format!("{}/", s)
            }
        })
        .unwrap_or_else(|| "/".to_string())
}

/// Returns a list of directory names that match the current input prefix.
pub fn get_path_suggestions(input: &str) -> Vec<String> {
    local_path_suggestions(input, false)
}

/// Lists immediate subdirectories of `dir` on `host` by running `find` over SSH.
///
/// Uses `BatchMode=yes` so it never prompts for a password. Returns `Ok(dirs)` on
/// success or `Err(msg)` when SSH fails (auth denied, host unreachable, timeout, etc.).
/// Callers should surface the error message so the user knows to configure key auth.
pub fn list_remote_dirs(host: &str, dir: &str) -> Result<Vec<String>, String> {
    const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
    list_remote_dirs_with_program(std::path::Path::new("ssh"), host, dir, TIMEOUT)
}

fn list_remote_dirs_with_program(
    program: &std::path::Path,
    host: &str,
    dir: &str,
    timeout: std::time::Duration,
) -> Result<Vec<String>, String> {
    let escaped = dir.replace('\'', "'\\''");
    let cmd = format!(
        "find '{}' -maxdepth 1 -mindepth 1 -type d 2>/dev/null | sort",
        escaped
    );

    let mut child = std::process::Command::new(program)
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=2",
            "--", // argv terminator: everything after is positional, not a flag
            host,
            &cmd,
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh: {e}"))?;

    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        return Err("ssh: failed to capture stdout".to_string());
    };
    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill();
        return Err("ssh: failed to capture stderr".to_string());
    };
    let stdout_reader = std::thread::spawn(move || {
        use std::io::Read as _;
        let mut bytes = Vec::new();
        let _ = std::io::BufReader::new(stdout).read_to_end(&mut bytes);
        bytes
    });
    let stderr_reader = std::thread::spawn(move || {
        use std::io::Read as _;
        let mut bytes = Vec::new();
        let _ = std::io::BufReader::new(stderr).read_to_end(&mut bytes);
        bytes
    });

    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err("ssh: timed out".to_string());
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!("ssh: {e}"));
            }
        }
    };

    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    if status.success() {
        Ok(String::from_utf8_lossy(&stdout)
            .lines()
            .map(|line| line.trim_end_matches('/').to_string())
            .filter(|line| !line.is_empty())
            .collect())
    } else {
        let stderr = String::from_utf8_lossy(&stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("ssh exited with status {}", status.code().unwrap_or(-1))
        } else {
            stderr
        })
    }
}

/// Returns known remote directory paths from `known_dirs` that start with `input`.
///
/// An exact match is excluded — only entries that extend beyond `input` are returned,
/// which is what makes them useful as completions.
pub fn get_remote_dir_suggestions(input: &str, known_dirs: &[String]) -> Vec<String> {
    remote_dir_matches(input, known_dirs)
        .map(str::to_owned)
        .collect()
}

fn remote_dir_matches<'a>(
    input: &'a str,
    known_dirs: &'a [String],
) -> impl Iterator<Item = &'a str> {
    known_dirs
        .iter()
        .map(String::as_str)
        .filter(move |dir| dir.starts_with(input) && *dir != input)
}

/// Tab-completes a partially typed path against a set of known remote directory paths.
///
/// Works like `autocomplete_path` but uses `known_dirs` (paths from the remote daemon)
/// instead of reading the local filesystem.
pub fn autocomplete_remote_path(input: &str, known_dirs: &[String]) -> Option<String> {
    if input.is_empty() {
        return None;
    }

    let matches: Vec<_> = remote_dir_matches(input, known_dirs).collect();
    if let [only] = matches.as_slice() {
        return Some(with_trailing_slash((*only).to_owned()));
    }
    extending_common_prefix(&matches, input.len()).map(str::to_owned)
}

fn with_trailing_slash(mut path: String) -> String {
    if !path.ends_with('/') {
        path.push('/');
    }
    path
}

fn extending_common_prefix<T: AsRef<str>>(matches: &[T], prefix_len: usize) -> Option<&str> {
    let (first, rest) = matches.split_first()?;
    let mut common = first.as_ref();
    for candidate in rest {
        let bytes = common
            .chars()
            .zip(candidate.as_ref().chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum();
        common = &common[..bytes];
    }
    (common.len() > prefix_len).then_some(common)
}

/// Attempts to auto-complete a partially typed path by listing the directory contents.
pub fn autocomplete_path(input: &str) -> Option<String> {
    autocomplete_directory_matches(input, &get_path_suggestions(input))
}

pub(crate) fn autocomplete_directory_matches(input: &str, matches: &[String]) -> Option<String> {
    if !input.ends_with('/') && std::path::Path::new(input).is_dir() {
        return Some(with_trailing_slash(input.to_owned()));
    }
    autocomplete_local_matches(input, matches)
}

fn autocomplete_local_matches(input: &str, matches: &[String]) -> Option<String> {
    let (dir, prefix) = split_local_path(input);
    if let [only] = matches {
        let path = dir.join(only);
        let completed = path.to_string_lossy().into_owned();
        return Some(if path.is_dir() {
            with_trailing_slash(completed)
        } else {
            completed
        });
    }
    extending_common_prefix(matches, prefix.len())
        .map(|common| dir.join(common).to_string_lossy().into_owned())
}
#[cfg(test)]
mod tests;

pub(crate) fn is_loopback_host(host: url::Host<&str>) -> bool {
    match host {
        url::Host::Domain(host) => host.eq_ignore_ascii_case("localhost"),
        url::Host::Ipv4(address) => address.is_loopback(),
        url::Host::Ipv6(address) => address.is_loopback(),
    }
}
