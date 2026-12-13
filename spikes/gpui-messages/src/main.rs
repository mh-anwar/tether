//! A test of drawing Tether's Messages screen with GPUI instead of WebKit (docs/gpui-spike.md).
//! It talks to the running service like the real window does: conversations, contacts, one
//! conversation's texts, sending, and new texts as they arrive.
//!
//! `TETHER_BENCH=1` also times the same steps as testing/ui/perf_messages.py (a 600-text
//! conversation, a third with links: opening it, one incoming text, scrolling to the top) and prints
//! them as JSON on stdout. Times run from the change until the frame that shows it is laid out and painted (handing
//! it to the GPU not included; the web test stops after layout, before painting).

mod client;
mod input;

use std::{
    collections::HashMap,
    ops::Range,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, Context, Entity, Focusable, FontWeight, HighlightStyle, Hsla, ListAlignment,
    ListOffset, ListState, SharedString, StyledText, UnderlineStyle, UniformListScrollHandle,
    Window, WindowBounds, WindowOptions, canvas, div, list, prelude::*, px, rgb, size,
    uniform_list,
};
use serde::Deserialize;
use serde_json::{Value, json};

use input::{InputEvent, TextInput};

#[derive(Clone, Debug, Deserialize)]
struct Address {
    address: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Message {
    #[serde(rename = "_id", default)]
    id: i64,
    #[serde(default)]
    thread_id: i64,
    #[serde(default)]
    body: String,
    #[serde(default)]
    addresses: Vec<Address>,
    #[serde(default)]
    date: i64,
    #[serde(rename = "type", default)]
    kind: i64,
    #[serde(default)]
    read: i64,
}

impl Message {
    fn sent(&self) -> bool {
        self.kind == 2
    }
}

/// A text as drawn: the body with its links found once, not on every frame.
struct Bubble {
    msg: Message,
    links: Vec<Range<usize>>,
    /// The time shows under the last text of a run from the same side.
    show_time: bool,
}

enum Pending {
    Devices,
    Threads,
    Contacts,
    Thread(i64),
    Other,
}

struct Bench {
    thread: i64,
    other: i64,
    step: usize,
    started: Option<Instant>,
    results: Vec<(String, f64)>,
}

struct Messages {
    client: Option<client::Client>,
    pending: HashMap<u64, Pending>,
    status: Option<SharedString>,
    device: Option<String>,
    device_name: SharedString,
    threads: Vec<Message>,
    /// Conversations shown after the search box filters them: indexes into `threads`.
    shown: Vec<usize>,
    contacts: HashMap<String, String>,
    selected: Option<i64>,
    bubbles: Vec<Bubble>,
    /// Texts already fetched, so opening a conversation again draws at once.
    texts: HashMap<i64, Vec<Message>>,
    list: ListState,
    thread_scroll: UniformListScrollHandle,
    compose: Entity<TextInput>,
    search: Entity<TextInput>,
    query: String,
    bench: Option<Bench>,
}

const ACCENT: u32 = 0x1f5fd6;
const SIDEBAR_BG: u32 = 0xf4f5f7;
const BORDER: u32 = 0xe3e5e8;
const MUTED: u32 = 0x6b7078;

fn hsla(c: u32) -> Hsla {
    rgb(c).into()
}

/// The last ten digits, so +1 555 010 0199 and (555) 010-0199 are the same person.
fn number_key(n: &str) -> String {
    let d: String = n.chars().filter(char::is_ascii_digit).collect();
    d[d.len().saturating_sub(10)..].to_string()
}

fn find_links(s: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(off) = s[i..].find("http") {
        let start = i + off;
        let rest = &s[start..];
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let len = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let end = start
                + rest[..len]
                    .trim_end_matches(['.', ',', ')', '!', '?'])
                    .len();
            out.push(start..end);
            i = start + len;
        } else {
            i = start + 4;
        }
    }
    out
}

fn initials(name: &str) -> String {
    if !name.chars().any(char::is_alphabetic) {
        return "#".into();
    }
    name.split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

fn avatar_colour(key: &str) -> u32 {
    const COLOURS: [u32; 6] = [0x8a4bb8, 0xb84b4b, 0x3f8f5f, 0xb0603a, 0x3d7fb8, 0x9a4b85];
    COLOURS[key.bytes().map(usize::from).sum::<usize>() % COLOURS.len()]
}

fn when(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    let Some(t) = Local.timestamp_millis_opt(ms).single() else {
        return String::new();
    };
    let now = Local::now();
    let days = (now.date_naive() - t.date_naive()).num_days();
    match days {
        0 => t.format("%-I:%M %p").to_string(),
        1 => "Yesterday".into(),
        2..=6 => t.format("%a").to_string(),
        _ => t.format("%b %-d").to_string(),
    }
}

impl Messages {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let compose = cx.new(|cx| TextInput::new("Text message", cx));
        let search = cx.new(|cx| TextInput::new("Search conversations", cx));
        cx.subscribe(&compose, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(text) => this.send(text.clone(), cx),
            InputEvent::Changed(_) => {}
        })
        .detach();
        cx.subscribe(&search, |this, _, ev: &InputEvent, cx| {
            if let InputEvent::Changed(q) = ev {
                this.query = q.clone();
                this.filter(q);
                cx.notify();
            }
        })
        .detach();
        window.focus(&compose.read(cx).focus_handle(cx), cx);

        let bench = std::env::var("TETHER_BENCH").ok().map(|_| Bench {
            thread: 777001,
            other: 0,
            step: 0,
            started: None,
            results: Vec::new(),
        });
        let mut this = Self {
            client: None,
            pending: HashMap::new(),
            status: Some("Connecting to the service…".into()),
            device: None,
            device_name: "".into(),
            threads: Vec::new(),
            shown: Vec::new(),
            contacts: HashMap::new(),
            selected: None,
            bubbles: Vec::new(),
            texts: HashMap::new(),
            list: ListState::new(0, ListAlignment::Bottom, px(600.)),
            thread_scroll: UniformListScrollHandle::new(),
            compose,
            search,
            query: String::new(),
            bench,
        };
        let (tx, rx) = async_channel::unbounded::<Value>();
        match client::Client::connect(tx) {
            Ok(c) => {
                this.client = Some(c);
                this.call("devices", json!({}), Pending::Devices);
            }
            Err(e) => this.status = Some(format!("{e}").into()),
        }
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(v) = rx.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.incoming(v, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        this
    }

    fn call(&mut self, method: &str, mut params: Value, what: Pending) {
        if let (Some(dev), Some(obj)) = (&self.device, params.as_object_mut()) {
            obj.entry("device").or_insert(json!(dev));
        }
        let Some(c) = self.client.as_mut() else {
            return;
        };
        match c.call(method, params) {
            Ok(id) => {
                self.pending.insert(id, what);
            }
            Err(e) => self.status = Some(format!("Lost the service: {e}").into()),
        }
    }

    fn incoming(&mut self, v: Value, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = v.get("id").and_then(Value::as_u64) {
            let what = self.pending.remove(&id).unwrap_or(Pending::Other);
            if let Some(e) = v.get("error") {
                self.status = Some(
                    e.as_str()
                        .unwrap_or("The service said no")
                        .to_string()
                        .into(),
                );
                cx.notify();
                return;
            }
            let r = v.get("result").cloned().unwrap_or(Value::Null);
            match what {
                Pending::Devices => {
                    let list = r.as_array().cloned().unwrap_or_default();
                    let paired = list
                        .iter()
                        .find(|d| d["pair"] == "paired" && d["connected"] == true)
                        .or_else(|| list.iter().find(|d| d["pair"] == "paired"));
                    match paired {
                        Some(d) => {
                            self.device = d["id"].as_str().map(String::from);
                            self.device_name =
                                d["name"].as_str().unwrap_or("Phone").to_string().into();
                            self.status = None;
                            self.call("contacts", json!({}), Pending::Contacts);
                            self.call("threads", json!({}), Pending::Threads);
                        }
                        None => self.status = Some("No paired phone yet.".into()),
                    }
                }
                Pending::Contacts => {
                    for c in r.as_array().into_iter().flatten() {
                        if let (Some(name), Some(num)) = (c["name"].as_str(), c["number"].as_str())
                        {
                            self.contacts.insert(number_key(num), name.to_string());
                        }
                    }
                }
                Pending::Threads => {
                    self.threads = serde_json::from_value(r).unwrap_or_default();
                    self.threads.sort_by_key(|m| -m.date);
                    self.filter("");
                    if self.selected.is_none() {
                        if let Some(t) = self.threads.first().map(|m| m.thread_id) {
                            self.select(t, cx);
                        }
                    }
                    self.bench_start(window, cx);
                }
                Pending::Thread(t) => {
                    let mut msgs: Vec<Message> = serde_json::from_value(r).unwrap_or_default();
                    msgs.sort_by_key(|m| m.date);
                    self.texts.insert(t, msgs);
                    if self.selected == Some(t) {
                        self.show(t);
                    }
                }
                Pending::Other => {}
            }
            cx.notify();
            return;
        }
        match v.get("event").and_then(Value::as_str) {
            Some("update") if v["update"]["kind"] == "messages" => {
                let msgs: Vec<Message> =
                    serde_json::from_value(v["update"]["messages"].clone()).unwrap_or_default();
                self.merge(msgs);
                cx.notify();
            }
            Some("disconnected") => {
                self.status = Some("Lost the service. Open Tether again.".into());
                cx.notify();
            }
            Some("quit") => cx.quit(),
            _ => {}
        }
    }

    fn name_of(&self, m: &Message) -> String {
        let names: Vec<String> = m
            .addresses
            .iter()
            .map(|a| {
                self.contacts
                    .get(&number_key(&a.address))
                    .cloned()
                    .unwrap_or(a.address.clone())
            })
            .collect();
        if names.is_empty() {
            "Unknown".into()
        } else {
            names.join(", ")
        }
    }

    fn filter(&mut self, q: &str) {
        let q = q.to_lowercase();
        self.shown = (0..self.threads.len())
            .filter(|&i| {
                q.is_empty() || {
                    let m = &self.threads[i];
                    self.name_of(m).to_lowercase().contains(&q)
                        || m.body.to_lowercase().contains(&q)
                }
            })
            .collect();
    }

    fn select(&mut self, t: i64, cx: &mut Context<Self>) {
        self.selected = Some(t);
        if self.texts.contains_key(&t) {
            self.show(t);
        } else {
            self.bubbles.clear();
            self.list.reset(0);
            self.call("thread", json!({"thread_id": t}), Pending::Thread(t));
        }
        cx.notify();
    }

    fn show(&mut self, t: i64) {
        let msgs = self.texts.get(&t).map(Vec::as_slice).unwrap_or_default();
        self.bubbles = msgs
            .iter()
            .enumerate()
            .map(|(i, m)| Bubble {
                links: find_links(&m.body),
                show_time: msgs
                    .get(i + 1)
                    .is_none_or(|n| n.sent() != m.sent() || n.date - m.date > 600_000),
                msg: m.clone(),
            })
            .collect();
        self.list.reset(self.bubbles.len());
    }

    /// New or changed texts from the phone: the conversation list, and the open conversation if
    /// they belong to it (appended without redrawing the rest).
    fn merge(&mut self, msgs: Vec<Message>) {
        for m in msgs {
            match self.threads.iter_mut().find(|h| h.thread_id == m.thread_id) {
                Some(h) if h.date <= m.date => *h = m.clone(),
                Some(_) => {}
                None => self.threads.push(m.clone()),
            }
            let texts = self.texts.entry(m.thread_id).or_default();
            if texts.iter().any(|x| x.id == m.id) {
                continue;
            }
            texts.push(m.clone());
            if self.selected == Some(m.thread_id) {
                if let Some(last) = self.bubbles.last_mut() {
                    last.show_time =
                        last.msg.sent() != m.sent() || m.date - last.msg.date > 600_000;
                }
                let n = self.bubbles.len();
                self.bubbles.push(Bubble {
                    links: find_links(&m.body),
                    show_time: true,
                    msg: m,
                });
                // The previous last bubble may have lost its time, so it is measured again too.
                self.list.splice(n.saturating_sub(1)..n, 2.min(n + 1));
            }
        }
        self.threads.sort_by_key(|m| -m.date);
        let q = self.query.clone();
        self.filter(&q);
    }

    fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(t) = self.selected else { return };
        let Some(head) = self.threads.iter().find(|m| m.thread_id == t) else {
            return;
        };
        let to: Vec<String> = head.addresses.iter().map(|a| a.address.clone()).collect();
        self.call(
            "sms_send",
            json!({"addresses": to, "body": text}),
            Pending::Other,
        );
        cx.notify();
    }

    // ---- timing, for comparing with testing/ui/perf_messages.py ----

    fn bench_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.bench.as_mut() else { return };
        if b.step != 0 {
            return;
        }
        b.step = 1;
        b.other = self.threads.first().map(|m| m.thread_id).unwrap_or(0);
        let t = b.thread;
        let now = chrono::Utc::now().timestamp_millis();
        let msgs: Vec<Message> = (0..600)
            .map(|k: i64| {
                let body = if k % 3 == 0 {
                    format!("Look at https://news.example.org/story/{k}?ref=sms (page {k}), or mail team{k}@example.com")
                } else if k % 7 == 0 {
                    format!("Call me on +1 555 010 {} when you're free. {}", &format!("{}", 1000 + k)[1..], "Long words. ".repeat((k % 5) as usize))
                } else {
                    format!("Message {k} in a long conversation about the weekend plans")
                };
                Message {
                    id: t * 1000 + k,
                    thread_id: t,
                    body,
                    addresses: vec![Address { address: "+15555550199".into() }],
                    date: now - (600 - k) * 90_000,
                    kind: if k % 2 == 1 { 2 } else { 1 },
                    read: 1,
                }
            })
            .collect();
        self.texts.insert(t, msgs.clone());
        self.threads.push(msgs[599].clone());
        self.threads.sort_by_key(|m| -m.date);
        self.filter("");
        // Let the window settle first, like the WebDriver test waits for the list.
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update_in(cx, |_, window, cx| Self::bench_next_frame(window, cx));
        })
        .detach();
    }

    /// The change is made at the start of a frame, right before it is drawn, so the time is the
    /// drawing work only, not the wait for the screen's next refresh.
    fn bench_next_frame(window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let _ = this.update(cx, |this, cx| this.bench_step(window, cx));
        });
    }

    /// One step: change something, then `painted` notes the time once the frame showing it is drawn.
    fn bench_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.bench.as_mut() else { return };
        let (t, other, step) = (b.thread, b.other, b.step);
        b.started = Some(Instant::now());
        match step {
            1 => self.select(t, cx),
            2 => {
                // "Open it again (from another one)": both switches count, like the web test.
                self.select(other, cx);
                self.select(t, cx);
            }
            3 => {
                let now = chrono::Utc::now().timestamp_millis();
                self.merge(vec![Message {
                    id: t * 1000 + 999,
                    thread_id: t,
                    body: "New text with https://example.net/x".into(),
                    addresses: vec![Address {
                        address: "+15555550199".into(),
                    }],
                    date: now,
                    kind: 1,
                    read: 0,
                }]);
            }
            4 => self.list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            }),
            _ => {
                let Some(b) = self.bench.take() else { return };
                let out: serde_json::Map<String, Value> =
                    b.results.into_iter().map(|(k, v)| (k, json!(v))).collect();
                println!("{}", Value::Object(out));
                if std::env::var("TETHER_BENCH").as_deref() == Ok("exit") {
                    cx.quit();
                }
                return;
            }
        }
        cx.notify();
        window.refresh();
    }

    fn painted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.bench.as_mut() else { return };
        let Some(t0) = b.started.take() else { return };
        let ms = (t0.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
        let name = match b.step {
            1 => "open a 600-text conversation",
            2 => "open it again (from another one)",
            3 => "one incoming text",
            _ => "scroll to the top",
        };
        b.results.push((name.into(), ms));
        b.step += 1;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update_in(cx, |_, window, cx| Self::bench_next_frame(window, cx));
        })
        .detach();
    }

    // ---- drawing ----

    fn thread_row(&self, i: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let m = &self.threads[self.shown[i]];
        let name = self.name_of(m);
        let selected = self.selected == Some(m.thread_id);
        let unread = m.read == 0 && !m.sent();
        let t = m.thread_id;
        let snippet = if m.sent() {
            format!("You: {}", m.body)
        } else {
            m.body.clone()
        };
        div()
            .id(("thread", i))
            .h(px(56.))
            .mx_2()
            .px_2()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_3()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |d| d.bg(rgb(0xe2e7f0)))
            .when(!selected, |d| d.hover(|s| s.bg(rgb(0xeef0f3))))
            .on_click(cx.listener(move |this, _, _, cx| this.select(t, cx)))
            .child(
                div()
                    .size(px(36.))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(avatar_colour(&name)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(0xffffff))
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(initials(&name)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(when(m.date)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(rgb(MUTED))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(snippet.replace('\n', " ")),
                            )
                            .when(unread, |d| {
                                d.child(div().size(px(8.)).rounded_full().bg(rgb(ACCENT)))
                            }),
                    ),
            )
    }

    fn bubble(&self, i: usize) -> impl IntoElement + use<> {
        let b = &self.bubbles[i];
        let sent = b.msg.sent();
        let link_colour = if sent { hsla(0xffffff) } else { hsla(ACCENT) };
        let highlights = b.links.iter().map(|r| {
            (
                r.clone(),
                HighlightStyle {
                    color: Some(link_colour),
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(link_colour),
                        wavy: false,
                    }),
                    ..Default::default()
                },
            )
        });
        let text = StyledText::new(b.msg.body.clone()).with_highlights(highlights);
        div()
            .w_full()
            .px_5()
            .pt_1()
            .flex()
            .flex_col()
            .when(sent, |d| d.items_end())
            .when(!sent, |d| d.items_start())
            .child(
                div()
                    .max_w(px(420.))
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .text_sm()
                    .when(sent, |d| d.bg(rgb(ACCENT)).text_color(rgb(0xffffff)))
                    .when(!sent, |d| d.bg(rgb(0xeceef1)).text_color(rgb(0x1d2025)))
                    .child(text),
            )
            .when(b.show_time, |d| {
                d.child(
                    div()
                        .px_1()
                        .pt_1()
                        .pb_1()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(when(b.msg.date)),
                )
            })
    }
}

impl Render for Messages {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = [
            "Messages",
            "Apps",
            "Photos",
            "Files",
            "Contacts",
            "Keyboard",
            "Devices",
            "Notifications",
            "Settings",
        ];
        let head = self
            .selected
            .and_then(|t| self.threads.iter().find(|m| m.thread_id == t));
        let head_name = head.map(|m| self.name_of(m)).unwrap_or_default();
        let head_number = head
            .and_then(|m| m.addresses.first())
            .map(|a| a.address.clone())
            .unwrap_or_default();
        let shown = self.shown.len();

        div()
            .size_full()
            .flex()
            .font_family("Inter")
            .text_size(px(14.))
            .bg(rgb(0xffffff))
            .text_color(rgb(0x1d2025))
            .child(
                // The rest of the app's pages, so the window looks like the real one.
                div()
                    .w(px(232.))
                    .flex_none()
                    .h_full()
                    .bg(rgb(SIDEBAR_BG))
                    .border_r_1()
                    .border_color(rgb(BORDER))
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .p_3()
                            .mb_2()
                            .rounded_lg()
                            .bg(rgb(0xffffff))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if self.device_name.is_empty() {
                                "No phone".into()
                            } else {
                                self.device_name.clone()
                            }),
                    )
                    .children(nav.iter().map(|n| {
                        div()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .text_sm()
                            .when(*n == "Messages", |d| {
                                d.bg(rgb(0xe2e7f0)).font_weight(FontWeight::SEMIBOLD)
                            })
                            .child(*n)
                    })),
            )
            .child(
                div()
                    .w(px(300.))
                    .flex_none()
                    .h_full()
                    .border_r_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_4()
                            .pt_4()
                            .pb_2()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child("Messages"),
                    )
                    .child(
                        div()
                            .mx_3()
                            .mb_2()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .child(self.search.clone()),
                    )
                    .when_some(self.status.clone(), |d, s| {
                        d.child(
                            div()
                                .px_4()
                                .py_2()
                                .text_sm()
                                .text_color(rgb(MUTED))
                                .child(s),
                        )
                    })
                    .when(self.status.is_none() && shown == 0, |d| {
                        d.child(
                            div()
                                .px_4()
                                .py_2()
                                .text_sm()
                                .text_color(rgb(MUTED))
                                .child("No conversations."),
                        )
                    })
                    .child(
                        uniform_list(
                            "threads",
                            shown,
                            cx.processor(|this, range: Range<usize>, _window, cx| {
                                range.map(|i| this.thread_row(i, cx)).collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.thread_scroll)
                        .flex_1(),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(64.))
                            .flex_none()
                            .px_5()
                            .flex()
                            .items_center()
                            .gap_3()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .when(head.is_some(), |d| {
                                d.child(
                                    div()
                                        .size(px(36.))
                                        .rounded_full()
                                        .bg(rgb(avatar_colour(&head_name)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(rgb(0xffffff))
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(initials(&head_name)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(head_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(MUTED))
                                                .child(head_number.clone()),
                                        ),
                                )
                            }),
                    )
                    .child(
                        list(
                            self.list.clone(),
                            cx.processor(|this, i: usize, _window, _cx| {
                                this.bubble(i).into_any_element()
                            }),
                        )
                        .flex_1()
                        .pb_2(),
                    )
                    .child(
                        div()
                            .flex_none()
                            .mx_5()
                            .mb_4()
                            .px_3()
                            .py_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .child(self.compose.clone()),
                    ),
            )
            // Drawn last, so its paint marks the end of the frame for the timings.
            .child(
                canvas(|_, _, _| {}, {
                    let this = cx.entity().downgrade();
                    move |_, _, window, cx| {
                        let _ = this.update(cx, |this, cx| this.painted(window, cx));
                    }
                })
                .absolute()
                .size_0(),
            )
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        input::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1200.), px(780.)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Tether".into()),
                    ..Default::default()
                }),
                app_id: Some("tether-gpui".into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Messages::new(window, cx)),
        );
        cx.spawn(async move |cx| {
            if let Err(e) = opened.await {
                eprintln!("Couldn't open the window: {e}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| cx.quit()).detach();
    });
}
