//! Update check and install. The only network access Memora makes: when the
//! Memora window opens (never the popup), at most once a day and only while
//! "Check for updates" is on, it asks GitHub for the latest release. Nothing
//! about the user or their clipboard is sent.
//!
//! Installing downloads the package for how Memora was installed (.deb or
//! .rpm), verifies its published SHA-256 and installs it as root: through
//! polkit (`pkexec`) where the desktop runs a polkit agent, otherwise with
//! `sudo`, fed the password typed into Memora's own dialog.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gtk::{gio, glib};

const LATEST_URL: &str = "https://api.github.com/repos/rwin96/memora/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/rwin96/memora/releases/latest";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Re-check at most this often (the result is cached in between).
pub const CHECK_INTERVAL_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub assets: Vec<(String, String)>, // (file name, download URL)
}

/// How this copy of Memora was installed, which decides how to update it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Deb,
    Rpm,
    /// Built from source (or unknown): updates are shown, not installed.
    Source,
}

pub fn install_kind() -> Kind {
    if let Ok(k) = std::env::var("MEMORA_TEST_UPDATE_KIND") {
        return match k.as_str() {
            "deb" => Kind::Deb,
            "rpm" => Kind::Rpm,
            _ => Kind::Source,
        };
    }
    let exe = std::env::current_exe().unwrap_or_default();
    if !exe.starts_with("/usr") {
        Kind::Source
    } else if Path::new("/var/lib/dpkg/info/memora.list").exists() {
        Kind::Deb
    } else if Path::new("/usr/bin/rpm").exists() {
        Kind::Rpm
    } else {
        Kind::Source
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(300)))
        .timeout_connect(Some(Duration::from_secs(15)))
        .user_agent(format!("Memora/{CURRENT}"))
        .build()
        .into()
}

fn latest_url() -> String {
    std::env::var("MEMORA_TEST_UPDATE_URL").unwrap_or_else(|_| LATEST_URL.into())
}

/// Blocking: asks GitHub for the latest release.
pub fn fetch_latest() -> Result<Release, String> {
    let body = agent()
        .get(&latest_url())
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Could not reach GitHub ({e})"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    parse_release(&body).ok_or_else(|| "GitHub sent an unexpected answer".into())
}

pub fn parse_release(json: &str) -> Option<Release> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let version = v["tag_name"].as_str()?.trim_start_matches('v').to_string();
    parse_version(&version)?;
    let assets = v["assets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    Some((
                        x["name"].as_str()?.to_string(),
                        x["browser_download_url"].as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Release {
        version,
        page: v["html_url"].as_str().unwrap_or(RELEASES_PAGE).to_string(),
        assets,
    })
}

/// Serialized form kept in the store between checks.
pub fn to_json(r: &Release) -> String {
    serde_json::json!({
        "tag_name": r.version,
        "html_url": r.page,
        "assets": r.assets.iter().map(|(n, u)| serde_json::json!({
            "name": n, "browser_download_url": u
        })).collect::<Vec<_>>(),
    })
    .to_string()
}

fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    let (a, b, c) = (
        it.next()??,
        it.next().unwrap_or(Some(0))?,
        it.next().unwrap_or(Some(0))?,
    );
    Some((a, b, c))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// The package file and its checksum file for this install kind.
pub fn package_for(release: &Release, kind: Kind) -> Option<((String, String), Option<String>)> {
    let suffix = match (kind, std::env::consts::ARCH) {
        (Kind::Deb, "x86_64") => "_amd64.deb",
        (Kind::Deb, "aarch64") => "_arm64.deb",
        (Kind::Rpm, "x86_64") => ".x86_64.rpm",
        (Kind::Rpm, "aarch64") => ".aarch64.rpm",
        _ => return None,
    };
    let pkg = release
        .assets
        .iter()
        .find(|(n, _)| n.starts_with("memora") && n.ends_with(suffix))?
        .clone();
    let sha_name = format!("{}.sha256", pkg.0);
    let sha = release
        .assets
        .iter()
        .find(|(n, _)| *n == sha_name)
        .map(|(_, u)| u.clone());
    Some((pkg, sha))
}

/// Blocking: downloads the package into the cache and checks its SHA-256.
pub fn download(name: &str, url: &str, sha_url: Option<&str>) -> Result<PathBuf, String> {
    let dir = glib::user_cache_dir().join("memora").join("updates");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // The name comes from GitHub: keep only its last component.
    let file = Path::new(name)
        .file_name()
        .ok_or("bad package name")?
        .to_owned();
    let path = dir.join(file);
    let mut resp = agent()
        .get(url)
        .call()
        .map_err(|e| format!("Download failed ({e})"))?;
    let mut reader = resp.body_mut().as_reader().take(MAX_PACKAGE_BYTES);
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Download failed ({e})"))?;
    if let Some(sha_url) = sha_url {
        let expected = agent()
            .get(sha_url)
            .call()
            .map_err(|e| format!("Checksum download failed ({e})"))?
            .body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())?;
        let expected = expected
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_lowercase();
        let actual = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, &bytes)
            .map(|s| s.to_string())
            .unwrap_or_default();
        if expected.is_empty() || expected != actual {
            return Err("The download is damaged (checksum mismatch). Try again later.".into());
        }
    } else {
        return Err("The release has no checksum file; not installing it.".into());
    }
    let mut f = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    f.write_all(&bytes).map_err(|e| e.to_string())?;
    Ok(path)
}

/// The package manager command that installs `pkg` (run as root).
pub fn install_command(kind: Kind, pkg: &Path) -> Vec<String> {
    let pkg = pkg.to_string_lossy().into_owned();
    match kind {
        // No recommended extras: GNOME Shell must not be pulled onto i3.
        // apt reads the file as its own unprivileged user, who cannot enter
        // the home folder: give it a readable copy (else apt warns that the
        // download is "performed unsandboxed as root").
        Kind::Deb => vec![
            "sh".into(),
            "-c".into(),
            "set -e; d=$(mktemp -d); trap 'rm -rf \"$d\"' EXIT; chmod 755 \"$d\"; \
             install -m 644 \"$1\" \"$d/\"; \
             apt-get install -y --no-install-recommends \"$d/$(basename \"$1\")\""
                .into(),
            "sh".into(),
            pkg,
        ],
        _ => vec!["dnf".into(), "install".into(), "-y".into(), pkg],
    }
}

/// Whether a polkit agent is expected (GNOME Shell and full desktops run
/// one; bare window managers such as i3 usually don't).
pub fn has_polkit_agent() -> bool {
    if std::env::var_os("MEMORA_TEST_SUDO").is_some() {
        return false;
    }
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| {
        d.split(':').any(|p| {
            [
                "GNOME", "KDE", "XFCE", "MATE", "Cinnamon", "LXQt", "Budgie", "Unity",
            ]
            .iter()
            .any(|x| p.eq_ignore_ascii_case(x))
        })
    })
}

pub enum RootError {
    /// sudo rejected the password: ask again.
    WrongPassword,
    /// The user dismissed the polkit dialog.
    Cancelled,
    Failed(String),
}

/// Runs `cmd` as root: with `pkexec` when `password` is None, else with
/// `sudo -S` reading the password from a pipe (never a file or argument).
pub async fn run_as_root(cmd: Vec<String>, password: Option<String>) -> Result<(), RootError> {
    let sudo = std::env::var("MEMORA_TEST_SUDO").unwrap_or_else(|_| "sudo".into());
    let mut argv: Vec<String> = match password {
        None => vec!["pkexec".into()],
        Some(_) => vec![
            sudo,
            "-S".into(),
            "-k".into(),
            "-p".into(),
            String::new(),
            "--".into(),
        ],
    };
    argv.extend(cmd);
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    let flags = gio::SubprocessFlags::STDIN_PIPE
        | gio::SubprocessFlags::STDOUT_SILENCE
        | gio::SubprocessFlags::STDERR_PIPE;
    let proc = gio::Subprocess::newv(&argv, flags)
        .map_err(|e| RootError::Failed(e.message().to_string()))?;
    let input = password.map(|p| glib::Bytes::from_owned(format!("{p}\n").into_bytes()));
    let (_, stderr) = proc
        .communicate_future(input.as_ref())
        .await
        .map_err(|e| RootError::Failed(e.message().to_string()))?;
    if proc.is_successful() {
        return Ok(());
    }
    let err = stderr
        .map(|b| String::from_utf8_lossy(&b).trim().to_string())
        .unwrap_or_default();
    let status = proc.exit_status();
    if err.contains("incorrect password") || err.contains("Sorry, try again") {
        Err(RootError::WrongPassword)
    } else if password_prompt_dismissed(status, &err) {
        Err(RootError::Cancelled)
    } else {
        let last = err.lines().last().unwrap_or("").to_string();
        Err(RootError::Failed(if last.is_empty() {
            format!("The installer stopped (exit {status})")
        } else {
            last
        }))
    }
}

/// pkexec exits 126 when the user dismisses the dialog.
fn password_prompt_dismissed(status: i32, err: &str) -> bool {
    status == 126 || err.contains("dismissed")
}

/// Starts the freshly installed Memora once this process has exited.
pub fn relaunch_after_exit() {
    // A package upgrade replaces /usr/bin/memora in place (current_exe would
    // then name the deleted old file).
    let exe = if let Some(test) = std::env::var_os("MEMORA_TEST_RELAUNCH") {
        PathBuf::from(test)
    } else if install_kind() == Kind::Source {
        std::env::current_exe().unwrap_or_else(|_| "memora".into())
    } else {
        PathBuf::from("/usr/bin/memora")
    };
    // Wait for this very process (not any "memora": another session or
    // user may run one too).
    let script = format!(
        "while kill -0 {} 2>/dev/null; do sleep 0.2; done; exec '{}'",
        std::process::id(),
        exe.to_string_lossy().replace('\'', "'\\''")
    );
    if let Err(e) = gio::Subprocess::newv(
        &[std::ffi::OsStr::new("sh"), "-c".as_ref(), script.as_ref()],
        gio::SubprocessFlags::NONE,
    ) {
        eprintln!("[memora] could not schedule the restart: {}", e.message());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(!is_newer("garbage", "0.1.0"));
        assert!(is_newer("0.2", "0.1.5"));
    }

    #[test]
    fn release_parsing_and_packages() {
        let json = r#"{"tag_name":"v0.2.0","html_url":"https://x/r","assets":[
            {"name":"memora_0.2.0_amd64.deb","browser_download_url":"https://x/a.deb"},
            {"name":"memora_0.2.0_amd64.deb.sha256","browser_download_url":"https://x/a.sha"},
            {"name":"memora-0.2.0-1.fc45.x86_64.rpm","browser_download_url":"https://x/b.rpm"}]}"#;
        let r = parse_release(json).expect("parses");
        assert_eq!(r.version, "0.2.0");
        assert_eq!(parse_release(&to_json(&r)), Some(r.clone()));
        if std::env::consts::ARCH == "x86_64" {
            let (deb, sha) = package_for(&r, Kind::Deb).expect("deb");
            assert_eq!(deb.0, "memora_0.2.0_amd64.deb");
            assert_eq!(sha.as_deref(), Some("https://x/a.sha"));
            let (rpm, sha) = package_for(&r, Kind::Rpm).expect("rpm");
            assert_eq!(rpm.1, "https://x/b.rpm");
            assert_eq!(sha, None);
        }
        assert!(package_for(&r, Kind::Source).is_none());
        assert!(parse_release(r#"{"tag_name":"nightly"}"#).is_none());
    }
}
