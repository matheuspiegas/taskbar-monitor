#![windows_subsystem = "windows"]

mod config;
mod limits;
mod metrics;

use config::{Col, Config, FontChoice, Layout, ThemePref};
use metrics::*;
use std::cell::RefCell;
use std::ffi::c_void;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_MAIN: usize = 1;
const TIMER_HOVER: usize = 2;
const HOVER_POLL_MS: u32 = 250;

const ID_AUTOSTART: usize = 100;
const ID_EXIT: usize = 101;
const ID_EDIT: usize = 102;
const ID_ALLMON: usize = 103;
const ID_COL: usize = 200; // + indice em Col::ALL
const ID_INTERVAL: usize = 300; // + indice em INTERVALS
const ID_THEME: usize = 400; // + 0 auto, 1 escuro, 2 claro
const ID_FONT: usize = 500; // + indice em FontChoice::ALL
const ID_LAYOUT: usize = 600; // + indice em Layout::ALL

const INTERVALS: [(u32, &str); 3] = [(500, "0,5 s"), (1000, "1 s"), (2000, "2 s")];

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_NAME: PCWSTR = w!("TaskbarMonitor");

// Popup de processos (px a 100% DPI)
const POP_PAD: i32 = 14;
const POP_COL_W: i32 = 196;
const POP_GAP: i32 = 16;
const POP_ROW_H: i32 = 20;
const POP_HEAD_H: i32 = 24;
const POP_W: i32 = POP_PAD * 2 + POP_COL_W * 2 + POP_GAP;
const POP_H: i32 = POP_PAD * 2 + POP_HEAD_H + POP_ROW_H * 5;
const POP_LIM_GAP: i32 = 8;

/// Altura do popup: listas de processos + (se houver) a secao de limites de uso.
fn pop_height(lim_rows: i32) -> i32 {
    if lim_rows > 0 {
        POP_H + POP_LIM_GAP + POP_HEAD_H + POP_ROW_H * lim_rows
    } else {
        POP_H
    }
}

fn lim_rows(cfg: &Config) -> i32 {
    cfg.enabled(Col::Claude) as i32 + cfg.enabled(Col::Codex) as i32
}

// Inter embutida no executavel (licenca OFL em assets/Inter-LICENSE.txt)
/// Mascara alfa 128x128 (8 bits) dos icones do Claude Code e do Codex (lobehub/icons, MIT).
static ICON_CLAUDE: &[u8] = include_bytes!("../assets/claudecode.a8");
static ICON_CODEX: &[u8] = include_bytes!("../assets/codex.a8");
const ICON_SRC: usize = 128;
const CLAUDE_ORANGE: COLORREF = rgb(0xD9, 0x77, 0x57);

static INTER_REGULAR: &[u8] = include_bytes!("../assets/Inter-Regular.ttf");
static INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/Inter-SemiBold.ttf");

static TASKBAR_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

// ---------------- Tema ----------------
const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

#[derive(Clone, Copy)]
struct Theme {
    label: COLORREF,
    text: COLORREF,
    ok: COLORREF,
    warn: COLORREF,
    crit: COLORREF,
    pop_bg: COLORREF,
    pop_text: COLORREF,
    pop_dim: COLORREF,
}

static DARK: Theme = Theme {
    label: rgb(180, 180, 180),
    text: rgb(240, 240, 240),
    ok: rgb(74, 222, 128),
    warn: rgb(250, 204, 21),
    crit: rgb(248, 113, 113),
    pop_bg: rgb(36, 36, 38),
    pop_text: rgb(240, 240, 240),
    pop_dim: rgb(160, 160, 166),
};

static LIGHT: Theme = Theme {
    label: rgb(96, 96, 96),
    text: rgb(28, 28, 28),
    ok: rgb(22, 163, 74),
    warn: rgb(202, 138, 4),
    crit: rgb(220, 38, 38),
    pop_bg: rgb(249, 249, 249),
    pop_text: rgb(28, 28, 28),
    pop_dim: rgb(100, 100, 106),
};

/// O Windows esta em tema claro? (a taskbar segue SystemUsesLightTheme)
unsafe fn system_light() -> bool {
    let mut v = 0u32;
    let mut sz = 4u32;
    RegGetValueW(
        HKEY_CURRENT_USER,
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        w!("SystemUsesLightTheme"),
        RRF_RT_REG_DWORD,
        None,
        Some(&mut v as *mut u32 as *mut c_void),
        Some(&mut sz),
    )
    .is_ok()
        && v == 1
}

// ---------------- Estado ----------------
#[derive(Clone, Copy)]
enum Level {
    Ok,
    Warn,
    Crit,
}

fn level(v: u32, warn: u32, crit: u32) -> Level {
    if v >= crit {
        Level::Crit
    } else if v >= warn {
        Level::Warn
    } else {
        Level::Ok
    }
}

struct ColData {
    label: &'static str,
    value: String, // layout padrao
    flat: String,  // layouts compacto/linha unica (sem linha de detalhe)
    level: Option<Level>,
    sub: String, // linha de detalhe do layout padrao
    icon: Option<Col>, // coluna com icone a esquerda (Claude Code / Codex)
    lines: Vec<(&'static str, String, Option<Level>)>, // limites: ("5h", "9%", nivel) e ("7d", ...)
}

struct Fonts {
    label: HFONT,    // rotulos e detalhes
    value: HFONT,    // valores
    pop_head: HFONT, // titulos do popup
    pop_row: HFONT,  // linhas do popup
}

#[derive(Default)]
struct Hover {
    polls: u32,
    base: Option<Snap>,
    top: Option<Top>,
}

struct State {
    cfg: Config,
    cfg_mtime: Option<std::time::SystemTime>,
    light: bool,
    nvml: Option<Nvml>,
    prev_cpu: (u64, u64, u64),         // idle, kernel, user
    prev_net: Option<(u64, u64, u64)>, // rx, tx, tick (ms)
    cols: Vec<ColData>,
    col_w: Vec<i32>, // largura de cada coluna em px reais (medida com a fonte/layout atuais)
    fonts: Fonts,
    fonts_key: (FontChoice, Layout, i32),
    popup: HWND,
    hover: Hover,
    menu_open: bool,
    extra: Vec<HWND>, // overlays nas barras dos outros monitores
}

impl State {
    fn theme(&self) -> &'static Theme {
        if self.light {
            &LIGHT
        } else {
            &DARK
        }
    }
    fn width(&self) -> i32 {
        self.col_w.iter().sum()
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Acesso ao estado sem derrubar o app caso ele ja esteja emprestado (mensagens reentrantes).
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn fmt_rate(bytes_per_s: f64) -> String {
    if bytes_per_s >= 1_048_576.0 {
        format!("{:.1} MB/s", bytes_per_s / 1_048_576.0)
    } else {
        format!("{:.0} KB/s", bytes_per_s / 1024.0)
    }
}

fn gb(b: u64) -> f64 {
    b as f64 / 1_073_741_824.0
}

fn fmt_mem(b: u64) -> String {
    if b >= 1_073_741_824 {
        format!("{:.1} GB", gb(b))
    } else {
        format!("{:.0} MB", b as f64 / 1_048_576.0)
    }
}

unsafe fn sample(st: &mut State) {
    // CPU
    let now = cpu_times();
    let di = now.0.saturating_sub(st.prev_cpu.0);
    let total = now.1.saturating_sub(st.prev_cpu.1) + now.2.saturating_sub(st.prev_cpu.2);
    let cpu = if total > 0 { ((total - di.min(total)) * 100 / total) as u32 } else { 0 };
    st.prev_cpu = now;

    // RAM
    let mut ms = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = GlobalMemoryStatusEx(&mut ms);

    // GPU
    let gpu = st.nvml.as_ref().and_then(|n| n.read());

    // Rede (so se a coluna estiver ativa)
    let (mut down, mut up) = (0.0, 0.0);
    if st.cfg.enabled(Col::Net) {
        let (rx, tx) = net_totals();
        let tick = GetTickCount64();
        if let Some((prx, ptx, pt)) = st.prev_net {
            if tick > pt {
                let dt = (tick - pt) as f64 / 1000.0;
                down = rx.saturating_sub(prx) as f64 / dt;
                up = tx.saturating_sub(ptx) as f64 / dt;
            }
        }
        st.prev_net = Some((rx, tx, tick));
    } else {
        st.prev_net = None;
    }

    let c = &st.cfg;
    let lv = |v: u32| Some(level(v, c.warn, c.crit));
    let mut cols = Vec::new();
    for &col in &c.cols {
        let (label, value, lvl, sub): (&'static str, String, Option<Level>, String) = match col {
            Col::Cpu => ("CPU", format!("{cpu}%"), lv(cpu), String::new()),
            Col::Ram => {
                let (used, tot) = (ms.ullTotalPhys - ms.ullAvailPhys, ms.ullTotalPhys);
                let p = ms.dwMemoryLoad;
                ("RAM", format!("{p}%"), lv(p), format!("{:.1}/{:.0} GB", gb(used), gb(tot)))
            }
            Col::Gpu => match &gpu {
                Some(g) => ("GPU", format!("{}%", g.util), lv(g.util), String::new()),
                None => ("GPU", "--".into(), None, String::new()),
            },
            Col::Vram => match &gpu {
                Some(g) => {
                    let p = if g.vram_total > 0 { (g.vram_used * 100 / g.vram_total) as u32 } else { 0 };
                    ("VRAM", format!("{p}%"), lv(p), format!("{:.1}/{:.0} GB", gb(g.vram_used), gb(g.vram_total)))
                }
                None => ("VRAM", "--".into(), None, String::new()),
            },
            Col::Temp => match &gpu {
                Some(g) => (
                    "TEMP(GPU)",
                    format!("{}\u{b0}C", g.temp),
                    Some(level(g.temp, c.temp_warn, c.temp_crit)),
                    String::new(),
                ),
                None => ("TEMP(GPU)", "--".into(), None, String::new()),
            },
            Col::Net => (
                "REDE",
                format!("\u{2193} {}", fmt_rate(down)),
                None,
                format!("\u{2191} {}", fmt_rate(up)),
            ),
            Col::Claude | Col::Codex => ("", String::new(), None, String::new()),
        };
        let flat = if col == Col::Net {
            format!("\u{2193}{} \u{2191}{}", fmt_rate(down), fmt_rate(up))
        } else {
            value.clone()
        };
        let icon = has_icon(col).then_some(col);
        let lines = match col {
            Col::Claude | Col::Codex => {
                let svc = if col == Col::Claude { limits::claude() } else { limits::codex() };
                let row = |tag: &'static str, w: Option<limits::Window>| match w {
                    Some(w) if svc.usable() => {
                        let p = w.pct.round() as u32;
                        (tag, format!("{p}%"), lv(p))
                    }
                    _ => (tag, "--".to_string(), None),
                };
                vec![row("5h", svc.h5), row("7d", svc.d7)]
            }
            _ => vec![],
        };
        cols.push(ColData { label, value, flat, level: lvl, sub, icon, lines });
    }
    st.cols = cols;
}

fn level_color(th: &Theme, l: Option<Level>) -> COLORREF {
    match l {
        None => th.text,
        Some(Level::Ok) => th.ok,
        Some(Level::Warn) => th.warn,
        Some(Level::Crit) => th.crit,
    }
}

// ---------------- Fontes e medidas ----------------
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

unsafe fn make_fonts(font: FontChoice, layout: Layout, d: i32) -> Fonts {
    let (lf, lw, vf, vw) = font.faces();
    let (lpx, vpx) = layout.font_px();
    let mk = |px: i32, face: &str, weight: i32| {
        let f = wide(face);
        CreateFontW(
            -(px * d / 96),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            DEFAULT_PITCH.0 as u32,
            PCWSTR(f.as_ptr()),
        )
    };
    Fonts { label: mk(lpx, lf, lw), value: mk(vpx, vf, vw), pop_head: mk(11, vf, vw), pop_row: mk(12, lf, lw) }
}

unsafe fn delete_fonts(f: &Fonts) {
    for h in [f.label, f.value, f.pop_head, f.pop_row] {
        let _ = DeleteObject(h.into());
    }
}

/// (rotulo, valor, detalhe, valor "flat") com o maior texto possivel, para dimensionar a coluna.
fn template(c: Col) -> (&'static str, &'static str, &'static str, &'static str) {
    match c {
        Col::Cpu => ("CPU", "100%", "", "100%"),
        Col::Ram => ("RAM", "100%", "99.9/99 GB", "100%"),
        Col::Gpu => ("GPU", "100%", "", "100%"),
        Col::Vram => ("VRAM", "100%", "99.9/99 GB", "100%"),
        Col::Temp => ("TEMP(GPU)", "100\u{b0}C", "", "100\u{b0}C"),
        Col::Net => ("REDE", "\u{2193} 999.9 MB/s", "\u{2191} 999.9 MB/s", "\u{2193}999.9 MB/s \u{2191}999.9 KB/s"),
        Col::Claude | Col::Codex => ("5h", "100%", "7d 100%", "100%"),
    }
}

unsafe fn text_w(mem: HDC, font: HFONT, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let t: Vec<u16> = text.encode_utf16().collect();
    let mut sz = SIZE::default();
    SelectObject(mem, font.into());
    let _ = GetTextExtentPoint32W(mem, &t, &mut sz);
    sz.cx
}

/// (altura, ascent) da fonte
unsafe fn text_metrics(mem: HDC, font: HFONT) -> (i32, i32) {
    let mut tm = TEXTMETRICW::default();
    SelectObject(mem, font.into());
    let _ = GetTextMetricsW(mem, &mut tm);
    (tm.tmHeight, tm.tmAscent)
}

fn pad(d: i32, layout: Layout) -> i32 {
    let px = if layout == Layout::Inline { 6 } else { 8 };
    px * d / 96
}

fn inline_gap(d: i32) -> i32 {
    5 * d / 96
}

fn has_icon(c: Col) -> bool {
    matches!(c, Col::Claude | Col::Codex)
}

/// Lado do icone em px reais.
fn icon_px(layout: Layout, d: i32) -> i32 {
    (match layout {
        Layout::Standard => 26,
        Layout::Compact => 22,
        Layout::Inline => 17,
    }) * d
        / 96
}

/// Largura extra de uma coluna com icone: margem esquerda + icone.
fn icon_extra(layout: Layout, d: i32) -> i32 {
    pad(d, layout) + icon_px(layout, d)
}

/// Reduz a mascara 128x128 para `size` x `size` (media por area).
fn scale_alpha(src: &[u8], size: i32) -> Vec<u8> {
    let n = size.max(1) as usize;
    let mut out = vec![0u8; n * n];
    for y in 0..n {
        let (y0, y1) = (y * ICON_SRC / n, ((y + 1) * ICON_SRC / n).max(y * ICON_SRC / n + 1));
        for x in 0..n {
            let (x0, x1) = (x * ICON_SRC / n, ((x + 1) * ICON_SRC / n).max(x * ICON_SRC / n + 1));
            let mut sum = 0u32;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    sum += src[sy * ICON_SRC + sx] as u32;
                }
            }
            out[y * n + x] = (sum / ((y1 - y0) * (x1 - x0)) as u32) as u8;
        }
    }
    out
}

/// Recria as fontes (se fonte/layout/DPI mudaram) e mede a largura de cada coluna.
unsafe fn relayout(st: &mut State, d: i32) {
    let key = (st.cfg.font, st.cfg.layout, d);
    if st.fonts_key != key {
        delete_fonts(&st.fonts);
        st.fonts = make_fonts(key.0, key.1, d);
        st.fonts_key = key;
    }
    let screen = GetDC(None);
    let mem = CreateCompatibleDC(Some(screen));
    let f = &st.fonts;
    st.col_w = st
        .cfg
        .cols
        .iter()
        .map(|&c| {
            let (label, value, sub, flat) = template(c);
            let lw = text_w(mem, f.label, label);
            let gap = 2 * inline_gap(d);
            let seg = text_w(mem, f.label, "7d").max(text_w(mem, f.label, "5h")) + gap + text_w(mem, f.value, "100%");
            let inner = match st.cfg.layout {
                _ if has_icon(c) && st.cfg.layout == Layout::Inline => 2 * seg + 3 * inline_gap(d),
                _ if has_icon(c) => seg,
                Layout::Standard => lw.max(text_w(mem, f.value, value)).max(text_w(mem, f.label, sub)),
                Layout::Compact => lw.max(text_w(mem, f.value, flat)),
                Layout::Inline => lw + inline_gap(d) + text_w(mem, f.value, flat),
            };
            inner + 2 * pad(d, st.cfg.layout) + if has_icon(c) { icon_extra(st.cfg.layout, d) } else { 0 }
        })
        .collect();
    let _ = DeleteDC(mem);
    ReleaseDC(None, screen);
}

// ---------------- Tema / aplicacao de configuracao ----------------
unsafe fn apply_theme(st: &mut State, force: bool) {
    let light = match st.cfg.theme {
        ThemePref::Dark => false,
        ThemePref::Light => true,
        ThemePref::Auto => system_light(),
    };
    if light != st.light || force {
        st.light = light;
    }
}

/// Reaplica configuracao: tema, fontes, medidas, amostragem, timer e tamanho.
unsafe fn apply(hwnd: HWND) {
    let d = dpi(hwnd);
    with_state(|st| {
        apply_theme(st, true);
        configure_limits(&st.cfg);
        relayout(st, d);
        sample(st);
        SetTimer(Some(hwnd), TIMER_MAIN, st.cfg.interval_ms, None);
    });
    place(hwnd);
    render_overlay(hwnd);
}

fn configure_limits(cfg: &Config) {
    limits::configure(cfg.enabled(Col::Claude), cfg.enabled(Col::Codex), cfg.claude_secs, cfg.codex_secs);
}

unsafe fn dpi(hwnd: HWND) -> i32 {
    GetDpiForWindow(hwnd).max(96) as i32
}

// ---------------- Posicionamento ----------------
unsafe fn place(hwnd: HWND) {
    let tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default();
    if tray.0.is_null() {
        return;
    }
    // A janela e filha da taskbar: coordenadas relativas a area cliente dela
    if GetParent(hwnd).ok() != Some(tray) {
        let _ = SetParent(hwnd, Some(tray));
    }
    let mut r = RECT::default();
    if GetClientRect(tray, &mut r).is_err() {
        return;
    }
    let d = dpi(hwnd);
    let width = with_state(|st| st.width()).unwrap_or(300).max(1);
    let _ = SetWindowPos(hwnd, Some(HWND_TOP), 8 * d / 96, 0, width, r.bottom - r.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    sync_extra();
}

unsafe fn secondary_trays() -> Vec<HWND> {
    let mut v = Vec::new();
    let mut prev: Option<HWND> = None;
    while let Ok(h) = FindWindowExW(None, prev, w!("Shell_SecondaryTrayWnd"), PCWSTR::null()) {
        if h.0.is_null() {
            break;
        }
        v.push(h);
        prev = Some(h);
    }
    v
}

/// Cria/remove/posiciona os overlays das barras dos outros monitores conforme a configuracao.
unsafe fn sync_extra() {
    let Some((want, mut extra, width)) =
        with_state(|st| (st.cfg.all_monitors, std::mem::take(&mut st.extra), st.width().max(1)))
    else {
        return;
    };
    extra.retain(|h| IsWindow(Some(*h)).as_bool());
    let trays = if want { secondary_trays() } else { Vec::new() };
    extra.retain(|h| {
        let keep = GetParent(*h).ok().is_some_and(|p| trays.contains(&p));
        if !keep {
            let _ = DestroyWindow(*h);
        }
        keep
    });
    if let Ok(hinst) = GetModuleHandleW(None) {
        for t in &trays {
            if extra.iter().any(|h| GetParent(*h).ok() == Some(*t)) {
                continue;
            }
            if let Ok(h) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE,
                w!("TaskbarMonitorSec"),
                w!("Taskbar Monitor"),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                100,
                40,
                Some(*t),
                None,
                Some(hinst.into()),
                None,
            ) {
                extra.push(h);
            }
        }
    }
    for h in &extra {
        let Ok(t) = GetParent(*h) else { continue };
        let mut r = RECT::default();
        if GetClientRect(t, &mut r).is_err() {
            continue;
        }
        let d = dpi(*h);
        let _ = SetWindowPos(*h, Some(HWND_TOP), 8 * d / 96, 0, width, r.bottom - r.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    with_state(|st| st.extra = extra);
}

// ---------------- Autostart ----------------
unsafe fn autostart_enabled() -> bool {
    RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, RRF_RT_REG_SZ, None, None, None).is_ok()
}

unsafe fn set_autostart(on: bool) {
    if on {
        let exe = std::env::current_exe().unwrap_or_default();
        let val: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_NAME,
            REG_SZ.0,
            Some(val.as_ptr() as *const c_void),
            (val.len() * 2) as u32,
        );
    } else {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME);
    }
}

// ---------------- Bandeja ----------------
const WM_TRAY: u32 = WM_APP + 1;

unsafe fn tray_icon(hwnd: HWND, action: NOTIFY_ICON_MESSAGE) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        ..Default::default()
    };
    if let Ok(h) = GetModuleHandleW(None) {
        // recurso 1 = icone embutido (app.rc)
        if let Ok(icon) = LoadIconW(Some(h.into()), PCWSTR(1 as *const u16)) {
            nid.hIcon = icon;
        }
    }
    for (d, c) in nid.szTip.iter_mut().zip("Taskbar Monitor".encode_utf16()) {
        *d = c;
    }
    let _ = Shell_NotifyIconW(action, &nid);
}

// ---------------- Menu de contexto ----------------
/// Menus atualmente abertos; usado pelo hook para manter o menu aberto ao clicar nas opcoes.
struct MenuCtx {
    owner: HWND,
    main: HMENU,
    cols: HMENU,
    interval: HMENU,
    theme: HMENU,
    font: HMENU,
    layout: HMENU,
    selected: usize, // ultimo item destacado (para Enter)
}

thread_local! {
    static MENU: RefCell<Option<MenuCtx>> = const { RefCell::new(None) };
}

/// Itens que nao fecham o menu ao serem acionados (tudo, exceto "Sair" e "Editar").
fn is_sticky(id: usize) -> bool {
    id != 0 && id != ID_EXIT && id != ID_EDIT
}

unsafe fn add_item(menu: HMENU, id: usize, text: &str) {
    let t = wide(text);
    let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(t.as_ptr()));
}

unsafe fn add_submenu(menu: HMENU, sub: HMENU, text: &str) {
    let t = wide(text);
    let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(t.as_ptr()));
}

unsafe fn set_check(menu: HMENU, id: usize, on: bool) {
    let _ = CheckMenuItem(menu, id as u32, (MF_BYCOMMAND | if on { MF_CHECKED } else { MF_UNCHECKED }).0);
}

unsafe fn set_radio(menu: HMENU, first: usize, count: usize, selected: usize) {
    let _ = CheckMenuRadioItem(
        menu,
        first as u32,
        (first + count - 1) as u32,
        (first + selected) as u32,
        MF_BYCOMMAND.0,
    );
}

/// Atualiza as marcas (check/radio) de todos os menus conforme a configuracao atual.
unsafe fn refresh_menu() {
    let Some(cfg) = with_state(|st| st.cfg.clone()) else { return };
    MENU.with(|m| {
        let Ok(b) = m.try_borrow() else { return };
        let Some(ctx) = b.as_ref() else { return };
        for (i, c) in Col::ALL.iter().enumerate() {
            set_check(ctx.cols, ID_COL + i, cfg.enabled(*c));
        }
        let iv = INTERVALS.iter().position(|(ms, _)| *ms == cfg.interval_ms).unwrap_or(1);
        set_radio(ctx.interval, ID_INTERVAL, INTERVALS.len(), iv);
        let th = match cfg.theme {
            ThemePref::Auto => 0,
            ThemePref::Dark => 1,
            ThemePref::Light => 2,
        };
        set_radio(ctx.theme, ID_THEME, 3, th);
        let f = FontChoice::ALL.iter().position(|x| *x == cfg.font).unwrap_or(0);
        set_radio(ctx.font, ID_FONT, FontChoice::ALL.len(), f);
        let l = Layout::ALL.iter().position(|x| *x == cfg.layout).unwrap_or(0);
        set_radio(ctx.layout, ID_LAYOUT, Layout::ALL.len(), l);
        set_check(ctx.main, ID_AUTOSTART, autostart_enabled());
        set_check(ctx.main, ID_ALLMON, cfg.all_monitors);
    });

    // forca o redesenho das janelas de menu abertas (classe "#32768"), senao as marcas
    // so aparecem no proximo movimento do mouse
    let mut prev: Option<HWND> = None;
    while let Ok(h) = FindWindowExW(None, prev, w!("#32768"), PCWSTR::null()) {
        if h.0.is_null() {
            break;
        }
        let _ = InvalidateRect(Some(h), None, true);
        let _ = UpdateWindow(h);
        prev = Some(h);
    }
}

/// Hook do loop modal de menu: captura o clique (ou Enter) em itens "sticky", executa a acao
/// e engole a mensagem, de modo que o menu continue aberto.
unsafe extern "system" fn menu_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    const MSGF_MENU: i32 = 2;
    if code == MSGF_MENU {
        let msg = &*(lp.0 as *const MSG);
        let mut hit: Option<(HWND, usize)> = None;
        if msg.message == WM_LBUTTONUP {
            MENU.with(|m| {
                let Ok(b) = m.try_borrow() else { return };
                let Some(ctx) = b.as_ref() else { return };
                for menu in [ctx.main, ctx.cols, ctx.interval, ctx.theme, ctx.font, ctx.layout] {
                    let idx = MenuItemFromPoint(Some(ctx.owner), menu, msg.pt);
                    if idx >= 0 {
                        let id = GetMenuItemID(menu, idx);
                        if id != u32::MAX && id != 0 {
                            hit = Some((ctx.owner, id as usize));
                            return;
                        }
                    }
                }
            });
        } else if msg.message == WM_KEYDOWN && msg.wParam.0 == 0x0D {
            // Enter
            MENU.with(|m| {
                if let Ok(b) = m.try_borrow() {
                    if let Some(ctx) = b.as_ref() {
                        if ctx.selected != 0 {
                            hit = Some((ctx.owner, ctx.selected));
                        }
                    }
                }
            });
        }
        if let Some((owner, id)) = hit {
            if is_sticky(id) {
                handle_command(owner, id);
                refresh_menu();
                return LRESULT(1); // engolido: o menu nao fecha
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

unsafe fn show_menu(hwnd: HWND) {
    if with_state(|st| st.menu_open = true).is_none() {
        return;
    }

    let main = CreatePopupMenu().unwrap();
    let cols = CreatePopupMenu().unwrap();
    for (i, c) in Col::ALL.iter().enumerate() {
        add_item(cols, ID_COL + i, c.menu_name());
    }
    add_submenu(main, cols, "Colunas");

    let interval = CreatePopupMenu().unwrap();
    for (i, (_, name)) in INTERVALS.iter().enumerate() {
        add_item(interval, ID_INTERVAL + i, name);
    }
    add_submenu(main, interval, "Atualiza\u{e7}\u{e3}o");

    let theme = CreatePopupMenu().unwrap();
    add_item(theme, ID_THEME, "Autom\u{e1}tico (seguir o Windows)");
    add_item(theme, ID_THEME + 1, "Escuro");
    add_item(theme, ID_THEME + 2, "Claro");
    add_submenu(main, theme, "Tema");

    let font = CreatePopupMenu().unwrap();
    for (i, f) in FontChoice::ALL.iter().enumerate() {
        add_item(font, ID_FONT + i, f.menu_name());
    }
    add_submenu(main, font, "Fonte");

    let layout = CreatePopupMenu().unwrap();
    for (i, l) in Layout::ALL.iter().enumerate() {
        add_item(layout, ID_LAYOUT + i, l.menu_name());
    }
    add_submenu(main, layout, "Layout");

    add_item(main, ID_ALLMON, "Exibir em todos os monitores");
    add_item(main, ID_EDIT, "Editar limites de cor\u{2026}");
    let _ = AppendMenuW(main, MF_SEPARATOR, 0, PCWSTR::null());
    add_item(main, ID_AUTOSTART, "Iniciar com o Windows");
    add_item(main, ID_EXIT, "Sair");

    MENU.with(|m| *m.borrow_mut() = Some(MenuCtx { owner: hwnd, main, cols, interval, theme, font, layout, selected: 0 }));
    refresh_menu();

    let hook = SetWindowsHookExW(WH_MSGFILTER, Some(menu_hook), None, GetCurrentThreadId()).ok();

    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        main,
        TPM_BOTTOMALIGN | TPM_LEFTALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
        p.x,
        p.y,
        None,
        hwnd,
        None,
    );

    if let Some(h) = hook {
        let _ = UnhookWindowsHookEx(h);
    }
    MENU.with(|m| *m.borrow_mut() = None);
    let _ = DestroyMenu(main); // destroi tambem os submenus
    with_state(|st| st.menu_open = false);
    if cmd.0 != 0 {
        handle_command(hwnd, cmd.0 as usize);
    }
}

unsafe fn handle_command(hwnd: HWND, id: usize) {
    match id {
        ID_AUTOSTART => set_autostart(!autostart_enabled()),
        ID_EXIT => {
            let _ = DestroyWindow(hwnd);
        }
        ID_EDIT => {
            let path = config::path();
            if !path.exists() {
                Config::load().save();
            }
            let p = wide(&path.to_string_lossy());
            ShellExecuteW(None, w!("open"), w!("notepad.exe"), PCWSTR(p.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
        }
        _ => {
            let changed = with_state(|st| {
                if id == ID_ALLMON {
                    st.cfg.all_monitors = !st.cfg.all_monitors;
                } else if (ID_COL..ID_COL + Col::ALL.len()).contains(&id) {
                    st.cfg.toggle(Col::ALL[id - ID_COL]);
                } else if (ID_INTERVAL..ID_INTERVAL + INTERVALS.len()).contains(&id) {
                    st.cfg.interval_ms = INTERVALS[id - ID_INTERVAL].0;
                } else if (ID_THEME..ID_THEME + 3).contains(&id) {
                    st.cfg.theme = [ThemePref::Auto, ThemePref::Dark, ThemePref::Light][id - ID_THEME];
                } else if (ID_FONT..ID_FONT + FontChoice::ALL.len()).contains(&id) {
                    st.cfg.font = FontChoice::ALL[id - ID_FONT];
                } else if (ID_LAYOUT..ID_LAYOUT + Layout::ALL.len()).contains(&id) {
                    st.cfg.layout = Layout::ALL[id - ID_LAYOUT];
                } else {
                    return false;
                }
                st.cfg.save();
                st.cfg_mtime = config::mtime();
                true
            });
            if changed == Some(true) {
                apply(hwnd);
            }
        }
    }
}

// ---------------- Timers ----------------
unsafe fn tick(hwnd: HWND) {
    let reapply = with_state(|st| {
        // recarrega o arquivo de configuracao se ele mudou
        let m = config::mtime();
        let mut changed = false;
        if m != st.cfg_mtime {
            st.cfg = Config::load();
            st.cfg_mtime = m;
            changed = true;
        }
        if !changed {
            apply_theme(st, false);
            sample(st);
        }
        changed
    });
    if reapply == Some(true) {
        apply(hwnd);
    } else {
        place(hwnd);
        render_overlay(hwnd);
    }
}

/// True quando um app/jogo esta em tela cheia (ou em modo apresentacao).
/// Nesses casos o popup nao deve aparecer por cima.
unsafe fn fullscreen_app() -> bool {
    match SHQueryUserNotificationState() {
        Ok(s) => s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE,
        Err(_) => false,
    }
}

/// Verifica se o mouse esta sobre o overlay; mostra o popup com os top processos.
unsafe fn hover_tick(hwnd: HWND) {
    with_state(|st| {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let mut hit: Option<RECT> = None;
        if !st.menu_open && !fullscreen_app() {
            for &h in std::iter::once(&hwnd).chain(st.extra.iter()) {
                let mut r = RECT::default();
                let _ = GetWindowRect(h, &mut r);
                if PtInRect(&r, p).as_bool() && IsWindowVisible(h).as_bool() {
                    hit = Some(r);
                    break;
                }
            }
        }
        let Some(r) = hit else {
            if st.hover.polls > 0 {
                st.hover = Hover::default();
                let _ = ShowWindow(st.popup, SW_HIDE);
            }
            return;
        };

        st.hover.polls = st.hover.polls.saturating_add(1);
        let n = st.hover.polls;
        if n == 1 {
            st.hover.base = Some(snapshot());
        } else if n >= 3 && (n - 3) % 4 == 0 {
            // mostra apos ~0,5 s e atualiza a cada ~1 s
            let now = snapshot();
            if let Some(b) = &st.hover.base {
                st.hover.top = Some(top(b, &now));
            }
            st.hover.base = Some(now);

            let d = dpi(hwnd);
            let (w, h) = (POP_W * d / 96, pop_height(lim_rows(&st.cfg)) * d / 96);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut mi);
            let x = r.left.min(mi.rcMonitor.right - w).max(mi.rcMonitor.left);
            let y = r.top - h - 8 * d / 96;
            let _ = SetWindowPos(st.popup, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(st.popup), None, false);
        }
    });
}

// ---------------- Desenho ----------------
unsafe fn draw_text(mem: HDC, font: HFONT, color: COLORREF, text: &str, r: &mut RECT, flags: DRAW_TEXT_FORMAT) {
    let mut t: Vec<u16> = text.encode_utf16().collect();
    SelectObject(mem, font.into());
    SetTextColor(mem, color);
    DrawTextW(mem, &mut t, r, flags);
}

/// Desenha o overlay como janela "layered" com alpha por pixel.
/// O texto e renderizado em branco sobre preto (gera a mascara de cobertura) e depois
/// colorizado; o fundo recebe alpha 1 (invisivel, mas clicavel).
unsafe fn render_overlay(hwnd: HWND) {
    render_one(hwnd);
    let extra = with_state(|st| st.extra.clone()).unwrap_or_default();
    for h in extra {
        render_one(h);
    }
}

unsafe fn render_one(hwnd: HWND) {
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let (w, h) = (rc.right, rc.bottom);
    if w <= 0 || h <= 0 {
        return;
    }
    let screen = GetDC(None);
    let mem = CreateCompatibleDC(Some(screen));
    let bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let Ok(dib) = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        return;
    };
    let old = SelectObject(mem, dib.into());

    // 1) texto branco sobre preto + lista de (retangulo, cor final)
    let mut elems: Vec<(RECT, COLORREF)> = Vec::new();
    let mut icons: Vec<(i32, i32, i32, Col, COLORREF)> = Vec::new(); // x, y, lado, qual, cor
    STATE.with(|s| {
        let Ok(b) = s.try_borrow() else { return };
        let Some(st) = b.as_ref() else { return };
        let th = st.theme();
        let d = dpi(hwnd);
        SetBkMode(mem, TRANSPARENT);
        let white = COLORREF(0x00FFFFFF);
        let (lh, lasc) = text_metrics(mem, st.fonts.label);
        let (vh, vasc) = text_metrics(mem, st.fonts.value);
        let centered = DT_CENTER | DT_SINGLELINE | DT_NOPREFIX;
        let mut cursor = 0;
        for (i, col) in st.cols.iter().enumerate() {
            let mut cw = st.col_w.get(i).copied().unwrap_or(0);
            let cell_x = cursor;
            let mut x = cursor;
            if let Some(ic) = col.icon {
                // icone a esquerda; o texto ocupa o restante da celula
                let side = icon_px(st.cfg.layout, d);
                let extra = icon_extra(st.cfg.layout, d);
                let tint = if ic == Col::Claude { CLAUDE_ORANGE } else { th.text };
                icons.push((cell_x + pad(d, st.cfg.layout), (h - side) / 2, side, ic, tint));
                x += extra;
                cw -= extra;
            }
            if !col.lines.is_empty() {
                // limites de uso: duas linhas (5h / 7d), cada uma com a cor do proprio nivel
                let gap = 2 * inline_gap(d);
                let tw = text_w(mem, st.fonts.label, "7d").max(text_w(mem, st.fonts.label, "5h"));
                let segw = tw + gap + text_w(mem, st.fonts.value, "100%");
                let inline = st.cfg.layout == Layout::Inline;
                let top0 = (h - vh * if inline { 1 } else { col.lines.len() as i32 }) / 2;
                for (k, (tag, pct, lvl)) in col.lines.iter().enumerate() {
                    let k = k as i32;
                    let (sx, top_v) = if inline {
                        (x + pad(d, Layout::Inline) + k * (segw + 3 * inline_gap(d)), top0)
                    } else {
                        (x + (cw - segw) / 2, top0 + k * vh)
                    };
                    let top_l = top_v + vasc - lasc;
                    let mut rt = RECT { left: sx, top: top_l, right: sx + tw + 2, bottom: top_l + lh };
                    let mut rp = RECT { left: sx + tw + gap, top: top_v, right: sx + segw, bottom: top_v + vh };
                    draw_text(mem, st.fonts.label, white, tag, &mut rt, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX);
                    elems.push((rt, th.label));
                    draw_text(mem, st.fonts.value, white, pct, &mut rp, DT_RIGHT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX);
                    elems.push((rp, level_color(th, *lvl)));
                }
            } else {
            match st.cfg.layout {
                Layout::Standard => {
                    // rotulo / valor / detalhe (mesma posicao em todas as colunas)
                    let top = (h - (lh + vh + lh)) / 2;
                    let mut r1 = RECT { left: x, top, right: x + cw, bottom: top + lh };
                    let mut r2 = RECT { left: x, top: top + lh, right: x + cw, bottom: top + lh + vh };
                    let mut r3 = RECT { left: x, top: top + lh + vh, right: x + cw, bottom: top + 2 * lh + vh };
                    draw_text(mem, st.fonts.label, white, col.label, &mut r1, centered);
                    elems.push((r1, th.label));
                    draw_text(mem, st.fonts.value, white, &col.value, &mut r2, centered);
                    elems.push((r2, level_color(th, col.level)));
                    if !col.sub.is_empty() {
                        draw_text(mem, st.fonts.label, white, &col.sub, &mut r3, centered);
                        elems.push((r3, th.label));
                    }
                }
                Layout::Compact => {
                    let top = (h - (lh + vh)) / 2;
                    let mut r1 = RECT { left: x, top, right: x + cw, bottom: top + lh };
                    let mut r2 = RECT { left: x, top: top + lh, right: x + cw, bottom: top + lh + vh };
                    draw_text(mem, st.fonts.label, white, col.label, &mut r1, centered);
                    elems.push((r1, th.label));
                    draw_text(mem, st.fonts.value, white, &col.flat, &mut r2, centered);
                    elems.push((r2, level_color(th, col.level)));
                }
                Layout::Inline => {
                    // rotulo a esquerda, valor alinhado a direita; linhas de base alinhadas
                    let lw = text_w(mem, st.fonts.label, col.label);
                    let top_v = (h - vh) / 2;
                    let top_l = top_v + vasc - lasc;
                    let left = DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX;
                    let right = DT_RIGHT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX;
                    let mut rl = RECT { left: x + pad(d, Layout::Inline), top: top_l, right: x + pad(d, Layout::Inline) + lw + 2, bottom: top_l + lh };
                    let mut rv = RECT {
                        left: x + pad(d, Layout::Inline) + lw + inline_gap(d),
                        top: top_v,
                        right: x + cw - pad(d, Layout::Inline),
                        bottom: top_v + vh,
                    };
                    draw_text(mem, st.fonts.label, white, col.label, &mut rl, left);
                    elems.push((rl, th.label));
                    draw_text(mem, st.fonts.value, white, &col.flat, &mut rv, right);
                    elems.push((rv, level_color(th, col.level)));
                }
            }
            }
            cursor += st.col_w.get(i).copied().unwrap_or(0);
        }
    });

    // 2) mascara -> pixels ARGB pre-multiplicados
    let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
    let cov: Vec<u8> =
        px.iter().map(|&p| (((p >> 16) & 0xFF).max((p >> 8) & 0xFF).max(p & 0xFF)) as u8).collect();
    px.fill(0x0100_0000); // alpha 1: invisivel, mas recebe o mouse
    for (r, c) in &elems {
        let (cr, cg, cb) = (c.0 & 0xFF, (c.0 >> 8) & 0xFF, (c.0 >> 16) & 0xFF);
        for y in r.top.max(0)..r.bottom.min(h) {
            for x in r.left.max(0)..r.right.min(w) {
                let i = (y * w + x) as usize;
                let a = cov[i] as u32;
                if a > 0 {
                    px[i] = (a << 24) | ((cr * a / 255) << 16) | ((cg * a / 255) << 8) | (cb * a / 255);
                }
            }
        }
    }

    for &(ix, iy, side, which, c) in &icons {
        let a8 = scale_alpha(if which == Col::Claude { ICON_CLAUDE } else { ICON_CODEX }, side);
        let (cr, cg, cb) = (c.0 & 0xFF, (c.0 >> 8) & 0xFF, (c.0 >> 16) & 0xFF);
        for yy in 0..side {
            for xx in 0..side {
                let (px_x, px_y) = (ix + xx, iy + yy);
                let a = a8[(yy * side + xx) as usize] as u32;
                if a > 0 && px_x >= 0 && px_x < w && px_y >= 0 && px_y < h {
                    px[(px_y * w + px_x) as usize] = (a << 24) | ((cr * a / 255) << 16) | ((cg * a / 255) << 8) | (cb * a / 255);
                }
            }
        }
    }

    let size = SIZE { cx: w, cy: h };
    let src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let _ = UpdateLayeredWindow(hwnd, None, None, Some(&size), Some(mem), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);

    SelectObject(mem, old);
    let _ = DeleteObject(dib.into());
    let _ = DeleteDC(mem);
    ReleaseDC(None, screen);
}

unsafe fn paint_popup(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let mem = CreateCompatibleDC(Some(hdc));
    let bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
    let old = SelectObject(mem, bmp.into());

    STATE.with(|s| {
        let Ok(b) = s.try_borrow() else { return };
        let Some(st) = b.as_ref() else { return };
        let th = st.theme();
        let brush = CreateSolidBrush(th.pop_bg);
        FillRect(mem, &rc, brush);
        let _ = DeleteObject(brush.into());
        SetBkMode(mem, TRANSPARENT);

        let d = dpi(hwnd);
        let sc = |v: i32| v * d / 96;
        let (pad, colw, gap, rowh, headh) = (sc(POP_PAD), sc(POP_COL_W), sc(POP_GAP), sc(POP_ROW_H), sc(POP_HEAD_H));
        let val_w = sc(66);

        for k in 0..2 {
            let x = pad + k * (colw + gap);
            let mut rh = RECT { left: x, top: pad, right: x + colw, bottom: pad + headh };
            let title = if k == 0 { "Top CPU" } else { "Top mem\u{f3}ria" };
            draw_text(mem, st.fonts.pop_head, th.pop_dim, title, &mut rh, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

            let rows: Vec<(String, String)> = match &st.hover.top {
                Some(t) if k == 0 => t.cpu.iter().map(|(n, v)| (n.clone(), format!("{v:.1}%"))).collect(),
                Some(t) => t.mem.iter().map(|(n, v)| (n.clone(), fmt_mem(*v))).collect(),
                None => vec![],
            };
            for (i, (name, val)) in rows.iter().enumerate() {
                let y = pad + headh + i as i32 * rowh;
                let mut rn = RECT { left: x, top: y, right: x + colw - val_w - sc(6), bottom: y + rowh };
                let mut rv = RECT { left: x + colw - val_w, top: y, right: x + colw, bottom: y + rowh };
                draw_text(
                    mem,
                    st.fonts.pop_row,
                    th.pop_text,
                    name,
                    &mut rn,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
                draw_text(mem, st.fonts.pop_row, th.pop_dim, val, &mut rv, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            }
        }

        // limites de uso do Claude Code / Codex
        if lim_rows(&st.cfg) > 0 {
            let top = pad + headh + rowh * 5 + sc(POP_LIM_GAP);
            let mut rh = RECT { left: pad, top, right: pad + colw, bottom: top + headh };
            draw_text(mem, st.fonts.pop_head, th.pop_dim, "Limites de uso", &mut rh, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            let line = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
            let mut y = top + headh;
            for (col, name, svc) in [(Col::Claude, "Claude Code", limits::claude()), (Col::Codex, "Codex", limits::codex())] {
                if !st.cfg.enabled(col) {
                    continue;
                }
                let part = |tag: &str, w: Option<limits::Window>| match w {
                    Some(w) if svc.usable() => format!("{tag} {:.0}%  \u{b7}  {}", w.pct, limits::fmt_reset(w.resets_at)),
                    _ => format!("{tag} --"),
                };
                let mut rn = RECT { left: pad, top: y, right: pad + sc(92), bottom: y + rowh };
                let mut r5 = RECT { left: pad + sc(96), top: y, right: pad + sc(96 + 160), bottom: y + rowh };
                let mut r7 = RECT { left: pad + sc(96 + 170), top: y, right: pad + sc(96 + 170 + 160), bottom: y + rowh };
                draw_text(mem, st.fonts.pop_row, th.pop_text, name, &mut rn, line);
                draw_text(mem, st.fonts.pop_row, th.pop_dim, &part("5h", svc.h5), &mut r5, line);
                draw_text(mem, st.fonts.pop_row, th.pop_dim, &part("7d", svc.d7), &mut r7, line);
                y += rowh;
            }
        }
    });

    let _ = BitBlt(hdc, 0, 0, rc.right, rc.bottom, Some(mem), 0, 0, SRCCOPY);
    SelectObject(mem, old);
    let _ = DeleteObject(bmp.into());
    let _ = DeleteDC(mem);
    let _ = EndPaint(hwnd, &ps);
}

// ---------------- Janelas ----------------
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            match wp.0 {
                TIMER_MAIN => tick(hwnd),
                TIMER_HOVER => hover_tick(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_PAINT => {
            // janela layered: o conteudo vem de UpdateLayeredWindow; so valida a area
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MENUSELECT => {
            // guarda o item destacado (usado para Enter com o menu aberto)
            let id = wp.0 & 0xFFFF;
            let flags = (wp.0 >> 16) & 0xFFFF;
            MENU.with(|m| {
                if let Ok(mut b) = m.try_borrow_mut() {
                    if let Some(ctx) = b.as_mut() {
                        ctx.selected = if flags & (MF_POPUP.0 as usize) != 0 { 0 } else { id };
                    }
                }
            });
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_RBUTTONUP => {
            show_menu(hwnd);
            LRESULT(0)
        }
        WM_TRAY => {
            let ev = (lp.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU || ev == WM_LBUTTONUP {
                show_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            tray_icon(hwnd, NIM_DELETE);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ if msg != 0 && msg == TASKBAR_CREATED.load(std::sync::atomic::Ordering::Relaxed) => {
            // explorer reiniciou: reanexa a nova taskbar e recria o icone da bandeja
            place(hwnd);
            tray_icon(hwnd, NIM_ADD);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

static MAIN_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Overlays das barras secundarias: so desenham; o menu de contexto abre pela janela principal.
unsafe extern "system" fn sec_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_RBUTTONUP => {
            let main = HWND(MAIN_HWND.load(std::sync::atomic::Ordering::Relaxed) as *mut c_void);
            show_menu(main);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint_popup(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn main() {
    // chamado pelo Claude Code como "status line": guarda os limites de uso e sai (sem abrir janela)
    if std::env::args().nth(1).as_deref() == Some("--statusline") {
        limits::statusline_main();
        return;
    }
    unsafe {
        // instancia unica
        let _mutex = CreateMutexW(None, false, w!("Local\\TaskbarMonitorSingleton")).ok();
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let hinst = GetModuleHandleW(None).unwrap();
        let class = w!("TaskbarMonitorWnd");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let sclass = w!("TaskbarMonitorSec");
        let swc = WNDCLASSW {
            lpfnWndProc: Some(sec_proc),
            hInstance: hinst.into(),
            lpszClassName: sclass,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            ..Default::default()
        };
        RegisterClassW(&swc);

        let pclass = w!("TaskbarMonitorPopup");
        let pwc = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(popup_proc),
            hInstance: hinst.into(),
            lpszClassName: pclass,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            ..Default::default()
        };
        RegisterClassW(&pwc);

        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), std::sync::atomic::Ordering::Relaxed);

        // No login a taskbar pode ainda nao existir: espera ate ~60s
        let mut tray = HWND::default();
        for _ in 0..120 {
            tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default();
            if !tray.0.is_null() {
                break;
            }
            Sleep(500);
        }

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE,
            class,
            w!("Taskbar Monitor"),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            100,
            40,
            Some(tray),
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap();

        MAIN_HWND.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);

        let popup = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            pclass,
            w!("Taskbar Monitor - processos"),
            WS_POPUP,
            0,
            0,
            100,
            100,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap();
        // cantos arredondados (Windows 11)
        let round: u32 = 2; // DWMWCP_ROUND
        let _ = DwmSetWindowAttribute(
            popup,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );

        for f in [INTER_REGULAR, INTER_SEMIBOLD] {
            let mut n = 0u32;
            AddFontMemResourceEx(f.as_ptr() as *const c_void, f.len() as u32, None, &mut n);
        }

        // primeira execucao: cria o arquivo de configuracao com os valores padrao
        let cfg = Config::load();
        if !config::path().exists() {
            cfg.save();
        }
        let d = dpi(hwnd);
        let st = State {
            fonts: make_fonts(cfg.font, cfg.layout, d),
            fonts_key: (cfg.font, cfg.layout, d),
            cfg,
            cfg_mtime: config::mtime(),
            light: false,
            nvml: Nvml::load(),
            prev_cpu: cpu_times(),
            prev_net: None,
            cols: vec![],
            col_w: vec![],
            popup,
            hover: Hover::default(),
            menu_open: false,
            extra: vec![],
        };
        let interval = st.cfg.interval_ms;
        STATE.with(|s| *s.borrow_mut() = Some(st));

        with_state(|st| {
            apply_theme(st, true);
            configure_limits(&st.cfg);
            relayout(st, d);
            sample(st); // primeira leitura (base para os deltas)
        });
        limits::start();
        Sleep(100);
        with_state(|st| sample(st));
        place(hwnd);
        render_overlay(hwnd);
        tray_icon(hwnd, NIM_ADD);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER_MAIN, interval, None);
        SetTimer(Some(hwnd), TIMER_HOVER, HOVER_POLL_MS, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
