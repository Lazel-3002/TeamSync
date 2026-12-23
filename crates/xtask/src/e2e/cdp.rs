//! Minimal synchronous Chrome DevTools Protocol client and an app-instance
//! driver. Every instance runs in its own throw-away profile under
//! `target/e2e/` (`TEAMSYNC_USER_DATA_DIR`), never the real
//! `%APPDATA%\TeamSync`, with fake media devices and Supabase disabled.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// Injected before the page's own scripts: keeps every RTCPeerConnection and
/// AudioWorklet processor name so tests can read ICE state, RTP stats and the
/// audio chain (the Rust UI has no JS globals).
const INSTRUMENT: &str = r#"(() => {
  const O = window.RTCPeerConnection;
  if (!O || O.__e2e) return;
  // Kayıtlı tercih yokken sistem dili seçilir; testler İngilizce arayüze bakar.
  try { if (!localStorage.getItem('teamsync_language')) localStorage.setItem('teamsync_language', 'en'); } catch {}
  const pcs = [];
  Object.defineProperty(window, '__e2ePcs', { value: pcs });
  function P(...a) { const pc = new O(...a); pcs.push(pc); return pc; }
  P.prototype = O.prototype;
  P.generateCertificate = O.generateCertificate;
  P.__e2e = true;
  window.RTCPeerConnection = P;
  // Açılan mikrofonlar: odadan çıkınca bırakıldı mı?
  const md = navigator.mediaDevices;
  if (md) {
    const streams = [];
    Object.defineProperty(window, '__e2eStreams', { value: streams });
    const gum = md.getUserMedia.bind(md);
    md.getUserMedia = async c => { const s = await gum(c); streams.push(s); return s; };
    const screens = [];
    Object.defineProperty(window, '__e2eScreens', { value: screens });
    const gdm = md.getDisplayMedia.bind(md);
    md.getDisplayMedia = async c => { const s = await gdm(c); screens.push(s); return s; };
  }
  // AudioWorklet processors in the mic chain (RNNoise is "teamsync-rnnoise").
  const W = window.AudioWorkletNode;
  if (W) {
    const names = [];
    Object.defineProperty(window, '__e2eWorklets', { value: names });
    function N(ctx, name, ...rest) { const n = new W(ctx, name, ...rest); names.push(name); return n; }
    N.prototype = W.prototype;
    window.AudioWorkletNode = N;
  }
})();"#;

pub struct Cdp {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    next: u64,
    /// Uncaught exceptions, wasm panics, console errors, network log errors.
    pub errors: Vec<String>,
}

fn http_get(port: u16, path: &str) -> Result<String> {
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")?;
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).into_owned();
    Ok(text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

impl Cdp {
    fn connect(url: &str) -> Result<Cdp> {
        let (ws, _) = tungstenite::connect(url).with_context(|| format!("connect {url}"))?;
        if let MaybeTlsStream::Plain(s) = ws.get_ref() {
            s.set_read_timeout(Some(Duration::from_millis(500)))?;
        }
        Ok(Cdp { ws, next: 0, errors: Vec::new() })
    }

    fn on_event(&mut self, v: &Value) {
        let p = &v["params"];
        match v["method"].as_str() {
            Some("Runtime.exceptionThrown") => {
                let d = &p["exceptionDetails"];
                let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("?");
                self.errors.push(format!("EXC {}", text.lines().next().unwrap_or("")));
            }
            Some("Runtime.consoleAPICalled") if p["type"] == "error" => {
                let args: Vec<String> = p["args"].as_array().into_iter().flatten().map(|a| a["value"].as_str().map(str::to_string).unwrap_or_else(|| a["description"].as_str().unwrap_or("").to_string())).collect();
                self.errors.push(format!("ERR {}", args.join(" ")));
            }
            Some("Log.entryAdded") if p["entry"]["level"] == "error" => {
                self.errors.push(format!("LOG {}", p["entry"]["text"].as_str().unwrap_or("")));
            }
            _ => {}
        }
    }

    /// Drains pending events (exceptions, console errors).
    pub fn pump(&mut self) {
        loop {
            match self.ws.read() {
                Ok(Message::Text(t)) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                        self.on_event(&v);
                    }
                }
                Ok(_) => {}
                Err(_) => return,
            }
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        let id = self.next;
        self.ws.send(Message::Text(json!({ "id": id, "method": method, "params": params }).to_string()))?;
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if Instant::now() > deadline {
                bail!("CDP {method}: no answer");
            }
            match self.ws.read() {
                Ok(Message::Text(t)) => {
                    let v: Value = serde_json::from_str(&t)?;
                    if v["id"].as_u64() == Some(id) {
                        if let Some(e) = v.get("error") {
                            bail!("CDP {method}: {e}");
                        }
                        return Ok(v["result"].clone());
                    }
                    self.on_event(&v);
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}

pub struct Peer {
    pub name: String,
    pub cdp: Cdp,
    child: Child,
    profile: PathBuf,
}

impl Peer {
    pub fn launch(exe: &Path, root: &Path, name: &str, port: u16) -> Result<Peer> {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let profile = super::profiles_dir(root).join(format!("{port}-{stamp}"));
        std::fs::create_dir_all(&profile)?;
        let child = Command::new(exe)
            .env("TEAMSYNC_USER_DATA_DIR", &profile)
            .env("TEAMSYNC_REMOTE_DEBUG_PORT", port.to_string())
            .env("TEAMSYNC_E2E_OFFLINE", "1")
            .env("TEAMSYNC_FAKE_MEDIA", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("start {}", exe.display()))?;
        let mut peer = Peer { name: name.to_string(), cdp: connect_page(port)?, child, profile };
        peer.cdp.call("Runtime.enable", json!({}))?;
        peer.cdp.call("Log.enable", json!({}))?;
        peer.cdp.call("Page.enable", json!({}))?;
        peer.cdp.call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": INSTRUMENT }))?;
        peer.cdp.call("Page.reload", json!({ "ignoreCache": true }))?;
        std::thread::sleep(Duration::from_millis(800));
        peer.wait("document.readyState === 'complete' && !!document.documentElement.dataset.theme", 30, "boot")?;
        Ok(peer)
    }

    /// Evaluates `expr` (awaiting a returned promise) and returns its value.
    pub fn eval(&mut self, expr: &str) -> Result<Value> {
        let r = self.cdp.call("Runtime.evaluate", json!({ "expression": expr, "returnByValue": true, "awaitPromise": true, "userGesture": true }))?;
        if let Some(ex) = r.get("exceptionDetails") {
            bail!("[{}] eval failed: {}", self.name, ex["exception"]["description"].as_str().or(ex["text"].as_str()).unwrap_or("?"));
        }
        Ok(r["result"]["value"].clone())
    }

    /// Polls `expr` until it is truthy; returns that value.
    pub fn wait(&mut self, expr: &str, secs: u64, label: &str) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut last_err = None;
        while Instant::now() < deadline {
            match self.eval(expr) {
                Ok(v) if truthy(&v) => return Ok(v),
                Ok(_) => {}
                Err(e) => last_err = Some(e),
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Err(anyhow!("[{}] timed out after {secs}s waiting for {label}{}", self.name, last_err.map(|e| format!(" ({e})")).unwrap_or_default()))
    }

    pub fn click(&mut self, selector: &str) -> Result<()> {
        let sel = serde_json::to_string(selector)?;
        let ok = self.eval(&format!("(() => {{ const e = document.querySelector({sel}); if (!e) return false; e.click(); return true; }})()"))?;
        if ok != Value::Bool(true) {
            bail!("[{}] nothing to click: {selector}", self.name);
        }
        Ok(())
    }

    pub fn set_value(&mut self, selector: &str, value: &str) -> Result<()> {
        let (sel, val) = (serde_json::to_string(selector)?, serde_json::to_string(value)?);
        let ok = self.eval(&format!("(() => {{ const e = document.querySelector({sel}); if (!e) return false; e.value = {val}; e.dispatchEvent(new Event('input', {{ bubbles: true }})); return true; }})()"))?;
        if ok != Value::Bool(true) {
            bail!("[{}] no input: {selector}", self.name);
        }
        Ok(())
    }

    pub fn text(&mut self, selector: &str) -> Result<String> {
        let sel = serde_json::to_string(selector)?;
        Ok(self.eval(&format!("document.querySelector({sel})?.textContent?.trim() || ''"))?.as_str().unwrap_or("").to_string())
    }

    /// Signs in as a new local account and waits for a settled friend id.
    pub fn login(&mut self) -> Result<String> {
        // Hesap listesi okunmadan basılırsa liste gelince ad adımı yeniden açılır.
        self.wait("['step-name', 'step-accounts'].some(i => { const e = document.getElementById(i); return !!e && !e.classList.contains('hidden'); })", 20, "login screen")?;
        self.click("#btn-new-account")?;
        std::thread::sleep(Duration::from_millis(400));
        let name = self.name.clone();
        self.set_value("#name", &name)?;
        self.click("#btn-next-name")?;
        self.wait("document.body.classList.contains('shell-active')", 30, "shell")?;
        // The id can still change right after the name step; wait until two
        // reads in a row agree.
        let read = "(t => /^KNK-/.test(t) ? t : '')(document.getElementById('my-friend-id')?.textContent?.trim() || '')";
        let mut last = String::new();
        for _ in 0..30 {
            let id = self.eval(read)?.as_str().unwrap_or("").to_string();
            if !id.is_empty() && id == last {
                return Ok(id);
            }
            last = id;
            std::thread::sleep(Duration::from_millis(1500));
        }
        bail!("[{}] friend id never settled (last: {last:?})", self.name)
    }

    /// Fails on wasm panics and uncaught exceptions seen so far (network
    /// noise such as an unreachable public broker is only printed).
    pub fn assert_clean(&mut self) -> Result<()> {
        self.cdp.pump();
        let bad: Vec<&String> = self.cdp.errors.iter().filter(|e| e.starts_with("EXC") || e.contains("panic")).collect();
        if !bad.is_empty() {
            bail!("[{}] page errors:\n  {}", self.name, bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n  "));
        }
        Ok(())
    }

    pub fn noise(&self) -> Vec<String> {
        let mut v: Vec<String> = self.cdp.errors.iter().filter(|e| !(e.starts_with("EXC") || e.contains("panic"))).cloned().collect();
        v.dedup();
        v
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // WebView2 may hold the profile a moment longer; leftovers are
        // removed at the start of the next run.
        for _ in 0..10 {
            if std::fs::remove_dir_all(&self.profile).is_ok() || !self.profile.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn connect_page(port: u16) -> Result<Cdp> {
    let deadline = Instant::now() + Duration::from_secs(40);
    while Instant::now() < deadline {
        if let Ok(body) = http_get(port, "/json/list") {
            if let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&body) {
                let page = list.iter().find(|t| {
                    let url = t["url"].as_str().unwrap_or("");
                    t["type"] == "page" && (url == "http://tauri.localhost/" || url.starts_with("http://tauri.localhost/index.html") || url.starts_with("http://tauri.localhost/?"))
                });
                if let Some(ws) = page.and_then(|p| p["webSocketDebuggerUrl"].as_str()) {
                    return Cdp::connect(ws);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    bail!("no main page target on CDP port {port}")
}
