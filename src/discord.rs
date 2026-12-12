//! Discord Rich Presence over Discord's local IPC (a named pipe on Windows, a unix socket elsewhere).
//! One background thread owns the connection; callers just queue "playing X" or "nothing".
use std::io::{Read, Write};
use std::sync::{mpsc, OnceLock};

const APP_ID: &str = "1581418780117041346";

type Update = Option<(String, String)>;

fn sender() -> &'static mpsc::Sender<Update> {
    static TX: OnceLock<mpsc::Sender<Update>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Update>();
        std::thread::spawn(move || {
            let mut conn: Option<Conn> = None;
            let mut since = 0;
            for update in rx {
                if update.is_some() && conn.is_none() {
                    conn = Conn::open();
                }
                let Some(c) = conn.as_mut() else { continue };
                if update.is_some() {
                    since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                }
                let activity = update.map(|(title, system)| serde_json::json!({ "details": title, "state": system, "timestamps": { "start": since } }));
                let frame = serde_json::json!({
                    "cmd": "SET_ACTIVITY",
                    "args": { "pid": std::process::id(), "activity": activity },
                    "nonce": since.to_string(),
                });
                if c.exchange(1, &frame).is_none() {
                    conn = None; // Discord closed; the next game reconnects.
                }
            }
        });
        tx
    })
}

/// Shows "title / system" with an elapsed timer.
pub fn playing(title: &str, system: &str) {
    let _ = sender().send(Some((title.into(), system.into())));
}

pub fn clear() {
    let _ = sender().send(None);
}

struct Conn(Box<dyn ReadWrite>);

trait ReadWrite: Read + Write + Send {}
impl<T: Read + Write + Send> ReadWrite for T {}

impl Conn {
    fn open() -> Option<Self> {
        for n in 0..10 {
            #[cfg(windows)]
            let stream = std::fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{n}")).ok().map(|f| Box::new(f) as Box<dyn ReadWrite>);
            #[cfg(unix)]
            let stream = {
                let dir = std::env::var("XDG_RUNTIME_DIR").or_else(|_| std::env::var("TMPDIR")).unwrap_or_else(|_| "/tmp".into());
                std::os::unix::net::UnixStream::connect(format!("{dir}/discord-ipc-{n}")).ok().map(|s| Box::new(s) as Box<dyn ReadWrite>)
            };
            if let Some(stream) = stream {
                let mut conn = Conn(stream);
                if conn.exchange(0, &serde_json::json!({ "v": 1, "client_id": APP_ID })).is_some() {
                    return Some(conn);
                }
            }
        }
        None
    }

    /// Sends one frame (opcode, length, JSON) and reads Discord's reply so its pipe never fills up.
    fn exchange(&mut self, op: u32, body: &serde_json::Value) -> Option<()> {
        let json = body.to_string();
        let mut frame = Vec::with_capacity(8 + json.len());
        frame.extend(op.to_le_bytes());
        frame.extend((json.len() as u32).to_le_bytes());
        frame.extend(json.as_bytes());
        self.0.write_all(&frame).ok()?;
        let mut head = [0u8; 8];
        self.0.read_exact(&mut head).ok()?;
        let mut reply = vec![0u8; u32::from_le_bytes(head[4..].try_into().ok()?) as usize];
        self.0.read_exact(&mut reply).ok()?;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "needs the Discord app running"]
    fn shows_activity() {
        let mut c = super::Conn::open().expect("handshake");
        let r = c.exchange(1, &serde_json::json!({"cmd":"SET_ACTIVITY","args":{"pid":std::process::id(),"activity":{"details":"Test game","state":"GBA"}},"nonce":"1"}));
        assert!(r.is_some());
        std::thread::sleep(std::time::Duration::from_secs(20));
    }
}
