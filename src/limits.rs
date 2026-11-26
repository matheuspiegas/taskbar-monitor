//! Limites de uso (janelas de 5 horas e de 7 dias) do Claude Code e do Codex.
//!
//! Fontes:
//! - Codex: endpoint de uso do ChatGPT (token em `~/.codex/auth.json`), consultado a cada poucos segundos.
//! - Claude Code, tempo real: o proprio exe roda como "status line" (`--statusline`) e grava o JSON que
//!   o Claude Code envia a cada resposta em `%APPDATA%\TaskbarMonitor\claude-status.json`; uma thread
//!   observa esse arquivo.
//! - Claude Code, sincronizacao: endpoint de uso da Anthropic (token em `~/.claude/.credentials.json`),
//!   consultado a cada ~60 s (ele devolve 429 se for consultado com muita frequencia).
//!
//! Tudo roda em threads proprias; a UI so le o resultado via `claude()` / `codex()`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::*;

/// Dado mais velho que isso (s) e considerado perdido e some da barra.
const STALE_SECS: i64 = 600;

#[derive(Clone, Copy)]
pub struct Window {
    pub pct: f64,
    /// instante (unix, s) em que a janela reinicia; 0 = desconhecido
    pub resets_at: i64,
}

#[derive(Clone, Copy, Default)]
pub struct Service {
    pub h5: Option<Window>,
    pub d7: Option<Window>,
    /// quando o dado foi obtido (unix, s); 0 = nunca
    pub at: i64,
}

impl Service {
    pub fn usable(&self) -> bool {
        self.at > 0 && now() - self.at <= STALE_SECS && (self.h5.is_some() || self.d7.is_some())
    }
}

#[derive(Default)]
struct Data {
    claude_status: Service,
    claude_api: Service,
    codex: Service,
}

static DATA: Mutex<Data> = Mutex::new(Data { claude_status: EMPTY, claude_api: EMPTY, codex: EMPTY });
const EMPTY: Service = Service { h5: None, d7: None, at: 0 };

static CLAUDE_ON: AtomicBool = AtomicBool::new(false);
static CODEX_ON: AtomicBool = AtomicBool::new(false);
static CLAUDE_SECS: AtomicU32 = AtomicU32::new(60);
static CODEX_SECS: AtomicU32 = AtomicU32::new(5);

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Janela que ja reiniciou (resets_at no passado) volta a 0%.
fn expire(mut s: Service) -> Service {
    let t = now();
    for w in [&mut s.h5, &mut s.d7].into_iter().flatten() {
        if w.resets_at > 0 && t >= w.resets_at {
            w.pct = 0.0;
            w.resets_at = 0;
        }
    }
    s
}

/// Claude Code: o dado mais recente entre a status line (tempo real) e o endpoint (sincronizado).
pub fn claude() -> Service {
    let d = DATA.lock().unwrap_or_else(|e| e.into_inner());
    expire(if d.claude_status.at >= d.claude_api.at { d.claude_status } else { d.claude_api })
}

pub fn codex() -> Service {
    expire(DATA.lock().unwrap_or_else(|e| e.into_inner()).codex)
}

/// Liga/desliga as consultas e ajusta os intervalos (chamado quando a configuracao muda).
pub fn configure(claude_on: bool, codex_on: bool, claude_secs: u32, codex_secs: u32) {
    CLAUDE_ON.store(claude_on, Relaxed);
    CODEX_ON.store(codex_on, Relaxed);
    CLAUDE_SECS.store(claude_secs, Relaxed);
    CODEX_SECS.store(codex_secs, Relaxed);
}

/// "2d 4h", "2h 14m" ou "40m".
pub fn fmt_reset(resets_at: i64) -> String {
    if resets_at <= 0 {
        return "--".into();
    }
    let s = (resets_at - now()).max(0);
    let (d, h, m) = (s / 86_400, (s % 86_400) / 3600, (s % 3600) / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{m}m")
    }
}

// ---------------- JSON minimo ----------------
// So precisamos de alguns campos; evita puxar um parser completo.

fn after_key<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let i = s.find(&pat)?;
    let r = s[i + pat.len()..].trim_start().strip_prefix(':')?;
    Some(r.trim_start())
}

/// Objeto simples (sem objetos aninhados) associado a `key`.
fn obj<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let r = after_key(s, key)?;
    if !r.starts_with('{') {
        return None;
    }
    Some(&r[..=r.find('}')?])
}

fn num(s: &str, key: &str) -> Option<f64> {
    let r = after_key(s, key)?;
    let end = r.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))).unwrap_or(r.len());
    r[..end].parse().ok()
}

fn string<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let r = after_key(s, key)?.strip_prefix('"')?;
    Some(&r[..r.find('"')?])
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// RFC 3339 ("2026-11-26T17:10:00.4+00:00") -> unix.
fn parse_iso(s: &str) -> Option<i64> {
    let n = |a: usize, l: usize| s.get(a..a + l)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0, 4)?, n(5, 2)?, n(8, 2)?, n(11, 2)?, n(14, 2)?, n(17, 2)?);
    let mut t = days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se;
    let mut rest = s.get(19..)?;
    if let Some(f) = rest.strip_prefix('.') {
        rest = f.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    if rest.len() >= 6 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let off = rest.get(1..3)?.parse::<i64>().ok()? * 3600 + rest.get(4..6)?.parse::<i64>().ok()? * 60;
        t -= sign * off;
    }
    Some(t)
}

/// Instante em unix (aceita numero em s/ms ou texto ISO).
fn time_val(o: &str, key: &str) -> i64 {
    if let Some(n) = num(o, key) {
        let n = n as i64;
        return if n > 1_000_000_000_000 { n / 1000 } else { n };
    }
    string(o, key).and_then(parse_iso).unwrap_or(0)
}

fn window(o: Option<&str>, pct_key: &str, reset_key: &str) -> Option<Window> {
    let o = o?;
    Some(Window { pct: num(o, pct_key)?.clamp(0.0, 100.0), resets_at: time_val(o, reset_key) })
}

// ---------------- Claude Code ----------------
fn home() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(Into::into)
}

pub fn status_path() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    std::path::PathBuf::from(base).join("TaskbarMonitor").join("claude-status.json")
}

/// JSON enviado pelo Claude Code a status line (campo `rate_limits`).
fn claude_from_status(s: &str, at: i64) -> Option<Service> {
    let rl = after_key(s, "rate_limits")?;
    let h5 = window(obj(rl, "five_hour"), "used_percentage", "resets_at");
    let d7 = window(obj(rl, "seven_day"), "used_percentage", "resets_at");
    (h5.is_some() || d7.is_some()).then_some(Service { h5, d7, at })
}

/// Resposta de `/api/oauth/usage`.
fn claude_from_api(s: &str) -> Option<Service> {
    let h5 = window(obj(s, "five_hour"), "utilization", "resets_at");
    let d7 = window(obj(s, "seven_day"), "utilization", "resets_at");
    (h5.is_some() || d7.is_some()).then_some(Service { h5, d7, at: now() })
}

/// Modo `--statusline`: o Claude Code executa o exe, que guarda o JSON recebido e sai sem imprimir nada.
pub fn statusline_main() {
    use std::io::Read;
    let mut s = String::new();
    let _ = std::io::stdin().read_to_string(&mut s);
    if !s.contains("rate_limits") {
        return;
    }
    let p = status_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, s).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

fn watch_claude_status() {
    let mut last = None;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if !CLAUDE_ON.load(Relaxed) {
            continue;
        }
        let p = status_path();
        let Ok(m) = std::fs::metadata(&p).and_then(|m| m.modified()) else { continue };
        if last == Some(m) {
            continue;
        }
        last = Some(m);
        let at = m.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        if let Some(svc) = std::fs::read_to_string(&p).ok().and_then(|t| claude_from_status(&t, at)) {
            DATA.lock().unwrap_or_else(|e| e.into_inner()).claude_status = svc;
        }
    }
}

fn poll_claude_api() {
    let mut conn: Option<Conn> = None;
    loop {
        let secs = CLAUDE_SECS.load(Relaxed).max(30) as u64;
        let mut wait = secs;
        if CLAUDE_ON.load(Relaxed) {
            let token = home()
                .and_then(|h| std::fs::read_to_string(h.join(".claude").join(".credentials.json")).ok())
                .and_then(|t| string(&t, "accessToken").map(str::to_owned));
            if let Some(token) = token {
                let c = conn.get_or_insert_with(|| Conn::new("api.anthropic.com"));
                let hdr = [("Authorization", format!("Bearer {token}")), ("anthropic-beta", "oauth-2025-04-20".into())];
                match c.get("/api/oauth/usage", &hdr) {
                    Some(r) if r.status == 200 => {
                        if let Some(svc) = claude_from_api(&r.body) {
                            DATA.lock().unwrap_or_else(|e| e.into_inner()).claude_api = svc;
                        }
                    }
                    Some(r) if r.status == 429 => wait = (r.retry_after as u64).clamp(secs, 900) + 5,
                    Some(_) => {}
                    None => conn = None, // reconecta na proxima volta
                }
            }
        }
        std::thread::sleep(Duration::from_secs(wait));
    }
}

// ---------------- Codex ----------------
fn codex_from_api(s: &str) -> Option<Service> {
    let mut svc = Service { at: now(), ..Default::default() };
    for (key, default_short) in [("primary_window", true), ("secondary_window", false)] {
        let Some(o) = obj(s, key) else { continue };
        let Some(win) = window(Some(o), "used_percent", "reset_at") else { continue };
        // pelo tamanho da janela: ate 1 dia = limite de 5 h; mais que isso = semanal
        let short = num(o, "limit_window_seconds").map_or(default_short, |secs| secs <= 86_400.0);
        if short {
            svc.h5 = Some(win);
        } else {
            svc.d7 = Some(win);
        }
    }
    (svc.h5.is_some() || svc.d7.is_some()).then_some(svc)
}

fn poll_codex() {
    let mut conn: Option<Conn> = None;
    loop {
        let secs = CODEX_SECS.load(Relaxed).max(5) as u64;
        let mut wait = secs;
        if CODEX_ON.load(Relaxed) {
            let dir = std::env::var_os("CODEX_HOME").map(std::path::PathBuf::from).or_else(|| home().map(|h| h.join(".codex")));
            let auth = dir.and_then(|d| std::fs::read_to_string(d.join("auth.json")).ok());
            if let Some(a) = auth {
                if let Some(token) = string(&a, "access_token") {
                    let mut hdr = vec![("Authorization", format!("Bearer {token}"))];
                    if let Some(id) = string(&a, "account_id") {
                        hdr.push(("ChatGPT-Account-Id", id.to_owned()));
                    }
                    let c = conn.get_or_insert_with(|| Conn::new("chatgpt.com"));
                    match c.get("/backend-api/wham/usage", &hdr) {
                        Some(r) if r.status == 200 => {
                            if let Some(svc) = codex_from_api(&r.body) {
                                DATA.lock().unwrap_or_else(|e| e.into_inner()).codex = svc;
                            }
                        }
                        Some(r) if r.status == 429 => wait = (r.retry_after as u64).clamp(60, 900),
                        Some(_) => wait = secs.max(30), // 401 etc.: o Codex renova o token quando for usado
                        None => conn = None,
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(wait));
    }
}

pub fn start() {
    std::thread::spawn(watch_claude_status);
    std::thread::spawn(poll_claude_api);
    std::thread::spawn(poll_codex);
}

// ---------------- HTTP (WinHTTP) ----------------
struct Resp {
    status: u32,
    retry_after: u32,
    body: String,
}

/// Sessao + conexao HTTPS reaproveitadas entre as consultas (evita novo handshake TLS a cada 5 s).
struct Conn {
    ses: *mut c_void,
    con: *mut c_void,
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

impl Conn {
    fn new(host: &str) -> Conn {
        unsafe {
            let ses = WinHttpOpen(
                PCWSTR(w("taskbar-monitor").as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
            if !ses.is_null() {
                let _ = WinHttpSetTimeouts(ses, 5000, 5000, 5000, 8000);
            }
            let con = if ses.is_null() { std::ptr::null_mut() } else { WinHttpConnect(ses, PCWSTR(w(host).as_ptr()), 443, 0) };
            Conn { ses, con }
        }
    }

    /// None = falha de rede/conexao invalida (o chamador recria a conexao).
    fn get(&self, path: &str, headers: &[(&str, String)]) -> Option<Resp> {
        if self.con.is_null() {
            return None;
        }
        unsafe {
            let req = WinHttpOpenRequest(
                self.con,
                PCWSTR(w("GET").as_ptr()),
                PCWSTR(w(path).as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null_mut(),
                WINHTTP_FLAG_SECURE,
            );
            if req.is_null() {
                return None;
            }
            let hdr: Vec<u16> = headers.iter().flat_map(|(k, v)| format!("{k}: {v}\r\n").encode_utf16().collect::<Vec<_>>()).collect();
            let out = (|| {
                WinHttpSendRequest(req, Some(&hdr), None, 0, 0, 0).ok()?;
                WinHttpReceiveResponse(req, std::ptr::null_mut()).ok()?;
                let mut status = 0u32;
                let mut len = 4u32;
                WinHttpQueryHeaders(
                    req,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some(&mut status as *mut u32 as *mut c_void),
                    &mut len,
                    std::ptr::null_mut(),
                )
                .ok()?;
                let mut ra = [0u16; 16];
                let mut ralen = std::mem::size_of_val(&ra) as u32;
                let retry_after = if WinHttpQueryHeaders(
                    req,
                    WINHTTP_QUERY_CUSTOM,
                    PCWSTR(w("Retry-After").as_ptr()),
                    Some(ra.as_mut_ptr() as *mut c_void),
                    &mut ralen,
                    std::ptr::null_mut(),
                )
                .is_ok()
                {
                    String::from_utf16_lossy(&ra[..(ralen as usize / 2).min(ra.len())]).trim().parse().unwrap_or(0)
                } else {
                    0
                };
                let mut body = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let mut n = 0u32;
                    WinHttpReadData(req, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut n).ok()?;
                    if n == 0 || body.len() > 1 << 20 {
                        break;
                    }
                    body.extend_from_slice(&buf[..n as usize]);
                }
                Some(Resp { status, retry_after, body: String::from_utf8_lossy(&body).into_owned() })
            })();
            let _ = WinHttpCloseHandle(req);
            out
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        unsafe {
            for h in [self.con, self.ses] {
                if !h.is_null() {
                    let _ = WinHttpCloseHandle(h);
                }
            }
        }
    }
}
