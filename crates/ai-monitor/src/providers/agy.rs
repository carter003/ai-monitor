//! Antigravity CLI owns the login and performs its built-in /usage query.
use super::{fingerprint, parse};
use crate::model::{Card, FetchError};
use std::{
    ffi::OsString,
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
    time::Duration,
};

/// Browser launchers shared by Linux and WSL. The CLI reaches the Windows
/// browser through these, so a failed lookup stops the popup.
const BROWSER_LAUNCHERS: &[&str] = &[
    "xdg-open",
    "wslview",
    "sensible-browser",
    "x-www-browser",
    "www-browser",
    "firefox",
    "google-chrome",
    "chromium",
    "chromium-browser",
    "rundll32.exe",
    "cmd.exe",
    "powershell.exe",
    "explorer.exe",
];

/// A private PATH entry whose browser launchers exit non-zero.
fn browser_blocker(home: &Path) -> io::Result<PathBuf> {
    let directory = home.join(".cache/ai-monitor/no-browser");
    fs::create_dir_all(&directory)?;
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    let stub = directory.join("stub");
    if !stub.is_file() {
        fs::write(&stub, b"#!/bin/sh\nexit 1\n")?;
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755))?;
    }
    for name in BROWSER_LAUNCHERS {
        match std::os::unix::fs::symlink(&stub, directory.join(name)) {
            Ok(()) => {}
            // AGY and AGY2 poll concurrently and share this directory.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(directory)
}

pub(super) fn profile_identity(profile: &Path, title: &str) -> Result<String, FetchError> {
    // Check presence before spawning: an unauthenticated CLI can open a browser.
    // File-storage profiles keep the token in `antigravity-oauth-token`; current
    // CLI versions keep it in the OS keyring and leave only session state
    // (`jetski_state.pbtxt`) in the profile. Either file marks an initialized
    // profile; metadata detects replacement without reading either document.
    // A profile with neither was never logged in and must not spawn the CLI.
    for name in ["antigravity-oauth-token", "jetski_state.pbtxt"] {
        let path = profile.join("antigravity-cli").join(name);
        let Ok(metadata) = fs::metadata(&path) else {
            continue;
        };
        if metadata.is_file() && metadata.len() > 0 {
            return Ok(fingerprint(&format!(
                "{:?}:{}:{}:{}:{}",
                profile,
                metadata.dev(),
                metadata.ino(),
                metadata.mtime(),
                metadata.mtime_nsec()
            )));
        }
    }
    Err(FetchError::auth(format!("请先登录 {title}")))
}

pub(super) fn fetch(
    profile: &Path,
    title: &str,
    home: &Path,
    stop: &AtomicBool,
) -> Result<Vec<Card>, FetchError> {
    // Local installations can wrap agy with interactive defaults.
    let native = home.join(".local/bin/agy-real");
    let mut command = Command::new(if native.is_file() {
        &native
    } else {
        Path::new("agy")
    });
    let profile = profile
        .canonicalize()
        .map_err(|_| FetchError::auth(format!("请先登录 {title}")))?;
    let blocker = browser_blocker(home).map_err(|_| FetchError::new("无法阻止 AGY 交互式登录"))?;
    let mut path = OsString::from(blocker.as_os_str());
    if let Some(existing) = std::env::var_os("PATH") {
        path.push(":");
        path.push(existing);
    }
    command
        .current_dir("/")
        .env("PATH", path)
        .env("BROWSER", "/bin/false")
        .env_remove("ANTIGRAVITY_BROWSER")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .arg("--gemini_dir")
        .arg(profile)
        .args([
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--print-timeout",
            "15s",
        ]);
    let (status, output) = crate::subprocess::output_aborting_on_stderr(
        command,
        stop,
        Duration::from_secs(20),
        // Printed right before the CLI opens a browser and waits for a callback.
        "Authentication required. Please visit the URL to log in:",
    )
    .map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => FetchError::new("缺少 Antigravity CLI"),
        io::ErrorKind::TimedOut => FetchError::new("AGY 额度查询超时"),
        io::ErrorKind::PermissionDenied => {
            FetchError::auth(format!("{title} 登录已失效 · 请在终端重新登录"))
        }
        _ => FetchError::new("无法运行 AGY 额度查询"),
    })?;
    if !status.success() {
        return Err(FetchError::new(format!(
            "{title} /usage 失败，请检查 CLI 登录或网络"
        )));
    }
    parse::agy(
        &serde_json::from_str(&output).map_err(|_| FetchError::format())?,
        title,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, time::Instant};

    fn cli(home: &Path, body: &str) -> PathBuf {
        let bin = home.join(".local/bin/agy-real");
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, body).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    fn login(profile: &Path) {
        let token = profile.join("antigravity-cli/antigravity-oauth-token");
        fs::create_dir_all(token.parent().unwrap()).unwrap();
        fs::write(token, "fixture").unwrap();
    }

    const USAGE: &str = r#"printf '{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"weekly","remaining_fraction":0.25}]}]}}}'"#;

    #[test]
    fn each_usage_query_is_bound_to_the_requested_cli_profile() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        cli(
            home,
            r#"#!/bin/sh
[ "$1" = "--gemini_dir" ] && [ "$3" = "-p" ] && [ "$4" = "/usage" ] || exit 1
case "$2" in
  */.gemini) fraction=0.25 ;;
  */.gemini2) fraction=0.75 ;;
  *) exit 2 ;;
esac
printf '{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"weekly","remaining_fraction":%s}]}]}}}' "$fraction"
"#,
        );
        for (directory, title, expected) in [(".gemini", "AGY", 25.), (".gemini2", "AGY2", 75.)] {
            let profile = home.join(directory);
            assert!(profile_identity(&profile, title).unwrap_err().invalidate);
            login(&profile);
            profile_identity(&profile, title).unwrap();
            let cards = fetch(&profile, title, home, &AtomicBool::new(false)).unwrap();
            assert_eq!(cards[0].title, title);
            assert_eq!(cards[0].meters[0].remaining, Some(expected));
        }
    }

    #[test]
    fn usage_query_cannot_launch_a_browser() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        cli(
            home,
            &format!(
                r#"#!/bin/sh
{{
  printf 'BROWSER=%s\n' "$BROWSER"
  printf 'DISPLAY=%s\n' "${{DISPLAY-unset}}"
  printf 'PATH=%s\n' "$PATH"
  for name in xdg-open wslview rundll32.exe; do
    resolved=$(command -v "$name" || true)
    printf '%s=%s\n' "$name" "$resolved"
    if [ -n "$resolved" ]; then
      "$resolved" https://example.test
      printf '%s_exit=%s\n' "$name" "$?"
    fi
  done
}} > "$2/env.txt"
{USAGE}
"#
            ),
        );
        let profile = home.join(".gemini");
        login(&profile);
        fetch(&profile, "AGY", home, &AtomicBool::new(false)).unwrap();
        let env = fs::read_to_string(profile.join("env.txt")).unwrap();
        assert!(env.contains("BROWSER=/bin/false"));
        assert!(env.contains("DISPLAY=unset"));
        let blocker = home.join(".cache/ai-monitor/no-browser");
        for name in ["xdg-open", "wslview", "rundll32.exe"] {
            assert!(env.contains(&format!("{name}={}", blocker.join(name).display())));
            assert!(env.contains(&format!("{name}_exit=1")));
        }
    }

    #[test]
    fn interactive_login_is_aborted_as_an_auth_failure() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        cli(
            home,
            r#"#!/bin/sh
printf '%s\n' 'Authentication required. Please visit the URL to log in:' >&2
sleep 60
"#,
        );
        let profile = home.join(".gemini");
        login(&profile);
        let started = Instant::now();
        let error = fetch(&profile, "AGY", home, &AtomicBool::new(false)).unwrap_err();
        assert!(error.invalidate);
        assert!(error.message.contains("登录已失效"), "{}", error.message);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn keyring_only_profile_is_an_initialized_profile() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        cli(home, USAGE);
        let profile = home.join(".gemini");
        let state = profile.join("antigravity-cli/jetski_state.pbtxt");
        fs::create_dir_all(state.parent().unwrap()).unwrap();
        fs::write(&state, "fixture").unwrap();
        profile_identity(&profile, "AGY").unwrap();
        let cards = fetch(&profile, "AGY", home, &AtomicBool::new(false)).unwrap();
        assert_eq!(cards[0].meters[0].remaining, Some(25.));
    }
}
