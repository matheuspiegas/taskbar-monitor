//! Configuracao persistente em %APPDATA%\TaskbarMonitor\config.ini
//! Formato simples `chave=valor`; o app recarrega o arquivo sozinho quando ele muda.

use std::{fs, path::PathBuf, time::SystemTime};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Col {
    Cpu,
    Ram,
    Gpu,
    Vram,
    Temp,
    Net,
    Claude,
    Codex,
}

impl Col {
    pub const ALL: [Col; 8] = [Col::Cpu, Col::Ram, Col::Gpu, Col::Vram, Col::Temp, Col::Net, Col::Claude, Col::Codex];

    pub fn key(self) -> &'static str {
        match self {
            Col::Cpu => "cpu",
            Col::Ram => "ram",
            Col::Gpu => "gpu",
            Col::Vram => "vram",
            Col::Temp => "temp",
            Col::Net => "net",
            Col::Claude => "claude",
            Col::Codex => "codex",
        }
    }

    pub fn menu_name(self) -> &'static str {
        match self {
            Col::Cpu => "CPU",
            Col::Ram => "Mem\u{f3}ria RAM",
            Col::Gpu => "GPU",
            Col::Vram => "VRAM",
            Col::Temp => "Temperatura (GPU)",
            Col::Net => "Rede",
            Col::Claude => "Limites do Claude Code",
            Col::Codex => "Limites do Codex",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ThemePref {
    Auto,
    Dark,
    Light,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FontChoice {
    Inter,
    SegoeUi,
    Bahnschrift,
    Consolas,
}

impl FontChoice {
    pub const ALL: [FontChoice; 4] = [FontChoice::Inter, FontChoice::SegoeUi, FontChoice::Bahnschrift, FontChoice::Consolas];

    pub fn key(self) -> &'static str {
        match self {
            FontChoice::Inter => "inter",
            FontChoice::SegoeUi => "segoe",
            FontChoice::Bahnschrift => "bahnschrift",
            FontChoice::Consolas => "consolas",
        }
    }

    pub fn menu_name(self) -> &'static str {
        match self {
            FontChoice::Inter => "Inter (padr\u{e3}o)",
            FontChoice::SegoeUi => "Segoe UI (Windows)",
            FontChoice::Bahnschrift => "Bahnschrift (condensada)",
            FontChoice::Consolas => "Consolas (monoespa\u{e7}ada)",
        }
    }

    /// (fonte dos rotulos, peso, fonte dos valores, peso)
    pub fn faces(self) -> (&'static str, i32, &'static str, i32) {
        match self {
            FontChoice::Inter => ("Inter", 400, "Inter SemiBold", 400),
            FontChoice::SegoeUi => ("Segoe UI", 400, "Segoe UI Semibold", 400),
            FontChoice::Bahnschrift => ("Bahnschrift", 400, "Bahnschrift SemiBold", 400),
            FontChoice::Consolas => ("Consolas", 400, "Consolas", 700),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// rotulo / valor / detalhe (3 linhas)
    Standard,
    /// rotulo / valor (2 linhas, sem detalhes)
    Compact,
    /// "rotulo valor" lado a lado (1 linha)
    Inline,
}

impl Layout {
    pub const ALL: [Layout; 3] = [Layout::Standard, Layout::Compact, Layout::Inline];

    pub fn key(self) -> &'static str {
        match self {
            Layout::Standard => "standard",
            Layout::Compact => "compact",
            Layout::Inline => "inline",
        }
    }

    pub fn menu_name(self) -> &'static str {
        match self {
            Layout::Standard => "Padr\u{e3}o (3 linhas, com detalhes)",
            Layout::Compact => "Compacto (2 linhas)",
            Layout::Inline => "Linha \u{fa}nica",
        }
    }

    /// Tamanho das fontes (rotulo, valor) em px a 100% de DPI.
    pub fn font_px(self) -> (i32, i32) {
        match self {
            Layout::Standard => (10, 14),
            Layout::Compact => (11, 16),
            Layout::Inline => (11, 15),
        }
    }
}

#[derive(Clone)]
pub struct Config {
    pub cols: Vec<Col>,
    pub interval_ms: u32,
    pub warn: u32,
    pub crit: u32,
    pub temp_warn: u32,
    pub temp_crit: u32,
    pub theme: ThemePref,
    pub font: FontChoice,
    pub layout: Layout,
    pub all_monitors: bool,
    pub claude_secs: u32,
    pub codex_secs: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            cols: Col::ALL.to_vec(),
            interval_ms: 1000,
            warn: 60,
            crit: 80,
            temp_warn: 60,
            temp_crit: 80,
            theme: ThemePref::Auto,
            font: FontChoice::Inter,
            layout: Layout::Standard,
            all_monitors: false,
            claude_secs: 60,
            codex_secs: 5,
        }
    }
}

pub fn path() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("TaskbarMonitor").join("config.ini")
}

pub fn mtime() -> Option<SystemTime> {
    fs::metadata(path()).and_then(|m| m.modified()).ok()
}

impl Config {
    pub fn enabled(&self, c: Col) -> bool {
        self.cols.contains(&c)
    }

    /// Liga/desliga uma coluna (sempre sobra ao menos uma), mantendo a ordem canonica.
    pub fn toggle(&mut self, c: Col) {
        if self.enabled(c) {
            if self.cols.len() > 1 {
                self.cols.retain(|x| *x != c);
            }
        } else {
            self.cols.push(c);
            self.cols.sort_by_key(|x| Col::ALL.iter().position(|a| a == x));
        }
    }

    pub fn load() -> Config {
        let mut c = Config::default();
        let Ok(txt) = fs::read_to_string(path()) else {
            return c;
        };
        for line in txt.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            let num = || v.parse::<u32>().ok();
            match k.as_str() {
                "columns" => {
                    let wanted: Vec<String> = v.split(',').map(|s| s.trim().to_ascii_lowercase()).collect();
                    let cols: Vec<Col> = Col::ALL
                        .iter()
                        .copied()
                        .filter(|c| wanted.iter().any(|w| w == c.key()))
                        .collect();
                    if !cols.is_empty() {
                        c.cols = cols;
                    }
                }
                "interval_ms" => {
                    if let Some(n) = num() {
                        c.interval_ms = n.clamp(250, 10_000);
                    }
                }
                "warn" => c.warn = num().unwrap_or(c.warn).clamp(1, 100),
                "crit" => c.crit = num().unwrap_or(c.crit).clamp(1, 100),
                "temp_warn" => c.temp_warn = num().unwrap_or(c.temp_warn).clamp(1, 150),
                "temp_crit" => c.temp_crit = num().unwrap_or(c.temp_crit).clamp(1, 150),
                "theme" => {
                    c.theme = match v.to_ascii_lowercase().as_str() {
                        "dark" | "escuro" => ThemePref::Dark,
                        "light" | "claro" => ThemePref::Light,
                        _ => ThemePref::Auto,
                    }
                }
                "font" => {
                    let v = v.to_ascii_lowercase();
                    if let Some(f) = FontChoice::ALL.iter().find(|f| f.key() == v) {
                        c.font = *f;
                    }
                }
                "all_monitors" => {
                    c.all_monitors = matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "sim" | "on")
                }
                "claude_poll_s" => c.claude_secs = num().unwrap_or(c.claude_secs).clamp(30, 900),
                "codex_poll_s" => c.codex_secs = num().unwrap_or(c.codex_secs).clamp(5, 900),
                "layout" => {
                    let v = v.to_ascii_lowercase();
                    if let Some(l) = Layout::ALL.iter().find(|l| l.key() == v) {
                        c.layout = *l;
                    }
                }
                _ => {}
            }
        }
        if c.crit < c.warn {
            std::mem::swap(&mut c.crit, &mut c.warn);
        }
        if c.temp_crit < c.temp_warn {
            std::mem::swap(&mut c.temp_crit, &mut c.temp_warn);
        }
        c
    }

    pub fn save(&self) {
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let cols: Vec<&str> = self.cols.iter().map(|c| c.key()).collect();
        let theme = match self.theme {
            ThemePref::Auto => "auto",
            ThemePref::Dark => "dark",
            ThemePref::Light => "light",
        };
        let txt = format!(
            "# Taskbar Monitor - configuracao (o app recarrega ao salvar este arquivo)\r\n\
             \r\n\
             # Colunas exibidas: cpu, ram, gpu, vram, temp, net, claude, codex\r\n\
             columns={}\r\n\
             \r\n\
             # Intervalo de atualizacao em milissegundos (250 a 10000)\r\n\
             interval_ms={}\r\n\
             \r\n\
             # Limites de cor para CPU/RAM/GPU/VRAM (%): verde < warn <= amarelo < crit <= vermelho\r\n\
             warn={}\r\n\
             crit={}\r\n\
             \r\n\
             # Limites de cor para a temperatura da GPU (graus C)\r\n\
             temp_warn={}\r\n\
             temp_crit={}\r\n\
             \r\n\
             # Tema: auto (segue o Windows), dark ou light\r\n\
             theme={}\r\n\
             \r\n\
             # Fonte: inter, segoe, bahnschrift ou consolas\r\n\
             font={}\r\n\
             \r\n\
             # Layout: standard (3 linhas), compact (2 linhas) ou inline (1 linha)\r\n\
             layout={}\r\n\
             \r\n\
             # Exibir tambem na barra dos outros monitores: true ou false\r\n\
             all_monitors={}\r\n\
             \r\n\
             # Limites de uso: intervalo (s) da consulta ao servidor do Claude Code (min 30) e do Codex (min 5)\r\n\
             claude_poll_s={}\r\n\
             codex_poll_s={}\r\n",
            cols.join(","),
            self.interval_ms,
            self.warn,
            self.crit,
            self.temp_warn,
            self.temp_crit,
            theme,
            self.font.key(),
            self.layout.key(),
            self.all_monitors,
            self.claude_secs,
            self.codex_secs
        );
        let _ = fs::write(p, txt);
    }
}
