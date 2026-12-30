//! Phone apps in the desktop's own app menu.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use super::valid_package;

fn dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("applications"))
}

fn file(package: &str) -> Option<PathBuf> {
    dir().map(|d| d.join(format!("tether-app-{package}.desktop")))
}

/// Packages name their icon differently (deb, AppImage, tarball), so entries carry their own.
fn default_icon() -> Result<PathBuf> {
    let icon = dirs::data_dir()
        .map(|d| d.join("tether/menu-icon.png"))
        .ok_or_else(|| anyhow!("no data folder"))?;
    if !icon.exists() {
        if let Some(dir) = icon.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&icon, include_bytes!("../../../tether-app/icons/icon.png"))?;
    }
    Ok(icon)
}

fn entry(package: &str, name: &str, icon: &Path) -> Result<String> {
    let (prog, pre) = crate::autostart::cli_command()?;
    if prog.contains(['\n', '\r']) {
        bail!("Tether's path contains a line break; move it somewhere else first.");
    }
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let mut exec = vec![crate::autostart::quote_desktop(&prog)];
    exec.extend(pre.iter().map(|a| a.to_string()));
    exec.extend(["apps".to_string(), package.to_string()]);
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName={name}\nComment={name} on your phone, opened by Tether\n\
         Exec={}\nIcon={}\nCategories=Network;\nStartupNotify=false\nX-Tether-Package={package}\n",
        exec.join(" "),
        icon.display()
    ))
}

/// Packages that have an entry in the app menu.
pub fn entries() -> Value {
    let mut out = vec![];
    if let Some(Ok(rd)) = dir().map(std::fs::read_dir) {
        for e in rd.flatten() {
            let f = e.file_name().to_string_lossy().into_owned();
            if let Some(pkg) = f
                .strip_prefix("tether-app-")
                .and_then(|r| r.strip_suffix(".desktop"))
            {
                out.push(pkg.to_string());
            }
        }
    }
    json!(out)
}

/// The app's own icon for its menu entry: copied out of the notification-icon cache (which is
/// pruned) into a per-app file. Only files from that cache are accepted.
fn app_icon_copy(package: &str, from: &str) -> Option<PathBuf> {
    let data = dirs::data_dir()?.join("tether");
    let from = std::fs::canonicalize(from).ok()?;
    if !from.starts_with(std::fs::canonicalize(data.join("icons")).ok()?) {
        return None;
    }
    let to = data.join("menu-icons").join(format!("{package}.png"));
    std::fs::create_dir_all(to.parent()?).ok()?;
    std::fs::copy(&from, &to).ok()?;
    Some(to)
}

pub fn set(package: &str, name: &str, icon: Option<&str>, on: bool) -> Result<Value> {
    if !valid_package(package) {
        bail!("not an app package name");
    }
    let path = file(package).ok_or_else(|| anyhow!("no data folder"))?;
    if crate::flatpak::active() {
        return set_portal(package, name, icon, on, &path);
    }
    if on {
        std::fs::create_dir_all(path.parent().ok_or_else(|| anyhow!("no data folder"))?)?;
        let icon = match icon.and_then(|i| app_icon_copy(package, i)) {
            Some(i) => i,
            None => default_icon()?,
        };
        std::fs::write(&path, entry(package, name, &icon)?)?;
    } else {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(json!(true))
}

/// The Flatpak's applications folder is private, so the entry the desktop sees goes through the
/// Dynamic Launcher portal (flatpak.rs), which asks the user first. A copy in the private folder
/// records the pin, so `entries` lists it like any other.
fn set_portal(
    package: &str,
    name: &str,
    icon: Option<&str>,
    on: bool,
    record: &Path,
) -> Result<Value> {
    let id = crate::flatpak::launcher_id(package)?;
    if on {
        let icon_png = match icon.and_then(|i| app_icon_copy(package, i)) {
            Some(i) => std::fs::read(i)?,
            None => include_bytes!("../../../tether-app/icons/icon.png").to_vec(),
        };
        let entry = portal_entry(package, name);
        let (id2, name2) = (id.clone(), name.to_string());
        crate::flatpak::block_on(async move {
            crate::flatpak::launcher_install(&id2, &name2, icon_png, &entry).await
        })?;
        std::fs::create_dir_all(record.parent().ok_or_else(|| anyhow!("no data folder"))?)?;
        std::fs::write(record, portal_entry(package, name))?;
    } else {
        crate::flatpak::block_on(async move { crate::flatpak::launcher_uninstall(&id).await })?;
        match std::fs::remove_file(record) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(json!(true))
}

/// No Icon: the portal stores the icon it showed the user and adds its own Icon line. Exec names the
/// command inside the sandbox; the portal turns it into `flatpak run --command=tether <app id> ...`.
fn portal_entry(package: &str, name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\nComment={name} on your phone, opened by Tether\n\
         Exec=tether apps {package}\nCategories=Network;\nStartupNotify=false\nX-Tether-Package={package}\n"
    )
}

/// Rewrites existing entries so they point at this copy of Tether (an AppImage may have moved), and
/// hides them from the desktop's app menu while Phone apps is turned off in Settings > Features (they
/// come back unchanged when it is turned on again).
pub fn refresh(shown: bool) {
    // Portal entries run the sandbox's own tether, which never moves.
    if crate::flatpak::active() {
        return;
    }
    let Some(Ok(rd)) = dir().map(std::fs::read_dir) else {
        return;
    };
    for e in rd.flatten() {
        let f = e.file_name().to_string_lossy().into_owned();
        let Some(pkg) = f
            .strip_prefix("tether-app-")
            .and_then(|r| r.strip_suffix(".desktop"))
        else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(e.path()) else {
            continue;
        };
        let name = text
            .lines()
            .find_map(|l| l.strip_prefix("Name="))
            .unwrap_or(pkg)
            .to_string();
        let icon = match text.lines().find_map(|l| l.strip_prefix("Icon=")) {
            Some(i) if Path::new(i).exists() => PathBuf::from(i),
            _ => match default_icon() {
                Ok(i) => i,
                Err(_) => return,
            },
        };
        if valid_package(pkg) {
            if let Ok(entry) = entry(pkg, &name, &icon).map(|e| shown_in_menu(e, shown)) {
                if entry != text {
                    let _ = std::fs::write(e.path(), entry);
                }
            }
        }
    }
}

/// `NoDisplay` keeps the file (and the user's choice of apps) but leaves it out of the app menu.
fn shown_in_menu(mut entry: String, shown: bool) -> String {
    if !shown {
        entry.push_str("NoDisplay=true\n");
    }
    entry
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_menu_entry_runs_the_sandbox_command() {
        let entry = portal_entry("com.example.maps", "Maps\nX");
        assert!(entry.contains("\nExec=tether apps com.example.maps\n"));
        assert!(entry.contains("\nName=MapsX\n"));
        assert!(!entry.contains("Icon="));
    }

    #[test]
    fn menu_entry_text() {
        let e = entry("com.spotify.music", "Spot\nify", Path::new("/x/icon.png")).unwrap();
        assert!(e.contains("\nName=Spotify\n"));
        assert!(e.contains(" apps com.spotify.music\n"));
        // Phone apps turned off hides the entry; turned on again, the same entry comes back.
        let hidden = shown_in_menu(e.clone(), false);
        assert!(hidden.ends_with("\nNoDisplay=true\n"));
        assert_eq!(shown_in_menu(e.clone(), true), e);
        assert!(!valid_package("a b"));
        assert!(!valid_package(""));
    }
}
