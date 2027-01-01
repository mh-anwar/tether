//! `tether daemon` runs the background service; the other subcommands talk to it.

mod agents;
mod api;
mod apps;
mod autostart;
mod bus;
mod calls;
mod chats;
mod client;
mod clipsync;
mod codes;
mod computer;
mod config;
mod daemon;
mod debuglink;
mod desktopmedia;
mod exec;
mod flatpak;
mod linkpreview;
mod mcp;
mod mdns_probe;
mod mms;
mod mprisd;
mod notify;
mod phonefiles;
mod received;
mod remoteinput;
mod schedule;
mod screen;
mod sendnotifications;
mod spam;
mod tray;
mod update;
mod yggdrasil;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "tether",
    version,
    about = "Your phone, on your Linux desktop.",
    after_help = "Most commands need the background service: run `tether daemon`, or open the Tether window.\nThe service's log is in ~/.local/state/tether/tether.log (`tether log` prints the path)."
)]
struct Cli {
    /// The phone to use, by name or the start of its id. Needed when more than one phone is paired.
    #[arg(short, long, global = true, value_name = "PHONE")]
    device: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the background service.
    Daemon,
    /// List phones that are nearby or paired.
    Devices {
        /// Print JSON for scripts.
        #[arg(long)]
        json: bool,
    },
    /// Ask a phone to pair. Check that the code matches on both screens.
    Pair,
    /// Accept a pairing request from a phone.
    Accept,
    /// Decline a pairing request from a phone.
    Reject,
    /// Forget a paired phone.
    Unpair,
    /// Check that the phone answers.
    Ping,
    /// Make the phone ring at full volume, to find it.
    Ring,
    /// Show the phone's battery, signal and notifications.
    Status {
        /// Print JSON for scripts.
        #[arg(long)]
        json: bool,
    },
    /// List text conversations, newest first.
    Threads {
        /// Print JSON for scripts.
        #[arg(long)]
        json: bool,
    },
    /// Show the messages in one conversation.
    Thread {
        /// The conversation's number, from `tether threads`.
        thread_id: i64,
        /// Print JSON for scripts.
        #[arg(long)]
        json: bool,
    },
    /// Send a text message.
    Sms {
        /// Phone number to send to. Repeat it for a group message.
        #[arg(short, long = "to", required = true, value_name = "NUMBER")]
        to: Vec<String>,
        /// A picture, video or sound clip to send with it as a picture message; repeat for more.
        /// Large photos are made smaller to fit.
        #[arg(short, long = "attach", value_name = "FILE")]
        attach: Vec<PathBuf>,
        /// The text to send.
        #[arg(required_unless_present = "attach")]
        message: Option<String>,
    },
    /// Send a file or a link to the phone.
    Share {
        /// A file, or a link starting with http:// or https://.
        target: String,
    },
    /// Copy text to the phone's clipboard.
    Clip { text: String },
    /// Type text into the field that has focus on the phone.
    Type { text: String },
    /// Control what plays on the phone. Without an action, show what is playing.
    Media { action: Option<MediaAction> },
    /// Open a phone app in its own window, by name. No name lists the apps; `screen` shows the whole
    /// phone screen; `doctor` explains why the phone isn't found. Set up once from the Apps page.
    Apps { app: Option<String> },
    /// Print a two-factor code from the phone and copy it (cleared from the clipboard after 30
    /// seconds). Give part of the service or account name; with none, it lists the accounts.
    Code { search: Vec<String> },
    /// Silence the phone's ringer during an incoming call.
    Mute,
    /// Calls through this computer over Bluetooth. No argument shows the call. `answer`, `decline`,
    /// `hangup`, `pickup` (answer if ringing, else hang up: one key for both), `mute` (the
    /// microphone off, or back on), `here` (sound on this computer), `keys 1#` (keypad), or a number
    /// to call it.
    #[command(verbatim_doc_comment)]
    Call { args: Vec<String> },
    /// Look for phones on the network now.
    Refresh,
    /// Reach a phone by its address, for networks where it can't be found by itself.
    Connect {
        /// An IP address like 192.168.1.20, with :port if it isn't 1716.
        address: String,
    },
    /// Print events from the service as JSON lines, until Ctrl+C.
    Watch,
    /// Start Tether when you log in: `on`, `off`, or no argument to check.
    Autostart { state: Option<Toggle> },
    /// Check for a newer Tether and install it.
    Update,
    /// Print where the service's log is, to attach to a bug report.
    Log,
    /// Let AI agents use the phone: a Model Context Protocol server on standard input and output,
    /// for Claude Code, Codex and other MCP apps. Allow it in the window's Settings > Agents.
    Mcp,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum MediaAction {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Toggle {
    On,
    Off,
}

fn main() -> std::process::ExitCode {
    phonefiles::answer_askpass();
    let cli = Cli::parse();
    if let Cmd::Daemon = cli.cmd {
        clipsync::guess_display_env();
    }
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    if std::env::var_os("TOKIO_WORKER_THREADS").is_none() {
        // The service mostly waits. Two threads keep one slow D-Bus call or file write from holding
        // up the phone's packets, without an idle thread (and its stack) for every CPU core; a
        // command line call needs one.
        runtime.worker_threads(if matches!(cli.cmd, Cmd::Daemon) { 2 } else { 1 });
    }
    let result = runtime
        .enable_all()
        .build()
        .map_err(anyhow::Error::from)
        .and_then(|rt| {
            let result = rt.block_on(run(cli));
            // Dropping the runtime would wait for every blocking call still running, and one stuck
            // on a frozen desktop service never ends. The service has to let go of its lock.
            rt.shutdown_timeout(std::time::Duration::from_secs(1));
            result
        });
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            // One line a person can read, not anyhow's "Caused by:" listing.
            eprintln!("{e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<()> {
    if let Cmd::Daemon = cli.cmd {
        daemon::init_logging();
        let (cfg, problems) = config::Config::load_reporting()?;
        return daemon::run(cfg, problems).await;
    }
    if let Cmd::Mcp = cli.cmd {
        return mcp::run().await;
    }
    if let Cmd::Log = cli.cmd {
        let path = daemon::log_path().context("No folder for the log on this system.")?;
        println!("{}", path.display());
        return Ok(());
    }
    if let Cmd::Autostart { state } = cli.cmd {
        match state {
            Some(Toggle::On) => {
                autostart::enable()?;
                println!("Tether will start when you log in.");
            }
            Some(Toggle::Off) => {
                autostart::disable()?;
                println!("Tether won't start at login any more.");
            }
            None if autostart::is_enabled() => println!("On: Tether starts when you log in."),
            None => println!("Off. Turn it on with `tether autostart on`."),
        }
        return Ok(());
    }
    // Launched from a phone-app menu entry there is no terminal to print to; say it on screen.
    let from_menu = matches!(cli.cmd, Cmd::Apps { .. })
        && !std::io::IsTerminal::is_terminal(&std::io::stdout());
    let result = client::run(cli.device, cli.cmd).await;
    if let (true, Err(e)) = (from_menu, &result) {
        let _ = notify_rust::Notification::new()
            .appname("Tether")
            .summary("Couldn't open the phone app")
            .body(&format!("{e}"))
            .show_async()
            .await;
    }
    result
}

/// Each `flatpak run` gets a private `/run/user/<uid>`; only `app/<app id>` inside it is shared
/// between instances, so the window and a daemon started at login meet there. tether-app mirrors this.
pub fn socket_path() -> PathBuf {
    let base = dirs::runtime_dir().unwrap_or_else(std::env::temp_dir);
    match std::env::var("FLATPAK_ID").ok().filter(|id| !id.is_empty()) {
        Some(id) => base.join("app").join(id).join("tether.sock"),
        None => base.join("tether").join("tether.sock"),
    }
}
