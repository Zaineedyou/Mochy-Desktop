// discord rich presence through the discord app's local socket, no login, and discord shows listening to on the profile while it runs

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

// how long between tries to find the discord app when it isn't running
const RETRY: Duration = Duration::from_secs(15);

// one status as discord takes it, and images are links that discord fetches itself
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    // 2 means listening to and 0 means playing
    pub kind: u8,
    pub name: Option<String>,
    // which field discord leads with in the member list: 0 the name, 1 the details line, 2 the state line
    pub status_display: u8,
    pub details: Option<String>,
    pub details_url: Option<String>,
    pub state: Option<String>,
    pub large_image: Option<String>,
    pub large_text: Option<String>,
    pub small_image: Option<String>,
    pub small_text: Option<String>,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub buttons: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscordStatus {
    Off,
    Looking,
    Connected,
}

enum Msg {
    Set(Option<Activity>),
    ClientId(String),
}

// the handle the app keeps, the socket lives on its own thread so a slow discord never holds up anything else
pub struct Discord {
    tx: Sender<Msg>,
    status: Arc<AtomicU8>,
}

impl Discord {
    pub fn start(client_id: String) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(AtomicU8::new(0));
        let shared = status.clone();
        let _ = std::thread::Builder::new().name("mochy-discord".into()).spawn(move || run(rx, client_id, shared));
        Self { tx, status }
    }

    // none clears the status
    pub fn set(&self, activity: Option<Activity>) {
        let _ = self.tx.send(Msg::Set(activity));
    }

    pub fn set_client_id(&self, id: String) {
        let _ = self.tx.send(Msg::ClientId(id));
    }

    pub fn status(&self) -> DiscordStatus {
        match self.status.load(Ordering::Acquire) {
            2 => DiscordStatus::Connected,
            1 => DiscordStatus::Looking,
            _ => DiscordStatus::Off,
        }
    }
}

fn run(rx: Receiver<Msg>, mut client_id: String, status: Arc<AtomicU8>) {
    let mut wanted: Option<Activity> = None;
    let mut sent: Option<Option<Activity>> = None;
    let mut pipe: Option<Pipe> = None;
    let mut tried: Option<Instant> = None;
    loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Msg::Set(a)) => wanted = a,
            Ok(Msg::ClientId(id)) => {
                if id != client_id {
                    client_id = id;
                    pipe = None;
                    sent = None;
                    tried = None;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // only the newest wish matters
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Set(a) => wanted = a,
                Msg::ClientId(id) => {
                    client_id = id;
                    pipe = None;
                    sent = None;
                }
            }
        }
        if client_id.trim().is_empty() || (wanted.is_none() && pipe.is_none()) {
            status.store(0, Ordering::Release);
            pipe = None;
            sent = None;
            continue;
        }
        if pipe.is_none() {
            if tried.is_some_and(|t| t.elapsed() < RETRY) {
                continue;
            }
            tried = Some(Instant::now());
            status.store(1, Ordering::Release);
            pipe = connect(&client_id);
            sent = None;
        }
        let Some(p) = pipe.as_mut() else { continue };
        status.store(2, Ordering::Release);
        if sent.as_ref() == Some(&wanted) {
            continue;
        }
        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": wanted.as_ref().map(activity_json).unwrap_or(Value::Null) },
            "nonce": uuid::Uuid::new_v4().to_string(),
        });
        if p.send(1, &payload).is_ok() && p.receive().is_ok() {
            sent = Some(wanted.clone());
        } else {
            // discord went away, so the next pass looks for it again
            pipe = None;
            tried = None;
            status.store(1, Ordering::Release);
        }
    }
}

fn activity_json(a: &Activity) -> Value {
    let mut v = json!({ "type": a.kind, "instance": false });
    if let Some(n) = &a.name {
        v["name"] = json!(n);
    }
    v["status_display_type"] = json!(a.status_display);
    if let Some(d) = &a.details {
        v["details"] = json!(d);
    }
    if let Some(u) = &a.details_url {
        v["details_url"] = json!(u);
    }
    if let Some(s) = &a.state {
        v["state"] = json!(s);
    }
    if a.start_ms.is_some() || a.end_ms.is_some() {
        let mut t = json!({});
        if let Some(s) = a.start_ms {
            t["start"] = json!(s);
        }
        if let Some(e) = a.end_ms {
            t["end"] = json!(e);
        }
        v["timestamps"] = t;
    }
    if let Some(large) = &a.large_image {
        let mut assets = json!({ "large_image": large });
        if let Some(t) = &a.large_text {
            assets["large_text"] = json!(t);
        }
        // discord only shows the small picture next to a big one
        if let Some(small) = &a.small_image {
            assets["small_image"] = json!(small);
            if let Some(t) = &a.small_text {
                assets["small_text"] = json!(t);
            }
        }
        v["assets"] = assets;
    }
    if !a.buttons.is_empty() {
        v["buttons"] = Value::Array(a.buttons.iter().take(2).map(|(label, url)| json!({ "label": label, "url": url })).collect());
    }
    v
}

// discord's lines, empty ones are left off, one letter is padded since discord turns those down, and long ones are cut at its limit
pub fn line(text: &str, max: usize) -> Option<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = text.chars().count();
    match count {
        0 => None,
        1 => Some(format!("{text}\u{2800}")),
        n if n > max => Some(format!("{}\u{2026}", text.chars().take(max - 1).collect::<String>().trim_end())),
        _ => Some(text),
    }
}

// fills the placeholders people can put in any line
pub fn fill(template: &str, title: &str, artist: &str, album: &str, quality: &str, status: &str) -> String {
    template.replace("{name}", title).replace("{artist}", artist).replace("{album}", album).replace("{quality}", quality).replace("{status}", status).replace("{app}", "Mochy")
}

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Stream = std::fs::File;

struct Pipe {
    stream: Stream,
}

impl Pipe {
    fn send(&mut self, op: u32, payload: &Value) -> std::io::Result<()> {
        let body = payload.to_string().into_bytes();
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend_from_slice(&op.to_le_bytes());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(&body);
        self.stream.write_all(&frame)?;
        self.stream.flush()
    }

    fn receive(&mut self) -> std::io::Result<Value> {
        let mut head = [0u8; 8];
        self.stream.read_exact(&mut head)?;
        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if len > 1 << 20 {
            return Err(std::io::Error::other("discord sent too much"));
        }
        let mut body = vec![0u8; len];
        self.stream.read_exact(&mut body)?;
        Ok(serde_json::from_slice(&body).unwrap_or(Value::Null))
    }
}

// the discord app listens on discord-ipc-0 to 9, in the temp folder on mac and linux and as a named pipe on windows
fn connect(client_id: &str) -> Option<Pipe> {
    for path in socket_paths() {
        let Some(stream) = open(&path) else { continue };
        let mut pipe = Pipe { stream };
        if pipe.send(0, &json!({ "v": 1, "client_id": client_id })).is_err() {
            continue;
        }
        match pipe.receive() {
            Ok(v) if v.get("evt").and_then(Value::as_str) == Some("READY") => return Some(pipe),
            _ => continue,
        }
    }
    None
}

#[cfg(unix)]
fn socket_paths() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Ok(v) = std::env::var(var) {
            dirs.push(std::path::PathBuf::from(v));
        }
    }
    dirs.push("/tmp".into());
    // flatpak and snap builds of discord keep their socket one folder down
    let mut all = Vec::new();
    for d in dirs {
        for sub in ["", "app/com.discordapp.Discord", "snap.discord", ".flatpak/dev.vencord.Vesktop/xdg-run"] {
            for i in 0..10 {
                all.push(d.join(sub).join(format!("discord-ipc-{i}")));
            }
        }
    }
    all
}

#[cfg(windows)]
fn socket_paths() -> Vec<std::path::PathBuf> {
    (0..10).map(|i| std::path::PathBuf::from(format!(r"\\.\pipe\discord-ipc-{i}"))).collect()
}

#[cfg(unix)]
fn open(path: &std::path::Path) -> Option<Stream> {
    let s = std::os::unix::net::UnixStream::connect(path).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    Some(s)
}

#[cfg(windows)]
fn open(path: &std::path::Path) -> Option<Stream> {
    std::fs::OpenOptions::new().read(true).write(true).open(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_follow_discords_rules() {
        assert_eq!(line("  ", 128), None);
        assert_eq!(line("a", 128).unwrap().chars().count(), 2);
        assert_eq!(line(&"x".repeat(200), 128).unwrap().chars().count(), 128);
        assert_eq!(fill("{artist} on {app}", "Song", "Someone", "", "", "Playing"), "Someone on Mochy");
        assert_eq!(fill("{status} · {quality} {name}", "Song", "Someone", "", "FLAC", "Paused"), "Paused · FLAC Song");
    }
}
