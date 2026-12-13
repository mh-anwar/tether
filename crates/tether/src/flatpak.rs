//! Running inside a Flatpak sandbox: what changes, and the portals that stand in for host access.
//!
//! Inside the sandbox our binaries live under `/app/bin`, which the host can't run directly, and the
//! session bus is filtered, so start-at-login goes through the Background portal instead of a
//! systemd unit, phone apps reach the app menu through the Dynamic Launcher portal, and features that
//! need the host (watching other apps' notifications) are switched off rather than failing quietly.

use std::{collections::HashMap, path::Path, time::Duration};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use zbus::{OwnedObjectPath, OwnedVariant, Variant};

/// The sandbox sets `FLATPAK_ID` for every process, and always mounts `/.flatpak-info`.
pub fn active() -> bool {
    std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists()
}

/// The remote this copy was installed from (`flathub`, or `<name>-origin` for a bundle file).
pub fn origin() -> Option<String> {
    origin_from(&std::fs::read_to_string("/.flatpak-info").ok()?)
}

fn origin_from(info: &str) -> Option<String> {
    let mut in_instance = false;
    for line in info.lines().map(str::trim) {
        if line.starts_with('[') {
            in_instance = line == "[Instance]";
        } else if in_instance {
            if let Some(v) = line.strip_prefix("origin=") {
                return Some(v.trim().to_string()).filter(|v| !v.is_empty());
            }
        }
    }
    None
}

/// The remote name our own Flatpak repository suggests (`SuggestRemoteName` in
/// `packaging/flatpak/tether.flatpakref` and the `.flatpakrepo`).
const OWN_REMOTE: &str = "tether";

/// Whether a store updates this copy: one installed from Flathub or from our own Flatpak repository.
/// A `.flatpak` bundle from the releases page has no remote to update from, so it is treated like
/// any other download.
pub fn store_updates() -> bool {
    origin().is_some_and(|o| updated_by_store(&o))
}

fn updated_by_store(origin: &str) -> bool {
    origin == "flathub" || origin == OWN_REMOTE
}

/// Request object path the portal will answer on, predictable from our unique name and a token, so
/// we can listen before calling and never miss a fast reply (xdg-desktop-portal's Request docs).
fn request_path(unique_name: &str, token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("/org/freedesktop/portal/desktop/request/{sender}/{token}")
}

/// Calls a portal method that answers through a Request object and returns its Response (code and
/// results). `token` must be the `handle_token` in the call's options. The desktop may show the user a
/// dialog first, so the wait is long.
pub(crate) async fn portal_request<B>(
    conn: &zbus::Connection,
    interface: &str,
    method: &str,
    token: &str,
    body: &B,
) -> Result<(u32, HashMap<String, OwnedVariant>)>
where
    B: serde::Serialize + zbus::DynamicType,
{
    let unique = conn
        .unique_name()
        .ok_or_else(|| anyhow!("no bus name"))?
        .to_string();
    let path = request_path(&unique, token);
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.Request")
        .member("Response")
        .path(path.as_str())
        .build()?;
    let mut responses =
        zbus::MessageStream::for_match_rule(rule, conn, std::num::NonZeroUsize::new(4)).await?;
    let _handle: OwnedObjectPath = desktop_portal(conn, interface)
        .await?
        .call(method, body)
        .await
        .with_context(|| format!("the desktop has no {} portal", portal_name(interface)))?;
    let msg = tokio::time::timeout(Duration::from_secs(300), responses.next())
        .await
        .map_err(|_| anyhow!("no answer from the desktop"))?
        .ok_or_else(|| anyhow!("no answer from the desktop"))??;
    Ok(msg.body().deserialize()?)
}

async fn desktop_portal<'a>(
    conn: &zbus::Connection,
    interface: &'a str,
) -> Result<zbus::Proxy<'a>> {
    Ok(zbus::Proxy::new(
        conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        interface,
    )
    .await?)
}

fn portal_name(interface: &str) -> &str {
    interface.rsplit('.').next().unwrap_or(interface)
}

/// Asks the Background portal to start `tether daemon` at login (or to stop doing so). The desktop
/// may ask the user first; a refusal is an error so the setting doesn't claim to be on.
pub async fn request_background(autostart: bool) -> Result<()> {
    let conn = zbus::Connection::session()
        .await
        .context("no session bus")?;
    let token = format!("tether{}", std::process::id());
    let mut options: HashMap<&str, Variant> = HashMap::new();
    options.insert("handle_token", Variant::from(token.as_str()));
    options.insert(
        "reason",
        Variant::from("Keep your phone linked after you close the window."),
    );
    options.insert("autostart", Variant::from(autostart));
    options.insert("commandline", Variant::from(vec!["tether", "daemon"]));
    options.insert("dbus-activatable", Variant::from(false));
    let (code, results) = portal_request(
        &conn,
        "org.freedesktop.portal.Background",
        "RequestBackground",
        &token,
        &("", options),
    )
    .await?;
    if code != 0 {
        bail!("Starting at login wasn't allowed. You can allow it in your system's app settings.");
    }
    let granted = results
        .get("autostart")
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(autostart);
    if autostart && !granted {
        bail!("Starting at login wasn't allowed. You can allow it in your system's app settings.");
    }
    Ok(())
}

// ---- the app menu through the Dynamic Launcher portal ----
//
// The sandbox's applications folder is private, so a phone app pinned to the menu goes through
// org.freedesktop.portal.DynamicLauncher: PrepareInstall shows the user a dialog with the name and
// icon and returns a token, Install writes the entry on the host. The portal rewrites Exec to run
// inside our sandbox (`flatpak run --command=tether <app id> ...`) and stores the icon itself.
// https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.DynamicLauncher.html

const LAUNCHER: &str = "org.freedesktop.portal.DynamicLauncher";

/// The portal only accepts ids under our app id: `<app id>.<anything>.desktop`.
pub fn launcher_id(package: &str) -> Result<String> {
    let app = std::env::var("FLATPAK_ID")
        .ok()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| anyhow!("not running as a Flatpak"))?;
    Ok(format!("{app}.phone_{}.desktop", package.replace('.', "_")))
}

/// Puts a launcher in the host's app menu after the user confirms the portal's dialog. `entry` is a
/// whole desktop entry without Icon (the portal adds its stored copy of `icon_png`). Returns the
/// name the user settled on.
pub async fn launcher_install(
    id: &str,
    name: &str,
    icon_png: Vec<u8>,
    entry: &str,
) -> Result<String> {
    let conn = zbus::Connection::session()
        .await
        .context("no session bus")?;
    // Unique per call: two pins in a row must not share a Request path.
    let token = format!(
        "tether{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    // A GBytesIcon as g_icon_serialize writes it: ("bytes", <ay>).
    let icon = Variant::from(zbus::Structure::from((
        "bytes",
        Variant::new(Variant::from(icon_png)),
    )));
    let mut options: HashMap<&str, Variant> = HashMap::new();
    options.insert("handle_token", Variant::from(token.as_str()));
    options.insert("launcher_type", Variant::from(1u32)); // 1: application
    options.insert("editable_name", Variant::from(true));
    options.insert("editable_icon", Variant::from(false));
    let (code, results) = portal_request(
        &conn,
        LAUNCHER,
        "PrepareInstall",
        &token,
        &("", name, icon, options),
    )
    .await?;
    if code != 0 {
        bail!("Adding the app to the menu was cancelled.");
    }
    let install_token = results
        .get("token")
        .and_then(|v| String::try_from(v.clone()).ok())
        .ok_or_else(|| anyhow!("the desktop didn't allow adding to the app menu"))?;
    let chosen = results
        .get("name")
        .and_then(|v| String::try_from(v.clone()).ok())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| name.to_string());
    let entry = replace_name(entry, &chosen);
    let no_options: HashMap<&str, Variant> = HashMap::new();
    let _: () = desktop_portal(&conn, LAUNCHER)
        .await?
        .call(
            "Install",
            &(install_token.as_str(), id, entry.as_str(), no_options),
        )
        .await
        .context("the desktop didn't add the app to the menu")?;
    Ok(chosen)
}

/// Removes a launcher this app installed. One that is already gone counts as removed.
pub async fn launcher_uninstall(id: &str) -> Result<()> {
    let conn = zbus::Connection::session()
        .await
        .context("no session bus")?;
    let no_options: HashMap<&str, Variant> = HashMap::new();
    let res: zbus::Result<()> = desktop_portal(&conn, LAUNCHER)
        .await?
        .call("Uninstall", &(id, no_options))
        .await;
    match res {
        Ok(()) => Ok(()),
        // xdg-desktop-portal returns the GIO NOT_FOUND error from deleting the link as is, which
        // GDBus sends as an unmapped error (desktop-portal/dynamic-launcher.c, handle_uninstall).
        Err(zbus::Error::MethodError(name, _, _))
            if name.as_str().ends_with("_g_2dio_2derror_2dquark.Code1") =>
        {
            Ok(())
        }
        Err(e) => Err(anyhow!(e).context("the desktop didn't remove the app from the menu")),
    }
}

/// The user may rename the launcher in the portal's dialog; the entry carries what they chose.
fn replace_name(entry: &str, name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    entry
        .lines()
        .map(|l| {
            if l.starts_with("Name=") {
                format!("Name={name}")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// Runs a portal call from synchronous code. Some callers run on the daemon's runtime, where
/// blocking on a future would panic, so the call gets a thread and a runtime of its own.
pub fn block_on<T: Send + 'static>(
    fut: impl std::future::Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(fut)
    })
    .join()
    .map_err(|_| anyhow!("the request to the desktop failed"))?
}

#[cfg(test)]
mod tests {
    use super::{origin_from, replace_name, request_path, updated_by_store};

    #[test]
    fn launcher_entry_takes_the_chosen_name() {
        let entry = "[Desktop Entry]\nType=Application\nName=Maps\nComment=Maps on your phone\nExec=tether apps com.example.maps\n";
        assert_eq!(
            replace_name(entry, "My\nMaps"),
            "[Desktop Entry]\nType=Application\nName=MyMaps\nComment=Maps on your phone\nExec=tether apps com.example.maps\n"
        );
    }

    #[test]
    fn reads_origin_from_instance_section() {
        let info = "[Application]\nname=io.github.mh_anwar.Tether\n\n[Instance]\nbranch=master\norigin=tether-origin\n";
        assert_eq!(origin_from(info).as_deref(), Some("tether-origin"));
        assert_eq!(origin_from("[Application]\norigin=x\n"), None);
    }

    #[test]
    fn store_remotes_update_bundles_do_not() {
        assert!(updated_by_store("flathub"));
        assert!(updated_by_store("tether"));
        assert!(!updated_by_store("tether-origin"));
    }

    #[test]
    fn request_path_follows_portal_rules() {
        assert_eq!(
            request_path(":1.42", "tether7"),
            "/org/freedesktop/portal/desktop/request/1_42/tether7"
        );
    }
}
