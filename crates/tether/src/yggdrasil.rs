//! One desktop approval, one private reply. No MCP method or broadcast carries these values.
use crate::{
    codes,
    config::{self, Config},
    screen,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use tether_core::{packet::now_millis, plugins::sms::Message, PairState, Service};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::mpsc,
    time::timeout,
};

const WINDOW: i64 = 90_000;
type Result<T> = std::result::Result<T, &'static str>;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    site: String,
    agent: String,
    service: String,
    login: String,
    after: i64,
}

struct Prompt {
    view: Value,
    shown: Instant,
    answer: mpsc::Sender<String>,
}
static OPEN: Mutex<Option<Prompt>> = Mutex::new(None);
struct Session;
impl Drop for Session {
    fn drop(&mut self) {
        cancel()
    }
}
pub fn cancel() {
    *OPEN.lock().unwrap() = None;
}

// Only the installed sibling window can see a prompt or send a decision.
pub fn is_window(stream: &UnixStream) -> bool {
    let Some(pid) = stream.peer_cred().ok().and_then(|c| c.pid()) else {
        return false;
    };
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Ok(actual) = std::fs::read_link(format!("/proc/{pid}/exe")) else {
        return false;
    };
    // Compare the actual executable, never a caller-supplied name. Nix wrappers
    // exec the hidden sibling from the same immutable package.
    ["tether-app", ".tether-app-wrapped"].iter().any(|name| {
        if name.starts_with('.') && !exe.starts_with("/nix/store") {
            return false;
        }
        exe.with_file_name(name)
            .canonicalize()
            .is_ok_and(|path| path == actual)
    })
}

pub fn dialog(p: &Value) -> Value {
    let mut open = OPEN.lock().unwrap();
    let Some(q) = open.as_mut() else {
        return Value::Null;
    };
    if let Some(answer) = p["answer"].as_str() {
        if p["id"] != q.view["id"] {
            return Value::Null;
        }
        if answer == "refuse" {
            *open = None;
            return Value::Null;
        }
        if q.shown.elapsed() >= Duration::from_secs(1)
            && q.view["phase"] != "waiting"
            && q.answer.try_send(answer.to_owned()).is_ok()
        {
            q.view["phase"] = json!("waiting");
            q.view["choices"] = Value::Null;
        }
    }
    q.view.clone()
}

pub fn listen(service: Service, path: &Path) {
    let path = path.with_file_name("yggdrasil.sock");
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else {
        return;
    };
    if std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).is_err() {
        return;
    }
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let service = service.clone();
            tokio::spawn(async move {
                let _ = timeout(Duration::from_secs(95), handle(stream, &service)).await;
            });
        }
    });
}

async fn handle(mut stream: UnixStream, svc: &Service) -> Option<()> {
    let caller = stream.peer_cred().ok()?;
    let daemon = UnixStream::connect(dirs::runtime_dir()?.join("yggdrasil/ygg.sock"))
        .await
        .ok()?;
    let owner = daemon.peer_cred().ok()?;
    if caller.pid().is_none() || caller.pid() != owner.pid() || caller.uid() != owner.uid() {
        return None;
    }
    drop(daemon);
    let mut line = Vec::new();
    let mut reader = BufReader::new((&mut stream).take(2048));
    timeout(Duration::from_secs(2), reader.read_until(b'\n', &mut line))
        .await
        .ok()?
        .ok()?;
    if line.last() != Some(&b'\n') || !reader.buffer().is_empty() {
        return None;
    }
    let req: Request = serde_json::from_slice(&line).ok()?;
    let mut byte = [0];
    let result = tokio::select! {
        biased;
        _=stream.read(&mut byte)=>return None,
        result=request(svc,&req)=>result,
    };
    let mut reply = serde_json::to_vec(&result.unwrap_or_else(|e| json!({"error":e}))).ok()?;
    reply.push(b'\n');
    let _ = stream.write_all(&reply).await;
    reply.fill(0);
    Some(())
}

fn permission(sms: bool) -> Result<()> {
    let c = Config::load().map_err(|_| "disabled")?;
    if allowed(&c, sms) {
        Ok(())
    } else {
        Err("disabled")
    }
}

pub(crate) fn allowed(c: &Config, sms: bool) -> bool {
    let running = config::running_features();
    c.agents_yggdrasil
        && running.codes
        && c.features.codes
        && (!sms || (running.messages && c.features.messages))
}

fn phase(what: &str, choices: Value) -> Result<()> {
    let mut open = OPEN.lock().unwrap();
    let q = open.as_mut().ok_or("cancelled")?;
    q.shown = Instant::now();
    q.view["phase"] = json!(what);
    q.view["id"] = json!(uuid::Uuid::new_v4().to_string());
    q.view["choices"] = choices;
    Ok(())
}

async fn request(svc: &Service, r: &Request) -> Result<Value> {
    // A cancelled session must finish dropping its view before another can open.
    static ACTIVE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _active = ACTIVE.try_lock().map_err(|_| "busy")?;
    let age = now_millis().saturating_sub(r.after);
    if !(0..WINDOW).contains(&age)
        || r.site.len() > 253
        || !r.site.split('.').any(|s| s == r.service)
        || r.service.len() < 3
        || !r
            .site
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        || r.login.len() != 64
        || !r.login.bytes().all(|b| b.is_ascii_hexdigit())
        || r.agent.len() > 128
    {
        return Err("expired");
    }
    permission(false)?;
    let (tx, mut rx) = mpsc::channel(1);
    let _session = {
        let mut open = OPEN.lock().unwrap();
        if open.is_some() {
            return Err("busy");
        }
        *open = Some(Prompt {
            view: json!({"agent":r.agent,"site":r.site,"sms":permission(true).is_ok()}),
            shown: Instant::now(),
            answer: tx,
        });
        Session
    };
    phase("ask", Value::Null)?;
    let work = async {
        crate::tray::open_window().await;
        let kind = rx.recv().await.ok_or("cancelled")?;
        let sms = match kind.as_str() {
            "sms" => true,
            "app" => false,
            _ => return Err("cancelled"),
        };
        permission(sms)?;
        if let Some(q) = OPEN.lock().unwrap().as_mut() {
            q.view["remember"] = json!(!sms);
        }
        let fetch = async {
            if sms {
                texts(svc, r).await
            } else {
                accounts(svc, r).await
            }
        };
        let options = tokio::select! {
            biased;
            _=rx.recv()=>return Err("cancelled"),
            result=fetch=>result?,
        };
        let selected = if options.len() == 1 && (sms || options[0].bound) {
            0
        } else {
            phase(
                "choose",
                Value::Array(options.iter().map(|x| json!(x.label)).collect()),
            )?;
            rx.recv()
                .await
                .and_then(|a| a.parse::<usize>().ok())
                .ok_or("cancelled")?
        };
        let pick = options.get(selected).ok_or("cancelled")?;
        permission(sms)?;
        let result = tokio::select! {
            biased;
            _=rx.recv()=>return Err("cancelled"),
            result=pick.deliver(svc,r)=>result?,
        };
        permission(sms)?;
        if rx.is_closed() || now_millis() >= r.after + WINDOW {
            return Err("cancelled");
        }
        Ok(result)
    };
    timeout(Duration::from_millis((WINDOW - age) as u64), work)
        .await
        .map_err(|_| "expired")?
}

struct Choice {
    label: String,
    bound: bool,
    phone: String,
    source: Source,
}
enum Source {
    Text(String),
    Account(String),
}
impl Choice {
    async fn deliver(&self, svc: &Service, r: &Request) -> Result<Value> {
        match &self.source {
            Source::Text(value) => {
                if phone(svc)? != self.phone {
                    return Err("offline");
                }
                Ok(json!({"code":value,"expires":r.after+WINDOW}))
            }
            Source::Account(id) => {
                if paired(svc)? != self.phone {
                    return Err("offline");
                }
                let got = codes::code(svc, id, "agent")
                    .await
                    .map_err(|_| "unavailable")?;
                if paired(svc)? != self.phone {
                    return Err("offline");
                }
                let left = got["left"].as_i64().unwrap_or(30).clamp(0, 90);
                if left < 6 {
                    return Err("expired");
                }
                if !self.bound {
                    config::write_atomic(
                        &binding(svc, r),
                        &serde_json::to_vec(&(&self.phone, id)).map_err(|_| "unavailable")?,
                    )
                    .map_err(|_| "unavailable")?;
                }
                Ok(json!({"code":got["code"],"expires":now_millis()+left*1000}))
            }
        }
    }
}
fn binding(svc: &Service, r: &Request) -> std::path::PathBuf {
    svc.data_dir()
        .join("yggdrasil")
        .join(format!("{}.json", r.login))
}
fn paired(svc: &Service) -> Result<String> {
    screen::pairing(svc)
        .filter(|p| p.phone_fp.is_some())
        .map(|p| p.phone)
        .ok_or("offline")
}
async fn accounts(svc: &Service, r: &Request) -> Result<Vec<Choice>> {
    let phone = paired(svc)?;
    let saved: Option<(String, String)> = match std::fs::read(binding(svc, r)) {
        Ok(v) => Some(serde_json::from_slice(&v).map_err(|_| "unavailable")?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        _ => return Err("unavailable"),
    };
    let list = codes::list(svc, false, "agent")
        .await
        .map_err(|_| "offline")?;
    let mut choices = Vec::new();
    for a in list["accounts"].as_array().ok_or("unavailable")? {
        let id = a["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("unavailable")?;
        if saved.as_ref().is_some_and(|(p, i)| p != &phone || i != id) {
            continue;
        }
        let label = codes::label(a);
        if label.is_empty() || choices.iter().any(|c: &Choice| c.label == label) {
            return Err("ambiguous");
        }
        choices.push(Choice {
            label,
            bound: saved.is_some(),
            phone: phone.clone(),
            source: Source::Account(id.into()),
        });
    }
    if choices.is_empty() {
        return Err("unavailable");
    }
    Ok(choices)
}

fn phone(svc: &Service) -> Result<String> {
    let mut phones = svc
        .devices()
        .into_iter()
        .filter(|d| d.pair == PairState::Paired);
    let device = phones.next().filter(|d| d.connected).ok_or("offline")?;
    if phones.next().is_some() {
        return Err("ambiguous");
    }
    Ok(device.id)
}
fn candidate<'a>(m: &'a Message, r: &Request, now: i64) -> Option<&'a str> {
    if m.kind != 1
        || m.date <= r.after
        || m.date > now + 5_000
        || m.date >= r.after + WINDOW
        || m.addresses.len() != 1
    {
        return None;
    }
    if !m.body.split(|c: char| !c.is_alphabetic()).any(|w| {
        ["code", "otp", "passcode"]
            .iter()
            .any(|k| w.eq_ignore_ascii_case(k))
    }) {
        return None;
    }
    let mut words = m.body.split(|c: char| !c.is_alphanumeric() && c != '-');
    if !m.addresses[0].address.eq_ignore_ascii_case(&r.service)
        && !words.any(|w| w.eq_ignore_ascii_case(&r.service))
    {
        return None;
    }
    let mut numbers = m
        .body
        .split(|c: char| !c.is_ascii_digit())
        .filter(|w| (4..=8).contains(&w.len()));
    let code = numbers.next()?;
    numbers.next().is_none().then_some(code)
}
async fn texts(svc: &Service, r: &Request) -> Result<Vec<Choice>> {
    let dev = phone(svc)?;
    let mut events = svc.subscribe();
    loop {
        if phone(svc)? != dev {
            return Err("offline");
        }
        let now = now_millis();
        let spam = crate::spam::threads(svc, &dev).map_err(|_| "unavailable")?;
        let mut choices = Vec::new();
        for head in svc.threads(&dev).map_err(|_| "offline")? {
            if head.date <= r.after || spam.contains(&head.thread_id) {
                continue;
            }
            for m in svc.thread(&dev, head.thread_id).map_err(|_| "offline")? {
                if let Some(code) = candidate(&m, r, now) {
                    choices.push(Choice {
                        label: format!(
                            "{} · {}",
                            m.addresses[0].address,
                            crate::agents::iso_time(m.date)
                        ),
                        phone: dev.clone(),
                        bound: false,
                        source: Source::Text(code.into()),
                    });
                }
            }
        }
        if !choices.is_empty() {
            return Ok(choices);
        }
        // Re-read the snapshot after lag, clock skew or a quiet second.
        use tether_core::{plugins::Update, Event};
        use tokio::sync::broadcast::error::RecvError;
        let next = async {
            loop {
                match events.recv().await {
                    Ok(
                        Event::Update {
                            update: Update::Messages { .. },
                            ..
                        }
                        | Event::Device(_),
                    )
                    | Err(RecvError::Lagged(_)) => return Ok(()),
                    Err(RecvError::Closed) => return Err("offline"),
                    _ => {}
                }
            }
        };
        if let Ok(result) = timeout(Duration::from_secs(1), next).await {
            result?
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_clear_recent_incoming_messages_qualify() {
        let request = Request {
            site: "example.test".into(),
            agent: String::new(),
            service: "example".into(),
            login: String::new(),
            after: 10,
        };
        for (date, kind, text, ok) in [
            (11, 1, "Example code 123456", true),
            (10, 1, "Example code 123456", false),
            (2012, 1, "Example code 123456", true),
            (5013, 1, "Example code 123456", false),
            (11, 2, "Example code 123456", false),
            (11, 1, "NotExample code 123456", false),
            (11, 1, "Example order 123456", false),
            (11, 1, "Example code 123456 or 654321", false),
        ] {
            let message: Message = serde_json::from_value(
                json!({"date":date,"type":kind,"body":text,"addresses":[{"address":"service"}]}),
            )
            .unwrap();
            assert_eq!(candidate(&message, &request, 12).is_some(), ok);
        }
    }

    #[test]
    fn approvals_are_guarded_single_use_and_revocable() {
        let (tx, mut rx) = mpsc::channel(1);
        *OPEN.lock().unwrap() = Some(Prompt {
            view: json!({}),
            shown: Instant::now(),
            answer: tx,
        });
        let _session = Session;
        phase("ask", Value::Null).unwrap();
        let answer = json!({"id":dialog(&Value::Null)["id"],"answer":"app"});
        dialog(&answer);
        assert!(rx.try_recv().is_err());
        OPEN.lock().unwrap().as_mut().unwrap().shown -= Duration::from_secs(2);
        dialog(&answer);
        assert!(rx.try_recv().is_ok());
        dialog(&answer);
        assert!(rx.try_recv().is_err());
        phase("choose", json!(["one", "two"])).unwrap();
        dialog(&answer);
        assert!(rx.try_recv().is_err());
        cancel();
        assert!(rx.is_closed());
        assert!(dialog(&Value::Null).is_null());
    }
}
