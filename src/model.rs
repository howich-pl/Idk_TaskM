use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use egui::Color32;

pub const HIST: usize = 120;
pub type Hist = VecDeque<f32>;
pub fn push_hist(h: &mut Hist, v: f32) { h.push_back(v); while h.len() > HIST { h.pop_front(); } }

#[derive(Clone, Default)]
pub struct ProcRow {
    pub pid: u32, pub ppid: u32, pub name: String, pub path: String,
    pub threads: u32, pub handles: u32, pub prio: u32,
    pub cpu: f32, pub mem: u64, pub disk: f32, pub gpu: f32,
    pub io_read: u64, pub io_write: u64,
    pub is_app: bool, pub is_windows: bool, pub suspended: bool,
    pub spike: bool, pub is_new: bool,
}

#[derive(Clone, Default)]
pub struct DriveInfo {
    pub index: u32, pub model: String, pub bus: String, pub size: u64,
    pub temp: Option<f32>, pub temp_status: String, pub read: f32, pub write: f32, pub active: f32,
    pub hist_r: Hist, pub hist_w: Hist, pub hist_temp: Hist,
}

#[derive(Clone)]
pub struct Sensor { pub group: String, pub label: String, pub value: f32, pub source: String, pub hist: Hist }

#[derive(Clone, Default)]
pub struct NvGpu { pub name: String, pub temp: Option<f32>, pub util: f32, pub vram_used: u64, pub vram_total: u64, pub driver: String }

#[derive(Clone, Default)]
pub struct Adapter { pub name: String, pub speed: u64, pub up: bool }

#[derive(Clone, Default)]
pub struct FpsInfo { pub target: String, pub fps: Option<f32>, pub status: String }

#[derive(Clone, Default)]
pub struct Snapshot {
    pub procs: Vec<ProcRow>,
    pub cpu: f32, pub mem_used: u64, pub mem_total: u64, pub mem_avail: u64,
    pub commit_used: u64, pub commit_total: u64,
    pub gpu: f32, pub gpu_engines: Vec<(String, f32, Hist)>,
    pub disk_read: f32, pub disk_write: f32,
    pub net_send: f32, pub net_recv: f32,
    pub uptime_s: u64, pub threads: u32, pub handles: u32, pub cpu_mhz: u32, pub cores: u32,
    pub hist_cpu: Hist, pub hist_mem: Hist, pub hist_gpu: Hist,
    pub hist_dr: Hist, pub hist_dw: Hist, pub hist_ns: Hist, pub hist_nr: Hist,
    pub per_core: Vec<(f32, Hist)>,
    pub drives: Vec<DriveInfo>, pub adapters: Vec<Adapter>,
    pub nv: Vec<NvGpu>, pub sensors: Vec<Sensor>,
    pub cpu_temp: Option<f32>, pub gpu_temp: Option<f32>,
    pub cpu_temp_hist: Hist, pub gpu_temp_hist: Hist,
    pub fps: FpsInfo, pub is_admin: bool,
}

// ---------- Настройки ----------
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct HotkeyCfg { pub ctrl: bool, pub alt: bool, pub shift: bool, pub win: bool, pub key: String }
impl Default for HotkeyCfg { fn default() -> Self { Self { ctrl: true, alt: true, shift: false, win: false, key: "M".into() } } }

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String, pub accent: [u8; 4], pub scale: f32,
    pub interval_ms: u64,
    pub hotkey: HotkeyCfg,
    pub overlay: bool, pub overlay_alpha: u8, pub overlay_click_through: bool, pub fps_auto: bool,
    pub start_hidden: bool, pub close_to_bg: bool, pub always_on_top: bool,
    pub pause_on_ctrl: bool, pub highlight_spikes: bool,
    pub col_pid: bool, pub col_threads: bool, pub col_prio: bool,
    pub custom_bg: [u8; 4], pub custom_panel: [u8; 4], pub custom_fg: [u8; 4],
    pub custom_muted: [u8; 4], pub custom_good: [u8; 4], pub custom_warn: [u8; 4],
    pub custom_bad: [u8; 4], pub custom_heat: [u8; 4], pub custom_grid: [u8; 4],
}
impl Default for Settings {
    fn default() -> Self {
        Self { theme: "Тёмная".into(), accent: [80, 160, 255, 255], scale: 1.0, interval_ms: 1000,
            hotkey: HotkeyCfg::default(), overlay: false, overlay_alpha: 200, overlay_click_through: false,
            fps_auto: true, start_hidden: false, close_to_bg: true, always_on_top: false,
            pause_on_ctrl: true, highlight_spikes: true, col_pid: true, col_threads: false, col_prio: false,
            custom_bg: [22, 25, 32, 255], custom_panel: [31, 35, 44, 255], custom_fg: [235, 238, 245, 255],
            custom_muted: [145, 152, 166, 255], custom_good: [65, 195, 125, 255], custom_warn: [245, 175, 65, 255],
            custom_bad: [240, 85, 90, 255], custom_heat: [245, 175, 65, 255], custom_grid: [48, 53, 65, 255] }
    }
}
pub fn log_line(message: &str) {
    use std::io::Write;
    let mut dir = std::path::PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into()));
    dir.push("RtaskManazer");
    dir.push("logs");
    if std::fs::create_dir_all(&dir).is_err() { return; }
    dir.push("app.log");
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(dir) {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        let _ = writeln!(file, "[{}] {}", stamp, message.replace('\n', " "));
    }
}

impl Settings {
    fn path() -> std::path::PathBuf {
        let mut p = std::path::PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into()));
        p.push("RtaskManazer");
        let _ = std::fs::create_dir_all(&p);
        let _ = std::fs::create_dir_all(p.join("logs"));
        p.push("config.json");
        p
    }
    pub fn load() -> Self {
        match std::fs::read_to_string(Self::path()) {
            Ok(raw) => match serde_json::from_str(&raw) {
                Ok(settings) => settings,
                Err(err) => { log_line(&format!("Не удалось прочитать config.json: {}", err)); Self::default() }
            },
            Err(_) => Self::default(),
        }
    }
    pub fn save(&self) {
        match serde_json::to_string_pretty(self) {
            Ok(raw) => if let Err(err) = std::fs::write(Self::path(), raw) { log_line(&format!("Не удалось сохранить config.json: {}", err)); },
            Err(err) => log_line(&format!("Не удалось сериализовать настройки: {}", err)),
        }
    }
}

// ---------- Темы ----------
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool, pub bg: Color32, pub panel: Color32, pub fg: Color32, pub muted: Color32,
    pub accent: Color32, pub good: Color32, pub warn: Color32, pub bad: Color32,
    pub sel: Color32, pub heat: Color32, pub grid: Color32,
}
pub const THEMES: &[&str] = &["Тёмная", "Чёрная (AMOLED)", "Светлая", "Фиолетовая", "Киберпанк", "Океан", "Изумрудная", "Своя"];

pub fn palette(s: &Settings) -> Palette {
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    let mut p = match s.theme.as_str() {
        "Чёрная (AMOLED)" => Palette { dark: true, bg: c(0,0,0), panel: c(14,14,16), fg: c(235,235,240), muted: c(130,130,140), accent: c(90,170,255), good: c(60,200,120), warn: c(255,170,60), bad: c(255,80,80), sel: c(35,45,65), heat: c(255,190,80), grid: c(30,30,34) },
        "Светлая" => Palette { dark: false, bg: c(246,247,250), panel: c(255,255,255), fg: c(25,28,35), muted: c(110,115,125), accent: c(30,110,230), good: c(20,160,90), warn: c(230,140,20), bad: c(220,50,50), sel: c(210,228,255), heat: c(255,200,90), grid: c(225,228,235) },
        "Фиолетовая" => Palette { dark: true, bg: c(22,16,34), panel: c(32,24,50), fg: c(235,228,250), muted: c(150,135,180), accent: c(178,120,255), good: c(90,220,150), warn: c(255,170,90), bad: c(255,90,110), sel: c(70,45,115), heat: c(200,130,255), grid: c(48,38,72) },
        "Киберпанк" => Palette { dark: true, bg: c(10,12,18), panel: c(16,20,30), fg: c(220,245,240), muted: c(110,140,140), accent: c(0,240,190), good: c(0,230,140), warn: c(255,200,40), bad: c(255,60,110), sel: c(15,55,50), heat: c(255,210,60), grid: c(24,32,44) },
        "Океан" => Palette { dark: true, bg: c(12,24,38), panel: c(18,38,57), fg: c(226,241,250), muted: c(130,163,184), accent: c(55,185,235), good: c(65,205,155), warn: c(255,190,85), bad: c(255,100,115), sel: c(25,65,91), heat: c(255,190,85), grid: c(32,61,82) },
        "Изумрудная" => Palette { dark: true, bg: c(15,27,25), panel: c(23,40,36), fg: c(230,245,237), muted: c(140,169,156), accent: c(70,205,150), good: c(75,215,145), warn: c(245,190,80), bad: c(245,95,95), sel: c(35,75,60), heat: c(245,190,80), grid: c(42,65,57) },
        "Своя" => Palette { dark: s.custom_bg[0] < 128, bg: Color32::from_rgba_unmultiplied(s.custom_bg[0],s.custom_bg[1],s.custom_bg[2],s.custom_bg[3]), panel: Color32::from_rgba_unmultiplied(s.custom_panel[0],s.custom_panel[1],s.custom_panel[2],s.custom_panel[3]), fg: Color32::from_rgba_unmultiplied(s.custom_fg[0],s.custom_fg[1],s.custom_fg[2],s.custom_fg[3]), muted: Color32::from_rgba_unmultiplied(s.custom_muted[0],s.custom_muted[1],s.custom_muted[2],s.custom_muted[3]), accent: c(80,160,255), good: Color32::from_rgba_unmultiplied(s.custom_good[0],s.custom_good[1],s.custom_good[2],s.custom_good[3]), warn: Color32::from_rgba_unmultiplied(s.custom_warn[0],s.custom_warn[1],s.custom_warn[2],s.custom_warn[3]), bad: Color32::from_rgba_unmultiplied(s.custom_bad[0],s.custom_bad[1],s.custom_bad[2],s.custom_bad[3]), sel: c(45,60,90), heat: Color32::from_rgba_unmultiplied(s.custom_heat[0],s.custom_heat[1],s.custom_heat[2],s.custom_heat[3]), grid: Color32::from_rgba_unmultiplied(s.custom_grid[0],s.custom_grid[1],s.custom_grid[2],s.custom_grid[3]) },
        _ => Palette { dark: true, bg: c(24,26,32), panel: c(32,35,44), fg: c(232,235,242), muted: c(140,146,160), accent: c(80,160,255), good: c(70,200,120), warn: c(255,175,60), bad: c(255,85,85), sel: c(45,60,90), heat: c(255,190,80), grid: c(44,48,60) },
    };
    let a = s.accent;
    if a != [80, 160, 255, 255] { p.accent = Color32::from_rgba_unmultiplied(a[0], a[1], a[2], a[3]); }
    p
}

pub fn apply_theme(ctx: &egui::Context, s: &Settings) {
    let p = palette(s);
    ctx.set_pixels_per_point(s.scale);
    let mut v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.bg; v.window_fill = p.panel; v.extreme_bg_color = p.panel;
    v.override_text_color = Some(p.fg); v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.sel; v.selection.stroke = egui::Stroke::new(1.0_f32, p.accent);
    v.widgets.noninteractive.bg_fill = p.panel;
    v.widgets.inactive.bg_fill = p.panel;
    v.widgets.hovered.bg_fill = p.sel;
    v.widgets.active.bg_fill = p.accent;
    v.window_rounding = egui::Rounding::same(10.0);
    v.menu_rounding = egui::Rounding::same(10.0);
    ctx.set_visuals(v);
}

// ---------- Форматирование ----------
pub fn fmt_bytes(b: u64) -> String {
    const U: &[&str] = &["Б", "КБ", "МБ", "ГБ", "ТБ"];
    let mut v = b as f64; let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 { v /= 1024.0; i += 1; }
    format!("{:.1} {}", v, U[i])
}
pub fn fmt_rate(bps: f32) -> String {
    if bps <= 0.0 { return "0".into(); }
    if bps < 1024.0 { format!("{:.0} Б/с", bps) }
    else if bps < 1048576.0 { format!("{:.1} КБ/с", bps / 1024.0) }
    else { format!("{:.1} МБ/с", bps / 1048576.0) }
}
pub fn prio_name(p: u32) -> &'static str {
    match p { 0x40 => "Низкий", 0x4000 => "Ниже среднего", 0x20 => "Обычный", 0x8000 => "Выше среднего", 0x80 => "Высокий", 0x100 => "Реального времени", _ => "—" }
}
pub fn fmt_uptime(s: u64) -> String { format!("{}:{:02}:{:02}:{:02}", s / 86400, (s % 86400) / 3600, (s % 3600) / 60, s % 60) }