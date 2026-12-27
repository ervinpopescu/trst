//! Command-line entry point. It is part of the library so that its unit tests use the
//! test doubles for the user profile and the keyring.

#[cfg(test)]
use crate::test_support::keyring;
use crate::{app, client, config, credentials};

struct Args {
    url: String,
    username: Option<String>,
    password: Option<String>,
    clear_auth: bool,
}

fn parse_args() -> Args {
    parse_args_from(std::env::args().skip(1)).unwrap_or_else(|error| {
        eprintln!("error: {error}");
        std::process::exit(1);
    })
}

/// Parses command-line arguments, returning an actionable error when a
/// credential option has no value.
fn parse_args_from<I>(iter: I) -> Result<Args, String>
where
    I: Iterator<Item = String>,
{
    let mut args = Args {
        url: String::new(),
        username: None,
        password: None,
        clear_auth: false,
    };
    let mut host = None;
    let mut iter = iter.peekable();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-u" | "--url" => {
                args.url = iter.next().unwrap_or_else(|| {
                    eprintln!("error: --url requires a value");
                    std::process::exit(1);
                });
            }
            "-n" | "--username" => {
                args.username = Some(required_option_value(&mut iter, &arg)?);
            }
            "-p" | "--password" => {
                args.password = Some(required_option_value(&mut iter, &arg)?);
                eprintln!(
                    "warning: passing password via -p is visible in process listings and shell history"
                );
            }
            "--clear-auth" => {
                args.clear_auth = true;
            }
            "-h" | "--help" => {
                println!("trst — Transmission remote TUI\n");
                println!("Usage: trst [HOST[:PORT]] [OPTIONS]\n");
                println!("Arguments:");
                println!(
                    "  [HOST[:PORT] | URL]    Transmission host or full URL [default: localhost:9091]"
                );
                println!("\nOptions:");
                println!("  -u, --url <URL>        Full RPC URL (overrides positional)");
                println!("  -n, --username <USER>  Username for authentication");
                println!("  -p, --password <PASS>  Password for authentication");
                println!(
                    "      --clear-auth       Remove saved credentials for the resolved URL and exit"
                );
                println!("  -h, --help             Print help");
                std::process::exit(0);
            }
            s if !s.starts_with('-') => host = Some(s.to_string()),
            other => {
                eprintln!("error: unknown argument: {other:?}");
                eprintln!("try 'trst --help' for usage");
                std::process::exit(1);
            }
        }
    }
    // Only set url from positional host if --url/-u was not already provided.
    if args.url.is_empty()
        && let Some(h) = host.as_deref()
    {
        args.url = if h.starts_with("http://") || h.starts_with("https://") {
            h.to_string()
        } else {
            let h = if h.contains(':') {
                h.to_string()
            } else {
                format!("{h}:9091")
            };
            format!("http://{h}/transmission/rpc")
        };
    }
    // If neither --url nor a positional host was given, leave args.url empty so
    // run() can fall back to config.connection.url before the hardcoded default.
    Ok(args)
}

/// Returns the next non-option argument required by a CLI option.
fn required_option_value<I>(
    iter: &mut std::iter::Peekable<I>,
    option: &str,
) -> Result<String, String>
where
    I: Iterator<Item = String>,
{
    match iter.peek() {
        Some(value) if value.starts_with('-') => {
            Err(format!("{option} requires a value, not {value:?}"))
        }
        Some(_) => iter
            .next()
            .ok_or_else(|| format!("{option} requires a value")),
        None => Err(format!("{option} requires a value")),
    }
}

/// Selects the keyring backend for this process.
///
/// On Linux, probes the Secret Service via a background thread with a 2-second
/// timeout. Switches the process-wide builder to the kernel persistent keyring
/// (keyutils_persistent) when Secret Service is unavailable OR locked — a locked
/// keyring silently accepts writes but rejects reads, so we treat it the same as
/// absent. "Unavailable" means anything other than Ok or NoEntry from the probe.
/// Safe to call multiple times — only the first call does work. No-op on other platforms.
#[cfg(target_os = "linux")]
fn init_keyring_backend() {
    static DONE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    DONE.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // Write a probe credential then read it back. A locked keyring silently
            // accepts writes but rejects reads — NoEntry on a missing entry is not
            // enough to detect that state.
            let is_unavailable = match keyring::Entry::new("trst-probe", "probe") {
                Err(_) => true,
                Ok(entry) => match entry.set_password("ok") {
                    Err(_) => true,
                    Ok(_) => {
                        let readable = matches!(entry.get_password(), Ok(s) if s == "ok");
                        let _ = entry.delete_credential();
                        !readable
                    }
                },
            };
            let _ = tx.send(is_unavailable);
        });
        let use_fallback = matches!(
            rx.recv_timeout(std::time::Duration::from_secs(2)),
            Ok(true) | Err(_)
        );
        if use_fallback {
            keyring::set_default_credential_builder(
                keyring::keyutils_persistent::default_credential_builder(),
            );
        }
    });
}

#[cfg(not(target_os = "linux"))]
fn init_keyring_backend() {}

fn resolve_url(args: &Args, config: &config::Config) -> (String, Option<String>) {
    let url = if !args.url.is_empty() {
        args.url.clone()
    } else {
        config.connection.effective_url().to_string()
    };
    let pending_url = (!args.url.is_empty()).then(|| url.clone());
    (url, pending_url)
}

fn resolve_auth<S, L>(
    args: &Args,
    config: &mut config::Config,
    url: &str,
    save_credentials: S,
    load_credentials: L,
) -> (Option<(String, String)>, bool)
where
    S: FnOnce(&str, &str, &str) -> Result<(), String>,
    L: FnOnce(&str) -> Option<(String, String)>,
{
    // Reuse config-file credentials only when they belong to the same origin.
    let config_matches_url = config.connection.credentials_match_url(url);
    let username = args
        .username
        .as_deref()
        .or_else(|| {
            config_matches_url
                .then_some(config.connection.username.as_deref())
                .flatten()
        })
        .map(str::to_string);
    let password = args
        .password
        .as_deref()
        .or_else(|| {
            config_matches_url
                .then_some(config.connection.password.as_deref())
                .flatten()
        })
        .map(str::to_string);

    match (username, password) {
        (Some(username), Some(password)) => {
            let other_origin_creds = config.connection.has_credentials_for_other_origin(url);
            if save_credentials(url, &username, &password).is_err() {
                config.connection.url = Some(url.to_string());
                config.connection.username = Some(username.clone());
                config.connection.password = Some(password.clone());
                (Some((username, password)), true)
            } else if other_origin_creds {
                // Keep the config file's existing URL and login paired together untouched.
                (Some((username, password)), false)
            } else {
                config.connection.url = Some(url.to_string());
                config.connection.username = None;
                config.connection.password = None;
                (Some((username, password)), true)
            }
        }
        _ => (load_credentials(url), false),
    }
}

/// Removes the saved credentials for `url` from the keyring and the config file.
fn clear_auth(url: &str, config: &mut config::Config) -> std::io::Result<()> {
    match credentials::delete(url) {
        Ok(true) => println!("Credentials for {url} removed."),
        Ok(false) => println!("No credentials stored for {url}."),
        Err(e) => eprintln!("error: {e}"),
    }
    config.connection.username = None;
    config.connection.password = None;
    config.save()
}

fn should_warn_insecure_auth(url: &str, has_auth: bool) -> bool {
    if !has_auth {
        return false;
    }
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    if url.scheme() != "http" {
        return false;
    }
    !url.host().is_some_and(|host| match host {
        url::Host::Domain(host) => host.eq_ignore_ascii_case("localhost"),
        url::Host::Ipv4(address) => address.is_loopback(),
        url::Host::Ipv6(address) => address.is_loopback(),
    })
}

/// Runs the `trst` program with the arguments of this process.
pub fn run() -> std::io::Result<()> {
    // Parse first: --help and argument errors must not touch the keyring or the config.
    let args = parse_args();
    init_keyring_backend();
    let mut config = config::Config::load();

    let (url, pending_url) = resolve_url(&args, &config);

    if args.clear_auth {
        return clear_auth(&url, &mut config);
    }

    let (auth, config_changed) = resolve_auth(
        &args,
        &mut config,
        &url,
        credentials::save,
        credentials::load,
    );
    if config_changed {
        config.save()?;
    }

    if should_warn_insecure_auth(&url, auth.is_some()) {
        eprintln!("warning: credentials are being sent over plain HTTP to a remote host");
        eprintln!("  consider fronting Transmission with an HTTPS reverse proxy");
    }

    let client = client::TransmissionClient::new(
        &url,
        auth.as_ref().map(|(u, p)| (u.as_str(), p.as_str())),
        config.connection.timeout,
    );
    let app = match app::App::try_new(client, config) {
        Ok(app) => app.with_pending_url_save(pending_url),
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
    };

    let terminal = ratatui::init();
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ratatui::restore();
        prev_hook(info);
    }));
    let result = app.run(terminal);
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests;
