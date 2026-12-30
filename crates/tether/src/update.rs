//! Updates from the project's GitHub releases.
//!
//! The background service checks once a day. Installs Tether can replace by itself (the no-admin
//! `install.sh` folder and AppImages) download the new version, check it against the release's
//! `SHA256SUMS`, and swap the files in place; the new version runs after a restart, which the window
//! offers. `.deb` and `.rpm` installs need the admin password, so on request the installer is saved to
//! Downloads and opened. A Flatpak from Flathub or from our own Flatpak repository updates from the
//! store; a `.flatpak` bundle has no remote, so it is pointed at the releases page. Builds from a
//! source tree never update. A private repository answers 404, which reads as "no update".

use std::{
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::{info, warn};

use crate::exec::{download, fetch_text, is_executable, run, shell_quote, unpack, which, work_dir};

pub const DEFAULT_URL: &str = "https://api.github.com/repos/mh-anwar/tether/releases/latest";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const TARBALL: &str = "tether-linux-x86_64.tar.gz";
const SUMS: &str = "SHA256SUMS";
const FIRST_CHECK: Duration = Duration::from_secs(90);
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// How this copy of Tether was installed, which decides how it updates.
#[derive(Debug, Clone, PartialEq)]
enum Kind {
    /// Built from source, still in cargo's target folder: never updates.
    Dev,
    /// Flatpak installed from Flathub: the store updates it.
    Store,
    AppImage(PathBuf),
    /// `install.sh` or any folder this user can write: `tether` and `tether-app` side by side.
    Folder(PathBuf),
    Deb,
    Rpm,
    /// Somewhere we can't write and no known package manager: point at the download page.
    Other,
}

impl Kind {
    fn name(&self) -> &'static str {
        match self {
            Kind::Dev => "dev",
            Kind::Store => "store",
            Kind::AppImage(_) => "appimage",
            Kind::Folder(_) => "folder",
            Kind::Deb => "deb",
            Kind::Rpm => "rpm",
            Kind::Other => "other",
        }
    }

    /// Replaces its own files, so updating needs no password and can happen in the background.
    fn self_updates(&self) -> bool {
        matches!(self, Kind::AppImage(_) | Kind::Folder(_))
    }

    /// The release file this install updates from.
    fn asset_matches(&self, name: &str) -> bool {
        match self {
            Kind::AppImage(_) => name.ends_with(".AppImage"),
            Kind::Folder(_) => name == TARBALL,
            Kind::Deb => name.ends_with(".deb"),
            Kind::Rpm => name.ends_with(".rpm"),
            _ => false,
        }
    }
}

/// The running binary's path. Linux appends " (deleted)" once an update has replaced the file.
pub fn exe_path() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?;
    let s = p.to_string_lossy();
    Some(match s.strip_suffix(" (deleted)") {
        Some(s) => PathBuf::from(s),
        None => p,
    })
}

/// The AppImage this copy runs from. `APPIMAGE` alone isn't proof: every program started from
/// inside any AppImage inherits it (a terminal in an editor shipped as an AppImage), and trusting it
/// there made updates overwrite that other AppImage and start-at-login run it. The running binary
/// must also sit inside that AppImage's mount, which its runtime names in `APPDIR`.
pub fn own_appimage() -> Option<PathBuf> {
    appimage_of(
        &exe_path()?,
        std::env::var_os("APPIMAGE"),
        std::env::var_os("APPDIR"),
    )
}

fn appimage_of(
    exe: &Path,
    image: Option<std::ffi::OsString>,
    appdir: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let image = image.filter(|a| !a.is_empty())?;
    let appdir = PathBuf::from(appdir.filter(|a| !a.is_empty())?);
    // The exe path is resolved (/proc/self/exe); APPDIR may not be.
    let mount = std::fs::canonicalize(&appdir).unwrap_or(appdir);
    exe.starts_with(&mount).then(|| PathBuf::from(image))
}

/// `flatpak`: inside a Flatpak, whether a store updates it.
fn detect(exe: &Path, appimage: Option<PathBuf>, flatpak: Option<bool>) -> Kind {
    match flatpak {
        Some(true) => return Kind::Store,
        Some(false) => return Kind::Other,
        None => {}
    }
    if let Some(a) = appimage {
        return Kind::AppImage(a);
    }
    let s = exe.to_string_lossy();
    let Some(dir) = exe.parent() else {
        return Kind::Other;
    };
    // The folder can have any name (`CARGO_TARGET_DIR`); cargo's own files in it tell.
    if s.contains("/target/debug/")
        || s.contains("/target/release/")
        || dir.join(".fingerprint").is_dir()
        || dir.join(".cargo-lock").exists()
    {
        return Kind::Dev;
    }
    if (s.starts_with("/usr/") && !s.starts_with("/usr/local/")) || s.starts_with("/opt/") {
        if which("dpkg").is_some() && Path::new("/var/lib/dpkg/status").exists() {
            return Kind::Deb;
        }
        if which("rpm").is_some() {
            return Kind::Rpm;
        }
        return Kind::Other;
    }
    if writable(dir) {
        Kind::Folder(dir.to_path_buf())
    } else {
        Kind::Other
    }
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".tether-write-test-{}", uuid::Uuid::new_v4()));
    if std::fs::File::create_new(&probe).is_err() {
        return false;
    }
    std::fs::remove_file(probe).is_ok()
}

/// This install, looked at once: where it runs from doesn't change while it runs, and the window
/// asks for the status every second or so during an update.
fn kind() -> &'static Kind {
    static KIND: LazyLock<Kind> = LazyLock::new(|| {
        let exe = exe_path().unwrap_or_default();
        let flatpak = crate::flatpak::active().then(crate::flatpak::store_updates);
        detect(&exe, own_appimage(), flatpak)
    });
    &KIND
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Idle,
    Checking,
    Downloading,
    /// New files are in place; a restart runs them.
    Ready,
    /// A package installer was saved and opened; the owner finishes it.
    Installer,
}

struct State {
    url: String,
    auto: bool,
    phase: Phase,
    error: Option<String>,
    latest: Option<Release>,
    /// The last check reached the server but it had no release to show (a private repository).
    no_releases: bool,
    /// Where a package installer was saved.
    installer: Option<PathBuf>,
    /// The version whose files are in place, waiting for a restart.
    installed: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    url: String::new(),
    auto: true,
    phase: Phase::Idle,
    error: None,
    latest: None,
    no_releases: false,
    installer: None,
    installed: None,
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

impl Release {
    fn version(&self) -> &str {
        self.tag_name.trim_start_matches('v')
    }

    fn asset(&self, pick: impl Fn(&str) -> bool) -> Option<&Asset> {
        self.assets.iter().find(|a| pick(&a.name))
    }
}

/// "1.2.3" (a "-beta" style suffix is ignored) as numbers, for comparing.
fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let core = v.trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u32>().ok());
    Some((
        parts.next()??,
        parts.next().flatten().unwrap_or(0),
        parts.next().flatten().unwrap_or(0),
    ))
}

/// Whether `latest` still has to be installed, given the version already put in place.
fn needs_install(latest: &str, installed: Option<&str>) -> bool {
    installed.is_none_or(|v| is_newer(latest, v))
}

fn is_newer(latest: &str, current: &str) -> bool {
    matches!((parse_version(latest), parse_version(current)), (Some(l), Some(c)) if l > c)
}

/// The hash for `file` in a `sha256sum` listing ("<hex>  <name>", or "<hex> *<name>").
fn sum_for<'a>(sums: &'a str, file: &str) -> Option<&'a str> {
    sums.lines().find_map(|l| {
        let (hash, name) = l.trim().split_once(char::is_whitespace)?;
        (name.trim().trim_start_matches('*') == file && hash.len() == 64).then_some(hash)
    })
}

/// Called once by the daemon: remembers the settings and checks now and then from then on.
pub fn start(url: Option<String>, auto: bool) {
    {
        let mut s = state();
        s.url = url.unwrap_or_else(|| DEFAULT_URL.to_string());
        s.auto = auto;
    }
    if matches!(kind(), Kind::Dev | Kind::Store) {
        return;
    }
    tokio::spawn(async {
        tokio::time::sleep(FIRST_CHECK).await;
        loop {
            let auto = state().auto;
            if let Err(e) = check(auto).await {
                warn!("update check: {e:#}");
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

/// Settings screen: install new versions by themselves, or only offer them.
pub fn set_auto(auto: bool) {
    state().auto = auto;
}

pub fn status() -> Value {
    let k = kind();
    let s = state();
    let latest = s.latest.as_ref().filter(|r| is_newer(r.version(), CURRENT));
    json!({
        "current": CURRENT,
        "latest": latest.map(|r| r.version()),
        "page": latest.map(|r| r.html_url.clone()),
        "kind": k.name(),
        "selfUpdates": k.self_updates(),
        "phase": s.phase,
        "error": s.error,
        "noReleases": s.no_releases,
        "installer": s.installer.as_ref().map(|p| p.to_string_lossy().into_owned()),
        "installCommand": s.installer.as_ref().map(|p| install_command(k, p, which("zypper").is_some())),
    })
}

fn install_command(k: &Kind, file: &Path, zypper: bool) -> String {
    let f = shell_quote(&file.to_string_lossy());
    match k {
        Kind::Rpm if zypper => format!("sudo zypper install {f}"),
        Kind::Rpm => format!("sudo dnf install {f}"),
        _ => format!("sudo apt install {f}"),
    }
}

/// Looks for a newer release; with `install`, also installs it when this kind of install can update
/// itself. Returns the status.
pub async fn check(install: bool) -> Result<Value> {
    let (url, before) = {
        let mut s = state();
        if matches!(s.phase, Phase::Checking | Phase::Downloading) {
            drop(s);
            return Ok(status());
        }
        let before = s.phase;
        s.phase = Phase::Checking;
        s.error = None;
        (s.url.clone(), before)
    };
    let result = fetch_release(&url).await;
    let newer = {
        let mut s = state();
        s.phase = before;
        s.no_releases = matches!(result, Ok(None));
        match result {
            Ok(Some(r)) => {
                let newer = is_newer(r.version(), CURRENT);
                if newer {
                    info!("update: {} is out (running {CURRENT})", r.version());
                }
                // A pending restart or installer only applies to that particular release.
                if s.latest
                    .as_ref()
                    .is_some_and(|old| old.version() != r.version())
                {
                    s.phase = Phase::Idle;
                    s.installer = None;
                }
                s.latest = Some(r);
                newer
            }
            Ok(None) => {
                if before == Phase::Idle {
                    s.latest = None;
                }
                false
            }
            Err(e) => {
                s.error = Some(format!("Couldn't check for updates: {e}"));
                false
            }
        }
    };
    if newer && install && kind().self_updates() {
        let _ = self::install().await;
    }
    Ok(status())
}

async fn fetch_release(url: &str) -> Result<Option<Release>> {
    let Some(text) = fetch_text(url, Duration::from_secs(30)).await? else {
        return Ok(None);
    };
    Ok(Some(
        serde_json::from_str(&text).context("reading the release list")?,
    ))
}

/// Installs the newest release, or for packages saves and opens its installer.
pub async fn install() -> Result<Value> {
    let k = kind();
    let release = {
        let mut s = state();
        if s.phase == Phase::Checking {
            bail!("Tether is still checking for updates.");
        }
        if s.phase == Phase::Downloading {
            drop(s);
            return Ok(status());
        }
        let Some(r) = s.latest.clone().filter(|r| is_newer(r.version(), CURRENT)) else {
            bail!("Tether is up to date.");
        };
        // Already in place and waiting for a restart: the daily check used to download and swap
        // the same release again every day until then.
        if !needs_install(r.version(), s.installed.as_deref()) {
            if s.installed.as_deref() != Some(r.version()) {
                bail!("A newer release is already installed. Restart Tether to use it.");
            }
            s.phase = Phase::Ready;
            drop(s);
            return Ok(status());
        }
        s.phase = Phase::Downloading;
        s.error = None;
        s.installer = None;
        r
    };
    let result = install_release(k, &release).await;
    let mut s = state();
    match result {
        Ok(Some(installer)) => {
            s.installer = Some(installer);
            s.phase = Phase::Installer;
        }
        Ok(None) => {
            info!(
                "update: {} installed; it runs after a restart",
                release.version()
            );
            s.phase = Phase::Ready;
            s.installed = Some(release.version().to_string());
        }
        Err(e) => {
            warn!("update: {e:#}");
            s.phase = Phase::Idle;
            s.error = Some(format!("Couldn't update: {e}"));
            return Err(e);
        }
    }
    drop(s);
    Ok(status())
}

/// Some(path) when an installer was saved for the owner to finish, None when the files were replaced.
async fn install_release(k: &Kind, r: &Release) -> Result<Option<PathBuf>> {
    let asset = r
        .asset(|n| k.asset_matches(n))
        .ok_or_else(|| anyhow!("this release has no download for this kind of install"))?;
    // The name comes from the release server and becomes a path in the data and Downloads folders.
    if !plain_file_name(&asset.name) {
        bail!("the release names its download oddly ({:?})", asset.name);
    }
    let sums_asset = r
        .asset(|n| n == SUMS)
        .ok_or_else(|| anyhow!("this release has no checksums, so it can't be verified"))?;
    let sums = fetch_text(&sums_asset.browser_download_url, Duration::from_secs(30))
        .await?
        .ok_or_else(|| anyhow!("check the internet connection"))?;
    let want = sum_for(&sums, &asset.name)
        .ok_or_else(|| anyhow!("the checksum list doesn't cover {}", asset.name))?;

    let data = dirs::data_dir().ok_or_else(|| anyhow!("no data folder"))?;
    let work = work_dir(&data.join("tether/update"))?;
    let result = async {
        let file = work.join(&asset.name);
        let limit = Duration::from_secs(900);
        download(&asset.browser_download_url, &file, want, limit).await?;
        match k {
            Kind::AppImage(target) => {
                replace(vec![(file, target.clone())], &["--tether", "--version"]).await?;
                Ok(None)
            }
            Kind::Folder(dir) => {
                replace_folder(&file, &work, dir).await?;
                Ok(None)
            }
            Kind::Deb | Kind::Rpm => {
                let dir = downloads_dir();
                let dest =
                    tokio::task::spawn_blocking(move || save_installer(&file, &dir)).await??;
                open_installer(&dest);
                Ok(Some(dest))
            }
            _ => Err(anyhow!("this copy of Tether can't update itself")),
        }
    }
    .await;
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// A single file name, safe to join onto a folder: no separators, not `..`, not hidden.
fn plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

/// Never follow a pre-existing destination or truncate somebody else's file.
fn copy_new(src: &Path, dest: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut input = std::fs::File::open(src)?;
    let mut output = std::fs::File::create_new(dest)?;
    std::io::copy(&mut input, &mut output)
        .and_then(|_| output.set_permissions(std::fs::Permissions::from_mode(mode)))
        .and_then(|_| output.sync_all())
        .inspect_err(|_| {
            let _ = std::fs::remove_file(dest);
        })
}

fn save_installer(file: &Path, dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow!("no installer name"))?;
    let (stem, ext) = name
        .rsplit_once('.')
        .ok_or_else(|| anyhow!("no installer extension"))?;
    let mut dest = dir.join(name);
    for n in 1..=1000 {
        match copy_new(file, &dest, 0o644) {
            Ok(()) => return Ok(dest),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                dest = dir.join(format!("{stem} ({n}).{ext}"));
            }
            Err(e) => return Err(e.into()),
        }
    }
    bail!("there are too many copies of {name} in Downloads")
}

/// Stage both programs on the destination file system, then check each new program before
/// replacing either. The running copies keep the old files until they exit.
async fn replace(files: Vec<(PathBuf, PathBuf)>, check: &[&str]) -> Result<()> {
    let dir = files
        .first()
        .and_then(|(_, target)| target.parent())
        .ok_or_else(|| anyhow!("no Tether installation to update"))?;
    let work = work_dir(dir)?;
    let result = async {
        let staging = work.clone();
        let staged = tokio::task::spawn_blocking(move || {
            let mut staged = Vec::new();
            for (i, (new, target)) in files.into_iter().enumerate() {
                let tmp = staging.join(i.to_string());
                copy_new(&new, &tmp, 0o755)
                    .with_context(|| format!("staging {}", target.display()))?;
                staged.push((tmp, target));
            }
            Ok::<_, anyhow::Error>(staged)
        })
        .await??;
        for (program, _) in &staged {
            starts(program, check).await?;
        }
        tokio::task::spawn_blocking(move || swap_in(&staged)).await?
    }
    .await;
    let _ = std::fs::remove_dir_all(work);
    result
}

/// Runs the new version once before it replaces the old one: a build this computer can't run (an
/// older C library, say) would leave no working Tether, not even to update again.
async fn starts(prog: &Path, args: &[&str]) -> Result<()> {
    let mut tries = 0;
    loop {
        match run(prog, args, Duration::from_secs(60)).await {
            Ok((true, _)) => return Ok(()),
            // Another program started in the same moment can still hold the copy open for writing.
            Err(e)
                if tries < 10
                    && e.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::ExecutableFileBusy) =>
            {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Ok((false, said)) => {
                warn!("update: the new version doesn't start: {}", said.trim());
                bail!("the new version doesn't start on this computer; the old one stays");
            }
            Err(e) => {
                warn!("update: the new version doesn't start: {e:#}");
                bail!("the new version doesn't start on this computer; the old one stays");
            }
        }
    }
}

/// Renames the staged files over their targets. When one fails, those already swapped go back: the
/// service and the window speak the same version of the socket API.
fn swap_in(staged: &[(PathBuf, PathBuf)]) -> Result<()> {
    let mut swapped: Vec<(PathBuf, &Path)> = Vec::new();
    for (tmp, target) in staged {
        let one = || -> Result<PathBuf> {
            // Outside the staging directory so a failed rollback keeps the backup.
            let old = target.with_file_name(format!(".tether-backup-{}", uuid::Uuid::new_v4()));
            std::fs::hard_link(target, &old).or_else(|_| copy_new(target, &old, 0o755))?;
            std::fs::rename(tmp, target).inspect_err(|_| {
                let _ = std::fs::remove_file(&old);
            })?;
            Ok(old)
        };
        match one() {
            Ok(old) => swapped.push((old, target)),
            Err(e) => {
                for (old, target) in &swapped {
                    if let Err(e) = std::fs::rename(old, target) {
                        warn!(
                            "update: restoring {} from {}: {e}",
                            target.display(),
                            old.display()
                        );
                    }
                }
                return Err(e).with_context(|| format!("replacing {}", target.display()));
            }
        }
    }
    for (old, _) in &swapped {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

async fn replace_folder(tarball: &Path, work: &Path, dir: &Path) -> Result<()> {
    let out = work.join("unpacked");
    unpack(tarball, &out).await?;
    let src = out.join("tether-linux-x86_64");
    // Both first checked, so a broken archive can't leave a new daemon next to an old window.
    for bin in ["tether", "tether-app"] {
        if !is_executable(&src.join(bin)) {
            bail!("the download is missing {bin}");
        }
    }
    let mut files = vec![(src.join("tether"), dir.join("tether"))];
    // A folder with only the command keeps only the command.
    if dir.join("tether-app").try_exists()? {
        files.push((src.join("tether-app"), dir.join("tether-app")));
    }
    replace(files, &["--version"]).await
}

fn downloads_dir() -> PathBuf {
    crate::config::Config::load()
        .ok()
        .map(|c| c.core().downloads_dir)
        .unwrap_or_else(std::env::temp_dir)
}

/// Opens the saved package with the desktop's software installer, where there is one.
fn open_installer(file: &Path) {
    if let Some(open) = which("xdg-open") {
        let _ = crate::exec::spawn_detached(std::process::Command::new(open).arg(file));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v0.3.0", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("v0.1.9", "0.2.0"));
        assert!(!is_newer("nightly", "0.2.0"));
        assert_eq!(parse_version("v1.2.3-beta.1"), Some((1, 2, 3)));
    }

    #[test]
    fn a_release_already_in_place_is_not_installed_again() {
        assert!(needs_install("1.3.0", None));
        assert!(!needs_install("1.3.0", Some("1.3.0")));
        assert!(needs_install("1.4.0", Some("1.3.0")));
    }

    #[test]
    fn checksums() {
        let h = "a".repeat(64);
        let sums = format!(
            "{h}  Tether_0.3.0_amd64.deb\n{}  {TARBALL}\n",
            "b".repeat(64)
        );
        assert_eq!(sum_for(&sums, "Tether_0.3.0_amd64.deb"), Some(h.as_str()));
        assert_eq!(sum_for(&sums, TARBALL), Some("b".repeat(64).as_str()));
        assert_eq!(sum_for(&sums, "other"), None);
        assert_eq!(sum_for(&format!("{h} *x.rpm"), "x.rpm"), Some(h.as_str()));
        assert_eq!(sum_for("short  x.rpm", "x.rpm"), None);
    }

    #[test]
    fn kinds() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(detect(&p("/app/bin/tether"), None, Some(true)), Kind::Store);
        assert_eq!(
            detect(&p("/app/bin/tether"), None, Some(false)),
            Kind::Other
        );
        assert_eq!(
            detect(
                &p("/tmp/.mount_x/usr/bin/tether"),
                Some(p("/home/a/T.AppImage")),
                None
            ),
            Kind::AppImage(p("/home/a/T.AppImage"))
        );
        assert_eq!(
            detect(&p("/src/t/target/debug/tether"), None, None),
            Kind::Dev
        );
        let dir = std::env::temp_dir().join(format!("tether-kind-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("tether");
        assert_eq!(detect(&exe, None, None), Kind::Folder(dir.clone()));
        // A build in a target folder of another name (CARGO_TARGET_DIR).
        std::fs::write(dir.join(".cargo-lock"), "").unwrap();
        assert_eq!(detect(&exe, None, None), Kind::Dev);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(Kind::Folder(p("/x")).asset_matches(TARBALL));
        assert!(!Kind::Folder(p("/x")).asset_matches("Tether_0.3.0_amd64.deb"));
        assert!(Kind::Deb.asset_matches("Tether_0.3.0_amd64.deb"));
        assert!(Kind::AppImage(p("/x")).asset_matches("Tether_0.3.0_amd64.AppImage"));
    }

    #[tokio::test]
    async fn an_update_replaces_both_programs_or_neither() {
        assert!(replace(Vec::new(), &["--version"]).await.is_err());
        let base = std::env::temp_dir().join(format!("tether-swap-{}", uuid::Uuid::new_v4()));
        let (src, dir) = (base.join("new"), base.join("installed"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let files = || {
            ["tether", "tether-app"]
                .map(|b| (src.join(b), dir.join(b)))
                .to_vec()
        };
        let read = |b: &str| std::fs::read_to_string(dir.join(b)).unwrap();
        let hidden = || {
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with('.'))
                .collect::<Vec<_>>()
        };
        let good = "#!/bin/sh\nexit 0\n";
        for bin in ["tether", "tether-app"] {
            std::fs::write(dir.join(bin), "old").unwrap();
        }

        // The new window can't be read: the second copy fails.
        std::fs::write(src.join("tether"), good).unwrap();
        std::fs::create_dir(src.join("tether-app")).unwrap();
        assert!(replace(files(), &["--version"]).await.is_err());
        assert_eq!(
            (read("tether"), read("tether-app")),
            ("old".into(), "old".into())
        );
        assert!(hidden().is_empty(), "{:?}", hidden());

        // The new version doesn't run here.
        std::fs::remove_dir(src.join("tether-app")).unwrap();
        std::fs::write(src.join("tether-app"), good).unwrap();
        std::fs::write(src.join("tether"), "#!/bin/sh\nexit 127\n").unwrap();
        let e = replace(files(), &["--version"]).await.unwrap_err();
        assert!(e.to_string().contains("doesn't start"), "{e}");
        assert_eq!(
            (read("tether"), read("tether-app")),
            ("old".into(), "old".into())
        );
        assert!(hidden().is_empty(), "{:?}", hidden());

        // The new daemon works, but the new window cannot start on this system.
        std::fs::write(src.join("tether"), good).unwrap();
        std::fs::write(src.join("tether-app"), "#!/bin/sh\nexit 127\n").unwrap();
        assert!(replace(files(), &["--version"]).await.is_err());
        assert_eq!(read("tether"), "old");
        assert_eq!(read("tether-app"), "old");
        std::fs::write(src.join("tether-app"), good).unwrap();

        // The second swap fails after the first went through: the first goes back.
        std::fs::remove_file(dir.join("tether-app")).unwrap();
        std::fs::create_dir(dir.join("tether-app")).unwrap();
        assert!(replace(files(), &["--version"]).await.is_err());
        assert_eq!(read("tether"), "old");
        assert!(hidden().is_empty(), "{:?}", hidden());

        std::fs::remove_dir(dir.join("tether-app")).unwrap();
        std::fs::write(dir.join("tether-app"), "old").unwrap();
        // An unrelated file at the old staging path must stay untouched.
        std::fs::write(dir.join(".tether.new"), "unrelated").unwrap();
        replace(files(), &["--version"]).await.unwrap();
        assert_eq!(read(".tether.new"), "unrelated");
        std::fs::remove_file(dir.join(".tether.new")).unwrap();
        assert_eq!(
            (read("tether"), read("tether-app")),
            (good.into(), good.into())
        );
        assert!(hidden().is_empty(), "{:?}", hidden());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn saving_an_installer_keeps_existing_downloads() {
        let dir = work_dir(&std::env::temp_dir()).unwrap();
        let source = dir.join("Tether.deb");
        let downloads = dir.join("Downloads");
        std::fs::write(&source, "old").unwrap();
        let first = save_installer(&source, &downloads).unwrap();
        std::fs::write(&source, "new").unwrap();
        let second = save_installer(&source, &downloads).unwrap();
        assert_eq!(std::fs::read_to_string(first).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(second).unwrap(), "new");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn download_names_stay_in_their_folder() {
        assert!(!plain_file_name("../../.bashrc.deb"));
        assert!(!plain_file_name(".hidden.AppImage"));
        assert!(!plain_file_name("line\nbreak.deb"));
        assert!(plain_file_name("Tether_0.3.0_amd64.deb"));
    }

    #[test]
    fn install_commands_fit_the_system_and_quote_the_path() {
        let deb = Path::new("/home/a/Down loads/it's/T.deb");
        assert_eq!(
            install_command(&Kind::Deb, deb, false),
            r"sudo apt install '/home/a/Down loads/it'\''s/T.deb'"
        );
        let rpm = Path::new("/home/a/T.rpm");
        assert_eq!(
            install_command(&Kind::Rpm, rpm, false),
            "sudo dnf install /home/a/T.rpm"
        );
        assert_eq!(
            install_command(&Kind::Rpm, rpm, true),
            "sudo zypper install /home/a/T.rpm"
        );
    }

    #[test]
    fn only_our_own_appimage_counts() {
        let os = |s: &str| Some(std::ffi::OsString::from(s));
        let mount = "/nonexistent/.mount_TetherAb";
        let ours = Path::new("/nonexistent/.mount_TetherAb/usr/bin/tether");
        assert_eq!(
            appimage_of(ours, os("/home/a/Tether.AppImage"), os(mount)),
            Some(PathBuf::from("/home/a/Tether.AppImage"))
        );
        // Started from a terminal inside another AppImage: both variables are inherited.
        let installed = Path::new("/home/a/.local/bin/tether");
        assert_eq!(
            appimage_of(
                installed,
                os("/home/a/Editor.AppImage"),
                os("/nonexistent/.mount_EditorX")
            ),
            None
        );
        assert_eq!(appimage_of(ours, os("/home/a/Tether.AppImage"), None), None);
        assert_eq!(appimage_of(ours, os(""), os(mount)), None);
    }

    #[test]
    fn release_json() {
        let r: Release = serde_json::from_str(
            r#"{"tag_name":"v0.3.0","html_url":"https://example.org/r","assets":[
                {"name":"SHA256SUMS","browser_download_url":"https://example.org/s"}]}"#,
        )
        .unwrap();
        assert_eq!(r.version(), "0.3.0");
        assert!(r.asset(|n| n == SUMS).is_some());
    }
}
