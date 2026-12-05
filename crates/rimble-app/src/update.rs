//! In-app updates: asks rimble-db-client.io for the latest release, downloads the
//! zipped app, verifies it (size, SHA-256, and an Apple Developer ID signature from
//! the same team that signed the running app) and swaps it in place of the running
//! bundle. The team is read from the running app's own signature, so the source
//! holds no identifier, and a build without a Developer ID signature never updates.
//!
//! Only system tools are used (curl, ditto, codesign, PlistBuddy, open), so the app
//! carries no HTTP or archive code of its own.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use rimble_core::update::{self, Manifest};

/// Length of an Apple team identifier, e.g. `A1B2C3D4E5`.
const TEAM_ID_LEN: usize = 10;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// First automatic check, a moment after launch so startup stays fast.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(3);
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const MANIFEST_TIMEOUT_SECS: &str = "20";
const DOWNLOAD_TIMEOUT_SECS: &str = "900";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Idle,
    Checking { manual: bool },
    Available(Manifest),
    Installing(String),
    Failed(String),
}

pub struct Updater {
    pub status: Status,
    started: Instant,
    last_check: Option<Instant>,
    /// Version the user chose to skip until the next launch.
    dismissed: Option<String>,
}

impl Default for Updater {
    fn default() -> Self {
        Self { status: Status::Idle, started: Instant::now(), last_check: None, dismissed: None }
    }
}

impl Updater {
    pub fn version() -> &'static str {
        APP_VERSION
    }

    /// Automatic checks run only for the installed app (or when testing with RIMBLE_UPDATE_URL).
    pub fn auto_check_due(&self, now: Instant) -> bool {
        if !matches!(self.status, Status::Idle | Status::Failed(_)) || !updates_enabled() {
            return false;
        }
        match self.last_check {
            None => now.duration_since(self.started) >= FIRST_CHECK_DELAY,
            Some(at) => now.duration_since(at) >= CHECK_INTERVAL,
        }
    }

    /// How long until the next automatic check, for scheduling a repaint.
    pub fn next_check_in(&self, now: Instant) -> Duration {
        let due = match self.last_check {
            None => self.started + FIRST_CHECK_DELAY,
            Some(at) => at + CHECK_INTERVAL,
        };
        due.saturating_duration_since(now)
    }

    pub fn start_check(&mut self, manual: bool) {
        self.status = Status::Checking { manual };
        self.last_check = Some(Instant::now());
    }

    /// Applies a check result. Returns a message for the status bar when the user asked.
    pub fn finish_check(&mut self, result: Result<Manifest, String>) -> Option<Result<String, String>> {
        let manual = matches!(self.status, Status::Checking { manual: true });
        let (status, message) = match result {
            Ok(m) if m.is_newer_than(APP_VERSION) && (manual || self.dismissed.as_deref() != Some(m.version.as_str())) => {
                (Status::Available(m), None)
            }
            Ok(_) => (Status::Idle, Some(Ok(format!("最新版です（{APP_VERSION}）")))),
            // Automatic checks fail quietly (offline is normal); a manual check says why.
            Err(e) => (if manual { Status::Failed(e.clone()) } else { Status::Idle }, Some(Err(e))),
        };
        self.status = status;
        message.filter(|_| manual)
    }

    pub fn dismiss(&mut self) {
        if let Status::Available(m) = &self.status {
            self.dismissed = Some(m.version.clone());
        }
        self.status = Status::Idle;
    }
}

fn updates_enabled() -> bool {
    std::env::var_os("RIMBLE_UPDATE_URL").is_some() || current_bundle().is_some()
}

fn update_url() -> String {
    std::env::var("RIMBLE_UPDATE_URL").unwrap_or_else(|_| update::UPDATE_URL.to_owned())
}

/// The running .app bundle (`…/Rimble DB Client.app`), or `None` for a bare binary.
pub fn current_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let bundle = exe.parent()?.parent()?.parent()?;
    (bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, String> {
    let output = Command::new(program).args(args).output().map_err(|e| format!("{program} を実行できません: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// Like `run`, but returns stderr, where `codesign -d` prints what it displays.
fn run_stderr(program: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let output = Command::new(program).args(args).output().map_err(|e| format!("{program} を実行できません: {e}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if output.status.success() { Ok(stderr) } else { Err(stderr) }
}

fn user_agent() -> String {
    format!("User-Agent: Rimble-DB-Client/{APP_VERSION} (macOS)")
}

/// Fetches and validates the latest release's manifest.
pub fn fetch_manifest() -> Result<Manifest, String> {
    let url = update_url();
    let agent = user_agent();
    let args = ["-fsSL", "--max-time", MANIFEST_TIMEOUT_SECS, "-H", &agent, &url].map(std::ffi::OsStr::new);
    let body = run("curl", &args).map_err(|e| format!("更新情報を取得できません: {e}"))?;
    Manifest::parse(&String::from_utf8_lossy(&body))
}

/// Why the app cannot replace itself where it is, if it cannot.
fn location_problem(bundle: &Path) -> Option<String> {
    let path = bundle.to_string_lossy();
    if path.contains("/AppTranslocation/") || path.starts_with("/Volumes/") {
        return Some("ディスクイメージから起動しています。アプリを「アプリケーション」フォルダに移動してから更新してください".to_owned());
    }
    None
}

/// A hidden working folder next to the bundle (same volume, so the swap is a rename).
/// Removed when dropped.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Downloads, verifies and installs `manifest`'s release over `bundle`.
pub fn install(manifest: &Manifest, bundle: &Path) -> Result<(), String> {
    if let Some(problem) = location_problem(bundle) {
        return Err(problem);
    }
    // Before downloading anything: a development build cannot update itself.
    let team = own_team_id(bundle)?;
    let parent = bundle.parent().ok_or("アプリの場所がわかりません")?;
    let staging = Staging(parent.join(format!(".rimble-update-{}", std::process::id())));
    std::fs::create_dir_all(&staging.0).map_err(|e| {
        format!("{} に書き込めません（{e}）。書き込めるフォルダにアプリを移動してから更新してください", parent.display())
    })?;

    let zip = staging.0.join("update.zip");
    let asset = &manifest.macos_arm64;
    let agent = user_agent();
    let args = ["-fsSL", "--max-time", DOWNLOAD_TIMEOUT_SECS, "-H", &agent, "-o"].map(std::ffi::OsStr::new);
    let mut args = args.to_vec();
    args.extend([zip.as_os_str(), std::ffi::OsStr::new(&asset.zip_url)]);
    run("curl", &args).map_err(|e| format!("更新をダウンロードできません: {e}"))?;
    update::verify_download(&zip, asset)?;

    let extracted = staging.0.join("extracted");
    run("ditto", &["-x".as_ref(), "-k".as_ref(), zip.as_os_str(), extracted.as_os_str()])
        .map_err(|e| format!("更新を展開できません: {e}"))?;
    let new_app = find_app(&extracted)?;
    verify_signature(&new_app, &team)?;
    verify_version(&new_app, &manifest.version)?;
    swap(bundle, &new_app, &staging.0)
}

fn find_app(dir: &Path) -> Result<PathBuf, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("展開した更新を読めません: {e}"))?;
    entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "app"))
        .ok_or_else(|| "更新の中にアプリが見つかりません".to_owned())
}

/// The team of the running app's Developer ID signature. Fails for ad-hoc or
/// development signatures, which have no team or no Developer ID certificate.
fn own_team_id(bundle: &Path) -> Result<String, String> {
    const NOT_DEVELOPER_ID: &str = "このアプリは Developer ID で署名されていないため、自動更新できません";
    let shown = run_stderr("codesign", &["-d".as_ref(), "--verbose=2".as_ref(), bundle.as_os_str()])
        .map_err(|e| format!("アプリの署名を読み取れません: {e}"))?;
    let team = parse_team_id(&shown).ok_or(NOT_DEVELOPER_ID)?;
    let requirement = developer_id_requirement(&team);
    let args = ["--verify".as_ref(), "-R".as_ref(), requirement.as_ref(), bundle.as_os_str()];
    run("codesign", &args).map_err(|_| NOT_DEVELOPER_ID.to_owned())?;
    Ok(team)
}

/// The `TeamIdentifier=` line of `codesign -d` output, if it is a real team ID
/// (ad-hoc signatures show `not set`).
fn parse_team_id(codesign_output: &str) -> Option<String> {
    let team = codesign_output.lines().find_map(|l| l.trim().strip_prefix("TeamIdentifier="))?.trim();
    let valid = team.len() == TEAM_ID_LEN && team.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    valid.then(|| team.to_owned())
}

/// A code requirement: signed with a Developer ID Application certificate of `team`.
fn developer_id_requirement(team: &str) -> String {
    format!("=anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] and certificate leaf[subject.OU] = \"{team}\"")
}

/// The update must carry a valid Developer ID signature from `team` (and be intact).
fn verify_signature(app: &Path, team: &str) -> Result<(), String> {
    let requirement = developer_id_requirement(team);
    let args = ["--verify".as_ref(), "--deep".as_ref(), "--strict".as_ref(), "-R".as_ref(), requirement.as_ref(), app.as_os_str()];
    run("codesign", &args).map(|_| ()).map_err(|e| format!("更新の署名を確認できません: {e}"))
}

fn verify_version(app: &Path, expected: &str) -> Result<(), String> {
    let plist = app.join("Contents/Info.plist");
    let args = ["-c".as_ref(), "Print :CFBundleShortVersionString".as_ref(), plist.as_os_str()];
    let out = run("/usr/libexec/PlistBuddy", &args).map_err(|e| format!("更新のバージョンを確認できません: {e}"))?;
    let actual = String::from_utf8_lossy(&out).trim().to_owned();
    if actual == expected { Ok(()) } else { Err(format!("更新のバージョンが一致しません（{actual} / {expected}）")) }
}

/// Moves the running bundle aside and the new one into its place, undoing the first
/// move if the second fails. The old bundle is deleted with the staging folder.
fn swap(bundle: &Path, new_app: &Path, staging: &Path) -> Result<(), String> {
    let old = staging.join("previous.app");
    std::fs::rename(bundle, &old).map_err(|e| format!("アプリを置き換えられません: {e}"))?;
    if let Err(e) = std::fs::rename(new_app, bundle) {
        let restored = std::fs::rename(&old, bundle);
        let note = if restored.is_err() { format!("（元のアプリは {} に残っています）", old.display()) } else { String::new() };
        return Err(format!("アプリを置き換えられません: {e}{note}"));
    }
    Ok(())
}

/// Starts the (new) app once this one has quit.
pub fn relaunch(bundle: &Path) -> Result<(), String> {
    Command::new("/bin/sh")
        .args(["-c", "sleep 1; /usr/bin/open \"$0\""])
        .arg(bundle)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("再起動できません: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimble_core::update::Asset;

    fn manifest(version: &str) -> Manifest {
        Manifest {
            version: version.to_owned(),
            published_at: String::new(),
            notes: String::new(),
            notes_url: String::new(),
            minimum_system_version: String::new(),
            macos_arm64: Asset { zip_url: String::new(), zip_sha256: String::new(), zip_size: 0, dmg_url: String::new() },
        }
    }

    #[test]
    fn check_results_set_status_and_messages() {
        let mut u = Updater::default();
        u.start_check(false);
        assert_eq!(u.finish_check(Ok(manifest("999.0.0"))), None);
        assert!(matches!(u.status, Status::Available(_)));

        u.dismiss();
        u.start_check(false);
        assert_eq!(u.finish_check(Ok(manifest("999.0.0"))), None);
        assert_eq!(u.status, Status::Idle, "a dismissed version is not offered again automatically");

        u.start_check(true);
        u.finish_check(Ok(manifest("999.0.0")));
        assert!(matches!(u.status, Status::Available(_)), "but a manual check shows it");

        u.start_check(true);
        assert!(u.finish_check(Ok(manifest("0.0.1"))).unwrap().unwrap().contains("最新版"));
        u.start_check(false);
        assert_eq!(u.finish_check(Err("offline".into())), None, "automatic failures are quiet");
        assert_eq!(u.status, Status::Idle);
        u.start_check(true);
        assert!(u.finish_check(Err("offline".into())).unwrap().is_err());
    }

    #[test]
    fn first_check_waits_and_then_daily() {
        let u = Updater::default();
        let start = u.started;
        assert!(u.next_check_in(start) <= FIRST_CHECK_DELAY);
        let mut u = u;
        u.last_check = Some(start);
        assert_eq!(u.next_check_in(start), CHECK_INTERVAL);
    }

    #[test]
    fn team_id_is_read_only_from_a_real_team_signature() {
        let developer_id = "Executable=/A.app/Contents/MacOS/a\nAuthority=Developer ID Application: X (A1B2C3D4E5)\nTeamIdentifier=A1B2C3D4E5\n";
        assert_eq!(parse_team_id(developer_id).as_deref(), Some("A1B2C3D4E5"));
        assert_eq!(parse_team_id("Signature=adhoc\nTeamIdentifier=not set\n"), None);
        assert_eq!(parse_team_id("Format=app bundle\n"), None);
        assert_eq!(parse_team_id("TeamIdentifier=A1B2\"C3D4E\n"), None, "nothing that could break the requirement");
    }

    #[test]
    fn requirement_names_the_team_and_developer_id() {
        let r = developer_id_requirement("A1B2C3D4E5");
        assert!(r.contains("subject.OU] = \"A1B2C3D4E5\""));
        assert!(r.contains("1.2.840.113635.100.6.1.13"));
    }

    #[test]
    fn disk_images_and_translocated_apps_cannot_update_in_place() {
        assert!(location_problem(Path::new("/Volumes/Rimble/Rimble DB Client.app")).is_some());
        assert!(location_problem(Path::new("/private/var/folders/x/AppTranslocation/y/d/Rimble DB Client.app")).is_some());
        assert!(location_problem(Path::new("/Applications/Rimble DB Client.app")).is_none());
    }

    #[test]
    fn swap_replaces_the_bundle_and_keeps_it_on_failure() {
        let dir = tempfile_dir();
        let bundle = dir.join("App.app");
        let new_app = dir.join("new/App.app");
        let staging = dir.join("staging");
        for p in [&bundle, &new_app, &staging] {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(bundle.join("v"), "old").unwrap();
        std::fs::write(new_app.join("v"), "new").unwrap();
        swap(&bundle, &new_app, &staging).unwrap();
        assert_eq!(std::fs::read_to_string(bundle.join("v")).unwrap(), "new");

        // A missing new app puts the current one back.
        std::fs::create_dir_all(dir.join("staging2")).unwrap();
        let err = swap(&bundle, &dir.join("missing.app"), &dir.join("staging2"));
        assert!(err.is_err());
        assert_eq!(std::fs::read_to_string(bundle.join("v")).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rimble-update-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
