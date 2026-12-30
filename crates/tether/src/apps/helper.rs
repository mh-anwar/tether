//! Installing adb and scrcpy: the one-click download, or the distribution's own packages.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use tether_core::Service;
use tracing::{info, warn};

use super::{set, state, Phase};
use crate::exec::{download as download_file, is_executable, unpack, work_dir};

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
    let work = work_dir(parent)?;
    let archive = work.join("scrcpy.tar.gz");
    let name = dest.file_name().ok_or_else(|| anyhow!("no folder name"))?;
    let fresh = work.join(name);
    let result = async {
        download_file(
            HELPER_URL,
            &archive,
            HELPER_SHA256,
            Duration::from_secs(600),
        )
        .await?;
        unpack(&archive, &work).await?;
        for prog in ["scrcpy", "adb"] {
            if !is_executable(&fresh.join(prog)) {
                bail!("the download is missing {prog}");
            }
        }
        // Save just the version we are replacing. Other installs may still be running.
        let backup = parent.join(format!(".scrcpy-{}", uuid::Uuid::new_v4()));
        let replacing = dest.try_exists()?;
        if replacing {
            std::fs::rename(&dest, &backup)?;
        }
        if let Err(e) = std::fs::rename(&fresh, &dest) {
            if replacing {
                std::fs::rename(&backup, &dest)?;
            }
            return Err(e.into());
        }
        if replacing {
            let _ = std::fs::remove_dir_all(backup);
        }
        info!("helper installed in {}", dest.display());
        Ok(())
    }
    .await;
    let _ = std::fs::remove_dir_all(&work);
    result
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
