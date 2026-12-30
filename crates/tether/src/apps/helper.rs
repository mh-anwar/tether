//! Installing adb and scrcpy: the one-click download, or the distribution's own packages.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tether_core::Service;
use tracing::{info, warn};

use super::{set, state, Phase};
use crate::exec::{download as fetch_file, is_executable, run, which};

/// The helper offered as a one-click download: scrcpy's static Linux build, which also ships adb.
/// Distros mostly package scrcpy 1.x/2.x, too old for app windows. Pinned with its checksum.
const HELPER_VERSION: &str = "v5.0.1";
const HELPER_URL: &str = "https://github.com/Genymobile/scrcpy/releases/download/v5.0.1/scrcpy-linux-x86_64-v5.0.1.tar.gz";
const HELPER_SHA256: &str = "9f969d30cc574816077edecda65719c1c70b0aee1df1ba5fa00779ac07b8fd6e";

pub(super) fn dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("tether/helpers")
        .join(format!("scrcpy-linux-x86_64-{HELPER_VERSION}"))
}

/// The ready-made scrcpy download: x86_64 only, and never inside a Flatpak, where the helpers either
/// come with the app or aren't offered.
pub(super) fn can_download() -> bool {
    cfg!(target_arch = "x86_64") && !crate::flatpak::active()
}

/// A command that installs a new enough scrcpy and adb from this system's own packages, where its
/// packages are new enough (scrcpy 3.0+). Debian and Ubuntu ship 1.x/2.x, so they get none and the
/// download is offered instead. Inside a Flatpak the helpers are bundled and host packages are out
/// of reach.
pub(super) fn install_hint() -> Option<&'static str> {
    if Path::new("/.flatpak-info").exists() {
        return None;
    }
    install_hint_for(&std::fs::read_to_string("/etc/os-release").unwrap_or_default())
}

fn install_hint_for(os_release: &str) -> Option<&'static str> {
    let field = |key: &str| -> Vec<String> {
        os_release
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .map(|v| {
                v.trim_matches('"')
                    .split_whitespace()
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut ids = field("ID=");
    ids.extend(field("ID_LIKE="));
    let has = |id: &str| ids.iter().any(|i| i == id);
    if has("arch") {
        Some("sudo pacman -S scrcpy android-tools")
    } else if has("fedora") {
        Some("sudo dnf copr enable zeno/scrcpy && sudo dnf install scrcpy android-tools")
    } else if has("opensuse-tumbleweed") {
        Some("sudo zypper install scrcpy android-tools")
    } else {
        None
    }
}

/// Downloads scrcpy's static build (with adb) into Tether's data folder, checking its checksum.
pub fn download(_svc: &Service) -> Result<Value> {
    if crate::flatpak::active() {
        bail!("This copy of Tether can't add helpers. Use the Tether app on your phone for phone apps.");
    }
    if !can_download() {
        bail!("There's no ready-made helper for this processor. Install scrcpy 3.0 or newer.");
    }
    {
        let mut s = state();
        if s.phase == Phase::Downloading {
            return Ok(json!(true));
        }
        s.phase = Phase::Downloading;
        s.error = None;
    }
    tokio::spawn(async move {
        match fetch_helper().await {
            Ok(()) => set(Phase::Idle, None),
            Err(e) => {
                warn!("helper download: {e:#}");
                set(Phase::Idle, Some(format!("The download didn't work: {e}")));
            }
        }
    });
    Ok(json!(true))
}

async fn fetch_helper() -> Result<()> {
    let dest = dir();
    let parent = dest.parent().ok_or_else(|| anyhow!("no data folder"))?;
    std::fs::create_dir_all(parent)?;
    let archive = parent.join(format!("scrcpy-{HELPER_VERSION}.tar.gz.part"));
    if let Err(e) = fetch_file(HELPER_URL, &archive, Duration::from_secs(600)).await {
        let _ = std::fs::remove_file(&archive);
        return Err(e);
    }
    let bytes = std::fs::read(&archive)?;
    if hex::encode(Sha256::digest(&bytes)) != HELPER_SHA256 {
        let _ = std::fs::remove_file(&archive);
        bail!("the file was damaged on the way");
    }
    let tar = which("tar").ok_or_else(|| anyhow!("tar isn't installed"))?;
    let (ok, out) = run(
        &tar,
        &[
            "-xzf",
            &archive.to_string_lossy(),
            "-C",
            &parent.to_string_lossy(),
        ],
        Duration::from_secs(120),
    )
    .await?;
    let _ = std::fs::remove_file(&archive);
    if !ok || !is_executable(&dest.join("scrcpy")) {
        bail!("unpacking failed: {}", out.trim());
    }
    info!("helper installed in {}", dest.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_hints() {
        let arch = "NAME=\"EndeavourOS\"\nID=endeavouros\nID_LIKE=arch\n";
        assert_eq!(
            install_hint_for(arch),
            Some("sudo pacman -S scrcpy android-tools")
        );
        assert!(install_hint_for("ID=fedora\nVERSION_ID=41\n").is_some_and(|h| h.contains("dnf")));
        assert!(
            install_hint_for("ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n")
                .is_some_and(|h| h.contains("zypper"))
        );
        assert_eq!(install_hint_for("ID=ubuntu\nID_LIKE=debian\n"), None);
        assert_eq!(install_hint_for(""), None);
    }
}
