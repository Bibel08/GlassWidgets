#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod render;
mod telemetry;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use render::{to_wide, GlassCanvas, Rgba, W_LIGHT, W_REG, W_SEMI};
use serde::{Deserialize, Serialize};
use telemetry::{spawn_telemetry_workers, stop_telemetry, TelemetrySnapshot};

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, SetBkColor, SetTextColor, ANTIALIASED_QUALITY,
    DEFAULT_CHARSET, DEFAULT_PITCH, FF_SWISS, FW_NORMAL,
};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, ReleaseCapture, SetCapture, SetFocus, KEYEVENTF_KEYUP, VK_ESCAPE,
    VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_RETURN,
};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, GetWindowRect, GetWindowTextW,
    LoadCursorW, LoadIconW, PostQuitMessage, RegisterClassW, SendMessageW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, TrackPopupMenu,
    TranslateMessage, CS_DBLCLKS, ES_AUTOHSCROLL, HWND_BOTTOM, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    IDI_APPLICATION, MA_NOACTIVATE, MF_SEPARATOR, MF_STRING, MSG, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_NONOTIFY, TPM_RETURNCMD, WINDOWPOS, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_CTLCOLOREDIT,
    WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFONT, WM_TIMER, WM_WINDOWPOSCHANGING,
    WNDCLASSW, WS_BORDER, WS_CHILD, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

const WM_TRAY: u32 = WM_APP + 10;
const TIMER_TICK: usize = 1;
const MENU_TOGGLE: usize = 1001;
const MENU_MODE_1: usize = 1002;
const MENU_MODE_2: usize = 1003;
const MENU_RESET: usize = 1004;
const MENU_QUIT: usize = 1005;

const TRAY_CLASS: &str = "GlassWidgetsTrayHost";
const WIDGET_CLASS: &str = "GlassWidgetCardWnd";
const SEARCH_CLASS: &str = "GlassWidgetSearchPopup";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum WidgetKind {
    Clock,
    Analog,
    Music,
    Search,
    Launcher,
    Calendar,
    Pomodoro,
    System,
    Gpu,
    Uptime,
    Weather,
    QuickHub,
}

impl WidgetKind {
    const ALL: [WidgetKind; 12] = [
        WidgetKind::Clock,
        WidgetKind::Analog,
        WidgetKind::Music,
        WidgetKind::Search,
        WidgetKind::Launcher,
        WidgetKind::Calendar,
        WidgetKind::Pomodoro,
        WidgetKind::System,
        WidgetKind::Gpu,
        WidgetKind::Uptime,
        WidgetKind::Weather,
        WidgetKind::QuickHub,
    ];

    fn id(self) -> &'static str {
        match self {
            WidgetKind::Clock => "clock",
            WidgetKind::Analog => "analog",
            WidgetKind::Music => "music",
            WidgetKind::Search => "search",
            WidgetKind::Launcher => "launcher",
            WidgetKind::Calendar => "calendar",
            WidgetKind::Pomodoro => "pomodoro",
            WidgetKind::System => "system",
            WidgetKind::Gpu => "gpu",
            WidgetKind::Uptime => "uptime",
            WidgetKind::Weather => "weather",
            WidgetKind::QuickHub => "quickhub",
        }
    }

    /// Default 1-screen layout on right/primary monitor (0..1920 x 0..1080), zero overlaps
    fn rect_1screen(self) -> (i32, i32, i32, i32) {
        match self {
            WidgetKind::Clock => (28, 52, 310, 146),
            WidgetKind::Music => (28, 210, 310, 134),
            WidgetKind::Search => (28, 356, 310, 76),
            WidgetKind::Launcher => (28, 444, 314, 214),
            WidgetKind::Analog => (356, 52, 150, 150),
            WidgetKind::Calendar => (1254, 52, 314, 258),
            WidgetKind::Pomodoro => (1254, 322, 314, 152),
            WidgetKind::System => (1582, 52, 310, 202),
            WidgetKind::Gpu => (1582, 266, 310, 176),
            WidgetKind::Uptime => (1582, 454, 310, 134),
            WidgetKind::Weather => (1582, 600, 310, 118),
            WidgetKind::QuickHub => (1582, 730, 310, 168),
        }
    }

    /// Default 2-screen layout: Left (-1920..0) monitoring/analog/weather/hub + Right (0..1920) workspace
    fn rect_2screen(self) -> (i32, i32, i32, i32) {
        match self {
            WidgetKind::Clock => (28, 52, 310, 146),
            WidgetKind::Music => (28, 210, 310, 134),
            WidgetKind::Search => (28, 356, 310, 76),
            WidgetKind::Launcher => (28, 444, 314, 214),
            WidgetKind::Calendar => (1578, 52, 314, 258),
            WidgetKind::Pomodoro => (1578, 322, 314, 152),
            WidgetKind::System => (-1892, 52, 310, 202),
            WidgetKind::Gpu => (-1892, 266, 310, 176),
            WidgetKind::Uptime => (-1892, 454, 310, 134),
            WidgetKind::Analog => (-1035, 44, 150, 150),
            WidgetKind::Weather => (-338, 52, 310, 118),
            WidgetKind::QuickHub => (-338, 182, 310, 168),
        }
    }

    fn default_rect(self, two_screens: bool) -> (i32, i32, i32, i32) {
        if two_screens { self.rect_2screen() } else { self.rect_1screen() }
    }
}

#[derive(Clone, Copy, Debug)]
enum BtnAction {
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    SearchGoogle,
    SearchYouTube,
    LaunchApp(usize),
    PomoToggle,
    PomoReset,
    PomoSwitchMode,
    OpenGlassMode,
    OpenFiles,
    SwitchLayout(bool),
}

#[derive(Clone, Copy)]
struct HitBtn {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    action: BtnAction,
}

impl HitBtn {
    fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct AppEntry {
    label: String,
    exe: String,
    #[serde(default)]
    args: String,
    fill: [u8; 4],
    border: [u8; 4],
}

#[derive(Clone, Serialize, Deserialize)]
struct QuickBtnConfig {
    label: String,
    exe: String,
    #[serde(default)]
    args: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct UserConfig {
    #[serde(default)]
    user_name: String,
    #[serde(default)]
    apps: Vec<AppEntry>,
    #[serde(default = "default_quick_left")]
    quick_left: QuickBtnConfig,
    #[serde(default = "default_quick_right")]
    quick_right: QuickBtnConfig,
}

fn default_quick_left() -> QuickBtnConfig {
    QuickBtnConfig {
        label: "Paramètres".to_string(),
        exe: "ms-settings:".to_string(),
        args: String::new(),
    }
}

fn default_quick_right() -> QuickBtnConfig {
    QuickBtnConfig {
        label: "Fichiers".to_string(),
        exe: "explorer.exe".to_string(),
        args: String::new(),
    }
}

fn default_user_name() -> String {
    let raw = std::env::var("USERNAME").unwrap_or_else(|_| "USER".to_string());
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(24)
        .collect::<String>()
        .trim()
        .to_uppercase();
    if clean.is_empty() { "USER".to_string() } else { clean }
}

fn default_apps() -> Vec<AppEntry> {
    vec![
        AppEntry {
            label: "Valorant".into(),
            exe: r"C:\Riot Games\Riot Client\RiotClientServices.exe".into(),
            args: "--launch-product=valorant --launch-patchline=live".into(),
            fill: [150, 48, 62, 155],
            border: [255, 110, 128, 120],
        },
        AppEntry {
            label: "League of Legends".into(),
            exe: r"C:\Riot Games\Riot Client\RiotClientServices.exe".into(),
            args: "--launch-product=league_of_legends --launch-patchline=live".into(),
            fill: [48, 86, 156, 155],
            border: [110, 165, 255, 120],
        },
        AppEntry {
            label: "Discord".into(),
            exe: r"%LOCALAPPDATA%\Discord\Update.exe".into(),
            args: "--processStart Discord.exe".into(),
            fill: [78, 84, 168, 155],
            border: [140, 148, 255, 120],
        },
        AppEntry {
            label: "Terminal".into(),
            exe: "wt.exe".into(),
            args: String::new(),
            fill: [78, 84, 168, 155],
            border: [255, 162, 92, 120],
        },
        AppEntry {
            label: "Steam".into(),
            exe: r"C:\Program Files (x86)\Steam\steam.exe".into(),
            args: String::new(),
            fill: [40, 96, 134, 155],
            border: [98, 182, 232, 120],
        },
        AppEntry {
            label: "Brave".into(),
            exe: r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe".into(),
            args: String::new(),
            fill: [152, 86, 40, 155],
            border: [86, 220, 178, 120],
        },
    ]
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            user_name: default_user_name(),
            apps: default_apps(),
            quick_left: default_quick_left(),
            quick_right: default_quick_right(),
        }
    }
}

fn exe_dir_file(name: &str) -> PathBuf {
    let mut p = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    p.pop();
    p.push(name);
    p
}

fn load_config() -> UserConfig {
    let mut cfg = std::fs::read_to_string(exe_dir_file("widgets_config.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<UserConfig>(&s).ok())
        .unwrap_or_default();
    let clean_name: String = cfg
        .user_name
        .chars()
        .filter(|c| !c.is_control())
        .take(24)
        .collect::<String>()
        .trim()
        .to_uppercase();
    cfg.user_name = if clean_name.is_empty() { default_user_name() } else { clean_name };
    if cfg.apps.is_empty() {
        cfg.apps = default_apps();
    } else if cfg.apps.len() > 6 {
        cfg.apps.truncate(6);
    }
    cfg
}

fn expand_env_vars(s: &str) -> String {
    let mut out = s.to_string();
    for key in ["LOCALAPPDATA", "APPDATA", "USERPROFILE", "PROGRAMFILES", "PROGRAMFILES(X86)"] {
        let token = format!("%{}%", key);
        if out.contains(&token) {
            if let Ok(val) = std::env::var(key) {
                out = out.replace(&token, &val);
            }
        }
    }
    out
}

fn widget_buttons(kind: WidgetKind) -> Vec<HitBtn> {
    match kind {
        WidgetKind::Music => vec![
            HitBtn { x: 24, y: 82, w: 80, h: 34, action: BtnAction::MediaPrev },
            HitBtn { x: 115, y: 82, w: 80, h: 34, action: BtnAction::MediaPlayPause },
            HitBtn { x: 206, y: 82, w: 80, h: 34, action: BtnAction::MediaNext },
        ],
        WidgetKind::Search => vec![
            HitBtn { x: 14, y: 16, w: 192, h: 44, action: BtnAction::SearchGoogle },
            HitBtn { x: 214, y: 16, w: 82, h: 44, action: BtnAction::SearchYouTube },
        ],
        WidgetKind::Launcher => {
            let mut v = Vec::with_capacity(6);
            for i in 0..6 {
                let col = (i % 2) as i32;
                let row = (i / 2) as i32;
                v.push(HitBtn {
                    x: 16 + col * 145,
                    y: 44 + row * 52,
                    w: 136,
                    h: 44,
                    action: BtnAction::LaunchApp(i),
                });
            }
            v
        }
        WidgetKind::Pomodoro => vec![
            HitBtn { x: 18, y: 102, w: 106, h: 34, action: BtnAction::PomoToggle },
            HitBtn { x: 132, y: 102, w: 74, h: 34, action: BtnAction::PomoReset },
            HitBtn { x: 214, y: 102, w: 82, h: 34, action: BtnAction::PomoSwitchMode },
        ],
        WidgetKind::QuickHub => vec![
            HitBtn { x: 18, y: 70, w: 132, h: 34, action: BtnAction::OpenGlassMode },
            HitBtn { x: 160, y: 70, w: 132, h: 34, action: BtnAction::OpenFiles },
            HitBtn { x: 18, y: 118, w: 132, h: 34, action: BtnAction::SwitchLayout(false) },
            HitBtn { x: 160, y: 118, w: 132, h: 34, action: BtnAction::SwitchLayout(true) },
        ],
        _ => Vec::new(),
    }
}

#[derive(Clone, Debug)]
struct PomodoroState {
    running: bool,
    is_break: bool,
    remaining_sec: u32,
}

impl PomodoroState {
    fn new() -> Self {
        Self { running: false, is_break: false, remaining_sec: 25 * 60 }
    }

    fn total_sec(&self) -> u32 {
        if self.is_break { 5 * 60 } else { 25 * 60 }
    }

    fn toggle(&mut self) {
        self.running = !self.running;
    }

    fn reset(&mut self) {
        self.running = false;
        self.remaining_sec = self.total_sec();
    }

    fn switch_mode(&mut self) {
        self.running = false;
        self.is_break = !self.is_break;
        self.remaining_sec = self.total_sec();
    }

    fn tick(&mut self) -> bool {
        if !self.running {
            return false;
        }
        if self.remaining_sec > 0 {
            self.remaining_sec -= 1;
            true
        } else {
            self.switch_mode();
            true
        }
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct SavedLayout {
    #[serde(default)]
    two_screens: bool,
    #[serde(default)]
    positions_1: HashMap<String, (i32, i32)>,
    #[serde(default)]
    positions_2: HashMap<String, (i32, i32)>,
}

fn clamp_coord(pos: (i32, i32)) -> (i32, i32) {
    (pos.0.clamp(-7680, 7680), pos.1.clamp(-4320, 4320))
}

fn load_layout() -> SavedLayout {
    let mut layout = std::fs::read_to_string(exe_dir_file("widgets_layout.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<SavedLayout>(&s).ok())
        .unwrap_or_default();
    for v in layout.positions_1.values_mut() {
        *v = clamp_coord(*v);
    }
    for v in layout.positions_2.values_mut() {
        *v = clamp_coord(*v);
    }
    layout
}

fn save_layout(layout: &SavedLayout) {
    if let Ok(json) = serde_json::to_string_pretty(layout) {
        let _ = std::fs::write(exe_dir_file("widgets_layout.json"), json);
    }
}

struct WidgetWindow {
    kind: WidgetKind,
    hwnd: HWND,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

struct DragState {
    hwnd: HWND,
    start_cursor: POINT,
    start_x: i32,
    start_y: i32,
}

struct AppState {
    widgets: Vec<WidgetWindow>,
    layout: SavedLayout,
    config: UserConfig,
    telemetry: Arc<Mutex<TelemetrySnapshot>>,
    pomo: PomodoroState,
    visible: bool,
    drag: Option<DragState>,
    search_popup: HWND,
    search_edit: HWND,
    search_youtube: bool,
    search_font: isize,
    search_brush: isize,
    last_day: u16,
    tick_count: u64,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn fr_day(dow: u16) -> &'static str {
    match dow {
        0 => "Dimanche",
        1 => "Lundi",
        2 => "Mardi",
        3 => "Mercredi",
        4 => "Jeudi",
        5 => "Vendredi",
        6 => "Samedi",
        _ => "",
    }
}

fn fr_month(m: u16) -> &'static str {
    match m {
        1 => "Janvier",
        2 => "Février",
        3 => "Mars",
        4 => "Avril",
        5 => "Mai",
        6 => "Juin",
        7 => "Juillet",
        8 => "Août",
        9 => "Septembre",
        10 => "Octobre",
        11 => "Novembre",
        12 => "Décembre",
        _ => "",
    }
}

fn fr_month_upper(m: u16) -> &'static str {
    match m {
        1 => "JANVIER",
        2 => "FÉVRIER",
        3 => "MARS",
        4 => "AVRIL",
        5 => "MAI",
        6 => "JUIN",
        7 => "JUILLET",
        8 => "AOÛT",
        9 => "SEPTEMBRE",
        10 => "OCTOBRE",
        11 => "NOVEMBRE",
        12 => "DÉCEMBRE",
        _ => "",
    }
}

fn draw_header(c: &mut GlassCanvas, dot: Rgba, title: &str) {
    c.fill_circle(21.0, 21.0, 3.8, dot);
    c.draw_text(title, 32, 11, c.w - 44, 20, 12, W_REG, Rgba::new(212, 226, 244, 255), 0);
}

fn draw_bar(c: &mut GlassCanvas, x: i32, y: i32, w: i32, h: i32, pct: u32, col: Rgba) {
    c.fill_round_rect(x, y, w, h, (h as f32) * 0.5, Rgba::new(255, 255, 255, 34), None);
    let fw = ((w as f32) * (pct.min(100) as f32 / 100.0)).round() as i32;
    if fw >= h {
        c.fill_round_rect(x, y, fw, h, (h as f32) * 0.5, col, None);
    } else if fw > 0 {
        c.fill_round_rect(x, y, h.min(w), h, (h as f32) * 0.5, col, None);
    }
}

fn render_widget(
    kind: WidgetKind,
    w: i32,
    h: i32,
    st: &SYSTEMTIME,
    snap: &TelemetrySnapshot,
    pomo: &PomodoroState,
    two_screens: bool,
    cfg: &UserConfig,
) -> GlassCanvas {
    let mut c = GlassCanvas::new(w, h);
    let white = Rgba::new(255, 255, 255, 255);
    let muted = Rgba::new(196, 212, 232, 255);
    let soft = Rgba::new(160, 178, 204, 255);

    match kind {
        WidgetKind::Clock => {
            c.draw_glass_card(18.0);
            let greet = if st.wHour < 6 || st.wHour >= 18 {
                format!("BONSOIR, {}", cfg.user_name)
            } else {
                format!("BONJOUR, {}", cfg.user_name)
            };
            draw_header(&mut c, Rgba::new(56, 224, 160, 255), &greet);
            // Unified sleek light HH:MM:SS (same clean light weight, no tiny bold seconds)
            let full_time = format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond);
            c.draw_text(&full_time, 18, 38, w - 36, 62, 50, W_LIGHT, white, 0);
            let date_str = format!(
                "{} {} {} {}",
                fr_day(st.wDayOfWeek),
                st.wDay,
                fr_month(st.wMonth),
                st.wYear
            );
            c.draw_text(&date_str, 20, 108, w - 40, 24, 14, W_REG, Rgba::new(228, 238, 250, 255), 0);
        }

        WidgetKind::Analog => {
            c.draw_glass_circle_card();
            let cx = w as f32 * 0.5;
            let cy = h as f32 * 0.5;
            let rad = cx.min(cy) - 10.0;
            for i in 0..12 {
                let ang = (i as f32) * std::f32::consts::TAU / 12.0 - std::f32::consts::FRAC_PI_2;
                let inner = if i % 3 == 0 { rad - 10.0 } else { rad - 5.0 };
                let thick = if i % 3 == 0 { 2.2 } else { 1.2 };
                let col = if i % 3 == 0 {
                    Rgba::new(255, 255, 255, 235)
                } else {
                    Rgba::new(210, 224, 245, 140)
                };
                c.draw_line_aa(
                    cx + ang.cos() * inner,
                    cy + ang.sin() * inner,
                    cx + ang.cos() * rad,
                    cy + ang.sin() * rad,
                    thick,
                    col,
                );
            }
            let h_ang = (((st.wHour % 12) as f32) + (st.wMinute as f32) / 60.0)
                * std::f32::consts::TAU / 12.0
                - std::f32::consts::FRAC_PI_2;
            let m_ang = ((st.wMinute as f32) + (st.wSecond as f32) / 60.0)
                * std::f32::consts::TAU / 60.0
                - std::f32::consts::FRAC_PI_2;
            let s_ang = (st.wSecond as f32) * std::f32::consts::TAU / 60.0
                - std::f32::consts::FRAC_PI_2;

            c.draw_line_aa(cx, cy, cx + h_ang.cos() * (rad * 0.50), cy + h_ang.sin() * (rad * 0.50), 3.6, white);
            c.draw_line_aa(cx, cy, cx + m_ang.cos() * (rad * 0.72), cy + m_ang.sin() * (rad * 0.72), 2.4, Rgba::new(225, 236, 255, 255));
            c.draw_line_aa(
                cx - s_ang.cos() * 10.0,
                cy - s_ang.sin() * 10.0,
                cx + s_ang.cos() * (rad * 0.80),
                cy + s_ang.sin() * (rad * 0.80),
                1.4,
                Rgba::new(66, 228, 178, 255),
            );
            c.fill_circle(cx, cy, 4.0, Rgba::new(66, 228, 178, 255));
            c.fill_circle(cx, cy, 1.8, white);
        }

        WidgetKind::Music => {
            c.draw_glass_card(18.0);
            let dot = if snap.media_playing {
                Rgba::new(56, 224, 152, 255)
            } else {
                Rgba::new(150, 168, 194, 255)
            };
            let hdr = if snap.media_playing {
                "MUSIQUE · EN LECTURE"
            } else {
                "MUSIQUE · PAUSE"
            };
            draw_header(&mut c, dot, hdr);
            c.draw_text(&snap.media_title, 20, 36, w - 40, 24, 16, W_SEMI, white, 0);
            c.draw_text(&snap.media_artist, 20, 58, w - 40, 18, 13, W_REG, muted, 0);

            let btn_bg = Rgba::new(255, 255, 255, 26);
            let btn_bd = Some(Rgba::new(255, 255, 255, 65));
            let play_bg = if snap.media_playing {
                Rgba::new(34, 164, 122, 195)
            } else {
                Rgba::new(40, 136, 108, 160)
            };
            let play_bd = Some(Rgba::new(104, 240, 190, 135));
            c.fill_round_rect(24, 82, 80, 34, 10.0, btn_bg, btn_bd);
            c.fill_round_rect(115, 82, 80, 34, 10.0, play_bg, play_bd);
            c.fill_round_rect(206, 82, 80, 34, 10.0, btn_bg, btn_bd);

            // Crisp vector icons (zero ugly Unicode arrows/glyphs!)
            let cy = 99.0;
            // Prev icon centered at x=64
            c.fill_round_rect(56, 93, 2, 12, 1.0, white, None);
            c.fill_triangle(59.0, cy, 71.0, cy - 6.0, 71.0, cy + 6.0, white);
            // Play / Pause icon centered at x=155
            if snap.media_playing {
                c.fill_round_rect(149, 92, 4, 14, 1.5, white, None);
                c.fill_round_rect(157, 92, 4, 14, 1.5, white, None);
            } else {
                c.fill_triangle(150.0, cy - 7.0, 163.0, cy, 150.0, cy + 7.0, white);
            }
            // Next icon centered at x=246
            c.fill_triangle(239.0, cy - 6.0, 251.0, cy, 239.0, cy + 6.0, white);
            c.fill_round_rect(252, 93, 2, 12, 1.0, white, None);
        }

        WidgetKind::Search => {
            c.draw_glass_card(18.0);
            c.fill_round_rect(14, 16, 192, 44, 12.0, Rgba::new(255, 255, 255, 22), Some(Rgba::new(255, 255, 255, 65)));
            c.draw_text("Rechercher Google...", 26, 16, 170, 44, 13, W_REG, Rgba::new(225, 235, 248, 255), 0);
            c.fill_round_rect(214, 16, 82, 44, 12.0, Rgba::new(172, 44, 58, 185), Some(Rgba::new(255, 118, 132, 130)));
            c.draw_text("YouTube", 214, 16, 82, 44, 13, W_REG, white, 1);
        }

        WidgetKind::Launcher => {
            c.draw_glass_card(18.0);
            draw_header(&mut c, Rgba::new(176, 126, 255, 255), "LANCEUR · JEUX & APPS");
            for (i, app) in cfg.apps.iter().take(6).enumerate() {
                let col = (i % 2) as i32;
                let row = (i / 2) as i32;
                let bx = 16 + col * 145;
                let by = 44 + row * 52;
                let fill = Rgba::new(app.fill[0], app.fill[1], app.fill[2], app.fill[3]);
                let border = Rgba::new(app.border[0], app.border[1], app.border[2], app.border[3]);
                c.fill_round_rect(bx, by, 136, 44, 11.0, fill, Some(border));
                c.draw_text(&app.label, bx + 4, by, 128, 44, 13, W_REG, white, 1);
            }
        }

        WidgetKind::Calendar => {
            c.draw_glass_card(18.0);
            let title = format!("{} {}", fr_month_upper(st.wMonth), st.wYear);
            draw_header(&mut c, Rgba::new(56, 224, 160, 255), &title);

            let cols = ["L", "M", "M", "J", "V", "S", "D"];
            let start_x = 18;
            let cell_w = 40;
            for (i, lbl) in cols.iter().enumerate() {
                let col = if i >= 5 {
                    Rgba::new(118, 178, 255, 255)
                } else {
                    soft
                };
                c.draw_text(lbl, start_x + (i as i32) * cell_w, 40, cell_w, 20, 12, W_REG, col, 1);
            }

            let first_dow = ((st.wDayOfWeek as i32) - (st.wDay as i32 - 1)).rem_euclid(7);
            let offset = (first_dow + 6) % 7; // Monday=0 .. Sunday=6
            let max_d = days_in_month(st.wYear as i32, st.wMonth as i32);
            for d in 1..=max_d {
                let idx = offset + (d - 1);
                let col_i = idx % 7;
                let row_i = idx / 7;
                let cx = start_x + col_i * cell_w;
                let cy = 66 + row_i * 31;
                let is_today = d == st.wDay as i32;
                if is_today {
                    c.fill_circle(cx as f32 + cell_w as f32 * 0.5, cy as f32 + 13.0, 13.5, Rgba::new(40, 196, 138, 235));
                }
                let txt_col = if is_today {
                    white
                } else if col_i >= 5 {
                    Rgba::new(146, 190, 250, 255)
                } else {
                    Rgba::new(236, 242, 250, 255)
                };
                let ds = d.to_string();
                c.draw_text(&ds, cx, cy, cell_w, 26, 13, if is_today { W_SEMI } else { W_REG }, txt_col, 1);
            }
        }

        WidgetKind::Pomodoro => {
            c.draw_glass_card(18.0);
            let (dot, hdr, bar_col) = if pomo.is_break {
                (Rgba::new(72, 218, 172, 255), "POMODORO · PAUSE (5 MIN)", Rgba::new(56, 212, 162, 255))
            } else {
                (Rgba::new(255, 102, 124, 255), "POMODORO · FOCUS (25 MIN)", Rgba::new(244, 88, 114, 255))
            };
            draw_header(&mut c, dot, hdr);
            let mm = pomo.remaining_sec / 60;
            let ss = pomo.remaining_sec % 60;
            let timer_s = format!("{:02}:{:02}", mm, ss);
            c.draw_text(&timer_s, 18, 34, w - 36, 46, 40, W_LIGHT, white, 1);

            let pct = ((pomo.remaining_sec as f32 / pomo.total_sec().max(1) as f32) * 100.0).round() as u32;
            draw_bar(&mut c, 18, 86, w - 36, 6, pct, bar_col);

            let toggle_col = if pomo.running {
                Rgba::new(196, 122, 36, 195)
            } else {
                Rgba::new(36, 152, 112, 190)
            };
            c.fill_round_rect(18, 102, 106, 34, 10.0, toggle_col, Some(Rgba::new(255, 255, 255, 80)));
            c.fill_round_rect(132, 102, 74, 34, 10.0, Rgba::new(255, 255, 255, 28), Some(Rgba::new(255, 255, 255, 65)));
            c.fill_round_rect(214, 102, 82, 34, 10.0, Rgba::new(54, 112, 196, 175), Some(Rgba::new(124, 182, 255, 115)));

            c.draw_text(if pomo.running { "Pause" } else { "Démarrer" }, 18, 102, 106, 34, 13, W_REG, white, 1);
            c.draw_text("Reset", 132, 102, 74, 34, 13, W_REG, white, 1);
            c.draw_text("5 / 25m", 214, 102, 82, 34, 13, W_REG, white, 1);
        }

        WidgetKind::System => {
            c.draw_glass_card(18.0);
            draw_header(&mut c, Rgba::new(82, 178, 255, 255), "SYSTÈME · EN DIRECT");

            c.draw_text("CPU", 18, 42, 120, 18, 12, W_REG, muted, 0);
            c.draw_text(&format!("{}%", snap.cpu_pct), 140, 42, w - 158, 18, 13, W_SEMI, Rgba::new(98, 232, 172, 255), 2);
            draw_bar(&mut c, 18, 65, w - 36, 7, snap.cpu_pct, Rgba::new(72, 218, 158, 255));

            c.draw_text("MÉMOIRE RAM", 18, 86, 130, 18, 12, W_REG, muted, 0);
            c.draw_text(
                &format!("{:.1} / {:.1} Go", snap.ram_used_gb, snap.ram_total_gb),
                148, 86, w - 166, 18, 12, W_SEMI, Rgba::new(112, 196, 255, 255), 2,
            );
            draw_bar(&mut c, 18, 109, w - 36, 7, snap.ram_pct, Rgba::new(84, 174, 255, 255));

            c.draw_text("DISQUE C:", 18, 130, 110, 18, 12, W_REG, muted, 0);
            c.draw_text(
                &format!("{} Go libres", snap.disk_free_gb),
                128, 130, w - 146, 18, 12, W_SEMI, Rgba::new(192, 152, 255, 255), 2,
            );
            draw_bar(&mut c, 18, 153, w - 36, 7, snap.disk_pct, Rgba::new(168, 122, 255, 255));

            c.draw_text("Double-clic : Gestionnaire des tâches", 18, 174, w - 36, 16, 11, W_REG, soft, 0);
        }

        WidgetKind::Gpu => {
            c.draw_glass_card(18.0);
            let title = format!("GPU · {}", snap.gpu_name);
            draw_header(&mut c, Rgba::new(118, 232, 92, 255), &title);
            let temp_col = if snap.gpu_temp >= 78 {
                Rgba::new(255, 104, 114, 255)
            } else if snap.gpu_temp >= 62 {
                Rgba::new(255, 196, 86, 255)
            } else {
                Rgba::new(255, 214, 102, 255)
            };
            c.draw_text(&format!("{}°C", snap.gpu_temp), w - 76, 11, 58, 20, 13, W_SEMI, temp_col, 2);

            c.draw_text("CHARGE GPU", 18, 44, 120, 18, 12, W_REG, muted, 0);
            c.draw_text(&format!("{}%", snap.gpu_util), 150, 44, w - 168, 18, 13, W_SEMI, Rgba::new(118, 236, 112, 255), 2);
            draw_bar(&mut c, 18, 67, w - 36, 7, snap.gpu_util, Rgba::new(102, 224, 96, 255));

            c.draw_text("VRAM", 18, 88, 100, 18, 12, W_REG, muted, 0);
            c.draw_text(
                &format!("{:.1} / {:.1} Go", snap.vram_used_gb, snap.vram_total_gb),
                120, 88, w - 138, 18, 12, W_SEMI, Rgba::new(104, 204, 255, 255), 2,
            );
            draw_bar(&mut c, 18, 111, w - 36, 7, snap.vram_pct, Rgba::new(72, 184, 255, 255));

            c.draw_text("Consommation", 18, 138, 140, 20, 12, W_REG, soft, 0);
            c.draw_text(&format!("{} W", snap.gpu_power_w), 160, 138, w - 178, 20, 13, W_SEMI, Rgba::new(255, 134, 182, 255), 2);
        }

        WidgetKind::Uptime => {
            c.draw_glass_card(18.0);
            let hdr = format!("ÉTAT SYSTÈME · {}", snap.host_name);
            draw_header(&mut c, Rgba::new(98, 212, 255, 255), &hdr);

            c.draw_text("Allumé depuis", 18, 44, 120, 20, 12, W_REG, soft, 0);
            c.draw_text(&snap.uptime_str, 138, 44, w - 156, 20, 13, W_REG, white, 2);

            c.draw_text("Adresse IP locale", 18, 72, 130, 20, 12, W_REG, soft, 0);
            c.draw_text(&snap.local_ip, 148, 72, w - 166, 20, 13, W_REG, Rgba::new(124, 206, 255, 255), 2);

            c.draw_text("Réseau", 18, 100, 120, 20, 12, W_REG, soft, 0);
            let net_ok = snap.local_ip != "Hors ligne" && snap.local_ip != "...";
            c.draw_text(
                if net_ok { "Connecté" } else { "Vérification..." },
                140, 100, w - 158, 20, 13, W_REG,
                if net_ok { Rgba::new(78, 232, 166, 255) } else { Rgba::new(255, 204, 96, 255) },
                2,
            );
        }

        WidgetKind::Weather => {
            c.draw_glass_card(18.0);
            draw_header(&mut c, Rgba::new(255, 214, 92, 255), "MÉTÉO · EN DIRECT");
            c.draw_text(&snap.weather_temp, 18, 42, 100, 52, 40, W_LIGHT, white, 0);
            c.draw_text(&snap.weather_cond, 122, 46, w - 138, 24, 15, W_REG, Rgba::new(240, 246, 255, 255), 0);
            c.draw_text(&snap.weather_meta, 122, 72, w - 138, 20, 12, W_REG, muted, 0);
        }

        WidgetKind::QuickHub => {
            c.draw_glass_card(18.0);
            let hdr = if snap.on_ac { "BATTERIE · SUR SECTEUR" } else { "BATTERIE · AUTONOMIE" };
            let dot = if snap.on_ac { Rgba::new(78, 232, 166, 255) } else { Rgba::new(255, 196, 86, 255) };
            draw_header(&mut c, dot, hdr);
            c.draw_text(&format!("{}%", snap.bat_pct), w - 68, 11, 50, 20, 13, W_SEMI, dot, 2);
            draw_bar(&mut c, 18, 44, w - 36, 7, snap.bat_pct, dot);

            let btn_idle = Rgba::new(255, 255, 255, 26);
            let bd_idle = Some(Rgba::new(255, 255, 255, 65));
            c.fill_round_rect(18, 70, 132, 34, 10.0, btn_idle, bd_idle);
            c.fill_round_rect(160, 70, 132, 34, 10.0, btn_idle, bd_idle);
            c.draw_text(&cfg.quick_left.label, 18, 70, 132, 34, 13, W_REG, white, 1);
            c.draw_text(&cfg.quick_right.label, 160, 70, 132, 34, 13, W_REG, white, 1);

            // 1 Écran / 2 Écrans quick switcher right on the desktop!
            let active_bg = Rgba::new(42, 146, 198, 190);
            let active_bd = Some(Rgba::new(124, 212, 255, 155));
            let (bg1, bd1, bg2, bd2) = if two_screens {
                (btn_idle, bd_idle, active_bg, active_bd)
            } else {
                (active_bg, active_bd, btn_idle, bd_idle)
            };
            c.fill_round_rect(18, 118, 132, 34, 10.0, bg1, bd1);
            c.fill_round_rect(160, 118, 132, 34, 10.0, bg2, bd2);
            c.draw_text("1 Écran", 18, 118, 132, 34, 13, if !two_screens { W_SEMI } else { W_REG }, white, 1);
            c.draw_text("2 Écrans", 160, 118, 132, 34, 13, if two_screens { W_SEMI } else { W_REG }, white, 1);
        }
    }

    c
}

fn send_media_key(vk: u8) {
    unsafe {
        keybd_event(vk, 0, 0, 0);
        keybd_event(vk, 0, KEYEVENTF_KEYUP, 0);
    }
}

fn is_safe_https_url(url: &str) -> bool {
    url.starts_with("https://")
        && url.len() <= 2048
        && !url.chars().any(|c| c.is_control() || c == '\0')
}

fn is_safe_launch_target(target: &str) -> bool {
    let t = target.trim();
    if t.is_empty() || t.len() > 512 || t.chars().any(|c| c.is_control() || c == '\0') {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "taskmgr.exe" | "explorer.exe" | "wt.exe" | "notepad.exe" | "ms-settings:"
    ) {
        return true;
    }
    if lower.starts_with("https://") {
        return is_safe_https_url(t);
    }
    // Reject UNC network paths and arbitrary URI schemes; require an existing local file
    if t.starts_with("\\\\") || t.contains("://") {
        return false;
    }
    let path = std::path::Path::new(t);
    path.is_absolute() && path.is_file()
}

fn open_https_url(url: &str) {
    if !is_safe_https_url(url) {
        return;
    }
    let op = to_wide("open");
    let file = to_wide(url);
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOW,
        );
    }
}

fn shell_open(target: &str, args: &str) {
    let expanded = expand_env_vars(target);
    let clean_target = expanded.trim();
    if !is_safe_launch_target(clean_target) || args.chars().any(|c| c.is_control() || c == '\0') {
        return;
    }
    let op = to_wide("open");
    let file = to_wide(clean_target);
    let params = to_wide(args);
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            if args.is_empty() { std::ptr::null() } else { params.as_ptr() },
            std::ptr::null(),
            SW_SHOW,
        );
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn open_search_popup(youtube: bool) {
    let info = APP.with(|cell| {
        let mut b = cell.borrow_mut();
        let st = b.as_mut()?;
        st.search_youtube = youtube;
        let sw = st.widgets.iter().find(|w| w.kind == WidgetKind::Search);
        let (px, py) = sw.map(|w| (w.x, w.y)).unwrap_or((28, 356));
        Some((st.search_popup, st.search_edit, px, py))
    });
    if let Some((popup, edit, px, py)) = info {
        unsafe {
            let empty = to_wide("");
            SetWindowTextW(edit, empty.as_ptr());
            let title = to_wide(if youtube {
                "Recherche YouTube (Entrée)"
            } else {
                "Recherche Google (Entrée)"
            });
            SetWindowTextW(popup, title.as_ptr());
            SetWindowPos(popup, HWND_TOPMOST, px, py, 330, 62, 0);
            ShowWindow(popup, SW_SHOW);
            SetForegroundWindow(popup);
            SetFocus(edit);
        }
    }
}

fn submit_search_popup() {
    let info = APP.with(|cell| {
        let b = cell.borrow();
        let st = b.as_ref()?;
        Some((st.search_popup, st.search_edit, st.search_youtube))
    });
    if let Some((popup, edit, yt)) = info {
        let mut buf = [0u16; 512];
        let len = unsafe { GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32) };
        unsafe { ShowWindow(popup, SW_HIDE); }
        if len > 0 {
            let query = String::from_utf16_lossy(&buf[..len as usize]).trim().to_string();
            if !query.is_empty() {
                let url = if yt {
                    format!("https://www.youtube.com/results?search_query={}", url_encode(&query))
                } else {
                    format!("https://www.google.com/search?q={}", url_encode(&query))
                };
                open_https_url(&url);
            }
        }
    }
}

fn redraw_single_widget(kind: WidgetKind) {
    let job = APP.with(|cell| {
        let b = cell.borrow();
        let st = b.as_ref()?;
        let w = st.widgets.iter().find(|x| x.kind == kind)?;
        let snap = st.telemetry.lock().ok()?.clone();
        Some((w.hwnd, w.w, w.h, snap, st.pomo.clone(), st.layout.two_screens, st.config.clone()))
    });
    if let Some((hwnd, w, h, snap, pomo, two_screens, cfg)) = job {
        let mut sys_time: SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut sys_time); }
        let canvas = render_widget(kind, w, h, &sys_time, &snap, &pomo, two_screens, &cfg);
        canvas.present_to_hwnd(hwnd);
    }
}

fn redraw_widgets(all: bool) {
    let mut sys_time: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut sys_time); }

    let (jobs, cfg): (Vec<(WidgetKind, HWND, i32, i32, TelemetrySnapshot, PomodoroState, bool)>, UserConfig) = APP.with(|cell| {
        let mut b = cell.borrow_mut();
        let Some(st) = b.as_mut() else { return (Vec::new(), UserConfig::default()); };
        if !st.visible && !all {
            return (Vec::new(), st.config.clone());
        }
        st.tick_count += 1;
        let pomo_changed = st.pomo.tick();
        let day_changed = st.last_day != sys_time.wDay;
        if day_changed {
            st.last_day = sys_time.wDay;
        }
        let slow_tick = st.tick_count % 2 == 0;
        let snap = st.telemetry.lock().map(|g| g.clone()).unwrap_or_default();
        let pomo = st.pomo.clone();
        let two_screens = st.layout.two_screens;

        let list = st.widgets
            .iter()
            .filter(|w| {
                if all {
                    return true;
                }
                match w.kind {
                    WidgetKind::Clock | WidgetKind::Analog => true,
                    WidgetKind::Pomodoro => pomo_changed,
                    WidgetKind::Calendar => day_changed,
                    WidgetKind::Search | WidgetKind::Launcher => false,
                    _ => slow_tick,
                }
            })
            .map(|w| (w.kind, w.hwnd, w.w, w.h, snap.clone(), pomo.clone(), two_screens))
            .collect();
        (list, st.config.clone())
    });

    for (kind, hwnd, w, h, snap, pomo, two_screens) in jobs {
        let canvas = render_widget(kind, w, h, &sys_time, &snap, &pomo, two_screens, &cfg);
        canvas.present_to_hwnd(hwnd);
    }
}

fn apply_layout_mode(two_screens: bool, reset_custom: bool) {
    let moves: Vec<(HWND, i32, i32)> = APP.with(|cell| {
        let mut b = cell.borrow_mut();
        let Some(st) = b.as_mut() else { return Vec::new(); };
        st.layout.two_screens = two_screens;
        st.visible = true;
        if reset_custom {
            if two_screens {
                st.layout.positions_2.clear();
            } else {
                st.layout.positions_1.clear();
            }
        }
        let saved_map = if two_screens {
            &st.layout.positions_2
        } else {
            &st.layout.positions_1
        };
        for w in &mut st.widgets {
            let (dx, dy, _, _) = w.kind.default_rect(two_screens);
            let (nx, ny) = saved_map.get(w.kind.id()).copied().unwrap_or((dx, dy));
            w.x = nx;
            w.y = ny;
        }
        save_layout(&st.layout);
        st.widgets.iter().map(|w| (w.hwnd, w.x, w.y)).collect()
    });

    unsafe {
        for (wh, x, y) in moves {
            ShowWindow(wh, SW_SHOWNOACTIVATE);
            SetWindowPos(wh, HWND_BOTTOM, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    redraw_single_widget(WidgetKind::QuickHub);
}

fn execute_button(action: BtnAction) {
    match action {
        BtnAction::MediaPrev => send_media_key(VK_MEDIA_PREV_TRACK as u8),
        BtnAction::MediaPlayPause => {
            // Instant optimistic UI toggle so user gets immediate feedback before Spotify responds
            APP.with(|cell| {
                if let Some(st) = cell.borrow().as_ref() {
                    if let Ok(mut snap) = st.telemetry.lock() {
                        snap.media_playing = !snap.media_playing;
                        snap.media_override_until = Some(Instant::now() + Duration::from_millis(2800));
                    }
                }
            });
            redraw_single_widget(WidgetKind::Music);
            send_media_key(VK_MEDIA_PLAY_PAUSE as u8);
        }
        BtnAction::MediaNext => send_media_key(VK_MEDIA_NEXT_TRACK as u8),
        BtnAction::SearchGoogle => open_search_popup(false),
        BtnAction::SearchYouTube => open_search_popup(true),
        BtnAction::LaunchApp(idx) => {
            let entry = APP.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .and_then(|st| st.config.apps.get(idx).cloned())
            });
            if let Some(app) = entry {
                shell_open(&app.exe, &app.args);
            }
        }
        BtnAction::PomoToggle => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.pomo.toggle();
                }
            });
            redraw_single_widget(WidgetKind::Pomodoro);
        }
        BtnAction::PomoReset => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.pomo.reset();
                }
            });
            redraw_single_widget(WidgetKind::Pomodoro);
        }
        BtnAction::PomoSwitchMode => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.pomo.switch_mode();
                }
            });
            redraw_single_widget(WidgetKind::Pomodoro);
        }
        BtnAction::OpenGlassMode => {
            let btn = APP.with(|c| c.borrow().as_ref().map(|s| s.config.quick_left.clone()));
            if let Some(b) = btn {
                shell_open(&b.exe, &b.args);
            }
        }
        BtnAction::OpenFiles => {
            let btn = APP.with(|c| c.borrow().as_ref().map(|s| s.config.quick_right.clone()));
            if let Some(b) = btn {
                shell_open(&b.exe, &b.args);
            }
        }
        BtnAction::SwitchLayout(two_screens) => {
            apply_layout_mode(two_screens, false);
        }
    }
}

unsafe extern "system" fn widget_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,

        WM_WINDOWPOSCHANGING => {
            let wp = lparam as *mut WINDOWPOS;
            if !wp.is_null() && ((*wp).flags & SWP_NOZORDER) == 0 {
                (*wp).hwndInsertAfter = HWND_BOTTOM;
            }
            return 0;
        }

        WM_SETCURSOR => {
            let kind = APP.with(|cell| {
                let b = cell.borrow();
                b.as_ref()?.widgets.iter().find(|w| w.hwnd == hwnd).map(|w| w.kind)
            });
            if let Some(k) = kind {
                let mut pt = POINT { x: 0, y: 0 };
                let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetCursorPos(&mut pt);
                GetWindowRect(hwnd, &mut rc);
                let lx = pt.x - rc.left;
                let ly = pt.y - rc.top;
                let over_btn = widget_buttons(k).iter().any(|b| b.contains(lx, ly));
                SetCursor(LoadCursorW(std::ptr::null_mut(), if over_btn { IDC_HAND } else { IDC_ARROW }));
                return 1;
            }
        }

        WM_LBUTTONDOWN => {
            let lx = (lparam & 0xFFFF) as i16 as i32;
            let ly = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let kind = APP.with(|cell| {
                let b = cell.borrow();
                b.as_ref()?.widgets.iter().find(|w| w.hwnd == hwnd).map(|w| w.kind)
            });
            if let Some(k) = kind {
                if let Some(btn) = widget_buttons(k).into_iter().find(|b| b.contains(lx, ly)) {
                    execute_button(btn.action);
                    return 0;
                }
                let mut cur = POINT { x: 0, y: 0 };
                let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetCursorPos(&mut cur);
                GetWindowRect(hwnd, &mut rc);
                APP.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.drag = Some(DragState {
                            hwnd,
                            start_cursor: cur,
                            start_x: rc.left,
                            start_y: rc.top,
                        });
                    }
                });
                SetCapture(hwnd);
                return 0;
            }
        }

        WM_MOUSEMOVE => {
            let move_to = APP.with(|cell| {
                let mut b = cell.borrow_mut();
                let st = b.as_mut()?;
                let d = st.drag.as_ref()?;
                if d.hwnd != hwnd {
                    return None;
                }
                let mut cur = POINT { x: 0, y: 0 };
                GetCursorPos(&mut cur);
                let nx = d.start_x + (cur.x - d.start_cursor.x);
                let ny = d.start_y + (cur.y - d.start_cursor.y);
                if let Some(w) = st.widgets.iter_mut().find(|w| w.hwnd == hwnd) {
                    w.x = nx;
                    w.y = ny;
                }
                Some((nx, ny))
            });
            if let Some((nx, ny)) = move_to {
                SetWindowPos(hwnd, std::ptr::null_mut(), nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                return 0;
            }
        }

        WM_LBUTTONUP => {
            let was_dragging = APP.with(|cell| {
                let mut b = cell.borrow_mut();
                let Some(st) = b.as_mut() else { return false; };
                if st.drag.as_ref().map(|d| d.hwnd == hwnd).unwrap_or(false) {
                    st.drag = None;
                    let two = st.layout.two_screens;
                    if let Some(w) = st.widgets.iter().find(|w| w.hwnd == hwnd) {
                        let map = if two { &mut st.layout.positions_2 } else { &mut st.layout.positions_1 };
                        map.insert(w.kind.id().to_string(), (w.x, w.y));
                    }
                    save_layout(&st.layout);
                    true
                } else {
                    false
                }
            });
            if was_dragging {
                ReleaseCapture();
                return 0;
            }
        }

        WM_LBUTTONDBLCLK => {
            let is_sys = APP.with(|cell| {
                let b = cell.borrow();
                b.as_ref()
                    .and_then(|st| st.widgets.iter().find(|w| w.hwnd == hwnd))
                    .map(|w| w.kind == WidgetKind::System)
                    .unwrap_or(false)
            });
            if is_sys {
                shell_open("taskmgr.exe", "");
                return 0;
            }
        }

        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn search_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if (wparam & 0xFFFF) == 0 {
                ShowWindow(hwnd, SW_HIDE);
            }
            return 0;
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as windows_sys::Win32::Graphics::Gdi::HDC;
            SetTextColor(hdc, 0x00FF_FFFF);
            SetBkColor(hdc, 0x0026_1A16);
            let brush = APP.with(|cell| cell.borrow().as_ref().map(|s| s.search_brush).unwrap_or(0));
            return brush;
        }
        WM_CLOSE => {
            ShowWindow(hwnd, SW_HIDE);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            if wparam == TIMER_TICK {
                redraw_widgets(false);
            }
            return 0;
        }

        WM_TRAY => {
            if (lparam as u32) == WM_RBUTTONUP {
                let two = APP.with(|c| c.borrow().as_ref().map(|s| s.layout.two_screens).unwrap_or(false));
                let menu = CreatePopupMenu();
                let l_toggle = to_wide("Afficher / Masquer tous les widgets");
                let l_m1 = to_wide(if !two { "✓ Disposition 1 écran (Droite)" } else { "Disposition 1 écran (Droite)" });
                let l_m2 = to_wide(if two { "✓ Disposition 2 écrans (Gauche + Droite)" } else { "Disposition 2 écrans (Gauche + Droite)" });
                let l_reset = to_wide("Réinitialiser les positions");
                let l_quit = to_wide("Quitter GlassWidgets");
                AppendMenuW(menu, MF_STRING, MENU_TOGGLE, l_toggle.as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                AppendMenuW(menu, MF_STRING, MENU_MODE_1, l_m1.as_ptr());
                AppendMenuW(menu, MF_STRING, MENU_MODE_2, l_m2.as_ptr());
                AppendMenuW(menu, MF_STRING, MENU_RESET, l_reset.as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                AppendMenuW(menu, MF_STRING, MENU_QUIT, l_quit.as_ptr());

                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                SetForegroundWindow(hwnd);
                let cmd = TrackPopupMenu(
                    menu,
                    TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
                    pt.x,
                    pt.y,
                    0,
                    hwnd,
                    std::ptr::null(),
                ) as usize;
                DestroyMenu(menu);

                match cmd {
                    MENU_TOGGLE => {
                        let targets: Vec<(HWND, bool)> = APP.with(|cell| {
                            let mut b = cell.borrow_mut();
                            let Some(st) = b.as_mut() else { return Vec::new(); };
                            st.visible = !st.visible;
                            let v = st.visible;
                            st.widgets.iter().map(|w| (w.hwnd, v)).collect()
                        });
                        for (wh, show) in targets {
                            ShowWindow(wh, if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
                            if show {
                                SetWindowPos(wh, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                            }
                        }
                    }
                    MENU_MODE_1 => apply_layout_mode(false, false),
                    MENU_MODE_2 => apply_layout_mode(true, false),
                    MENU_RESET => apply_layout_mode(two, true),
                    MENU_QUIT => {
                        DestroyWindow(hwnd);
                    }
                    _ => {}
                }
            }
            return 0;
        }

        WM_DESTROY => {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            Shell_NotifyIconW(NIM_DELETE, &nid);

            let (whs, sp, sf, sb) = APP.with(|cell| {
                let mut b = cell.borrow_mut();
                if let Some(st) = b.take() {
                    let whs: Vec<HWND> = st.widgets.into_iter().map(|w| w.hwnd).collect();
                    (whs, st.search_popup, st.search_font, st.search_brush)
                } else {
                    (Vec::new(), std::ptr::null_mut(), 0, 0)
                }
            });
            for wh in whs {
                DestroyWindow(wh);
            }
            if !sp.is_null() {
                DestroyWindow(sp);
            }
            if sf != 0 {
                DeleteObject(sf as _);
            }
            if sb != 0 {
                DeleteObject(sb as _);
            }
            stop_telemetry();
            PostQuitMessage(0);
            return 0;
        }

        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn run_self_test() -> i32 {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS); }
    println!("=== GlassWidgets Self-Test ===");

    // 1. Verify BOTH 1-screen and 2-screen layouts: bounds & zero overlaps
    for two_screens in [false, true] {
        let rects: Vec<(WidgetKind, i32, i32, i32, i32)> = WidgetKind::ALL
            .iter()
            .map(|&k| {
                let (x, y, w, h) = k.default_rect(two_screens);
                (k, x, y, w, h)
            })
            .collect();
        for &(k, x, y, w, h) in &rects {
            let min_x = if two_screens { -1920 } else { 0 };
            assert!(x >= min_x && x + w <= 1920, "Widget {:?} X out of bounds: {}..{}", k, x, x + w);
            assert!(y >= 40 && y + h <= 1020, "Widget {:?} Y out of safe bounds: {}..{}", k, y, y + h);
            if two_screens {
                // Must not straddle the monitor boundary at X=0
                assert!(x + w <= 0 || x >= 0, "Widget {:?} straddles monitor seam at X=0", k);
            }
        }
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                let (ka, ax, ay, aw, ah) = rects[i];
                let (kb, bx, by, bw, bh) = rects[j];
                let overlap = ax < bx + bw && ax + aw > bx && ay < by + bh && ay + ah > by;
                assert!(!overlap, "Overlap in mode two_screens={} between {:?} and {:?}", two_screens, ka, kb);
            }
        }
    }
    println!("[PASS] 1-screen AND 2-screen layouts: 0 overlaps, 0 seam-straddles");

    // 2. Pomodoro state transitions
    let mut pomo = PomodoroState::new();
    assert_eq!(pomo.remaining_sec, 1500);
    pomo.toggle();
    assert!(pomo.tick());
    assert_eq!(pomo.remaining_sec, 1499);
    pomo.switch_mode();
    assert!(pomo.is_break && pomo.remaining_sec == 300);
    pomo.reset();
    assert!(!pomo.running && pomo.remaining_sec == 300);
    println!("[PASS] Pomodoro tick & mode switch verified");

    // 3. Telemetry live check
    let shared = Arc::new(Mutex::new(TelemetrySnapshot::default()));
    spawn_telemetry_workers(Arc::clone(&shared));
    for _ in 0..18 {
        std::thread::sleep(Duration::from_millis(300));
        if let Ok(s) = shared.lock() {
            if s.gpu_temp > 0 && s.weather_temp != "..." && s.local_ip != "..." {
                break;
            }
        }
    }
    let snap = shared.lock().unwrap().clone();
    stop_telemetry();

    println!(
        "[INFO] CPU={}% RAM={:.1}/{:.1}Go DiskFree={}Go Bat={}% AC={}",
        snap.cpu_pct, snap.ram_used_gb, snap.ram_total_gb, snap.disk_free_gb, snap.bat_pct, snap.on_ac
    );
    println!(
        "[INFO] GPU={} Util={}% Temp={}C VRAM={:.1}/{:.1}Go Power={}W",
        snap.gpu_name, snap.gpu_util, snap.gpu_temp, snap.vram_used_gb, snap.vram_total_gb, snap.gpu_power_w
    );
    println!(
        "[INFO] IP={} Weather={} | {} | {} Media={} - {}",
        snap.local_ip, snap.weather_temp, snap.weather_cond, snap.weather_meta, snap.media_title, snap.media_artist
    );

    assert!(snap.ram_total_gb > 4.0, "RAM total invalid");
    assert!(snap.gpu_temp > 0, "NVML GPU temp not read");
    assert!(snap.vram_total_gb > 1.0, "NVML VRAM invalid");
    assert!(snap.local_ip != "...", "Local IP not resolved");
    assert!(snap.weather_temp != "...", "Weather not fetched");
    println!("[PASS] Live NVML + Win32 + IP + Weather FR telemetry verified");

    // 4. Security guard checks (URL & launcher target validation + coord clamping)
    assert!(is_safe_https_url("https://www.google.com/search?q=rust"));
    assert!(!is_safe_https_url("javascript:alert(1)"));
    assert!(!is_safe_https_url("file:///C:/Windows/win.ini"));
    assert!(!is_safe_launch_target(r"\\evil-server\share\payload.exe"));
    assert!(!is_safe_launch_target("cmd.exe"));
    assert!(is_safe_launch_target("explorer.exe"));
    assert_eq!(clamp_coord((999_999, -999_999)), (7680, -4320));
    println!("[PASS] Security checks (HTTPS-only URLs, UNC/scheme block, coord clamp) verified");

    // 5. Render all 12 translucent glass canvases (both modes & vector media icons)
    let cfg = load_config();
    let mut sys_time: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut sys_time); }
    for &k in &WidgetKind::ALL {
        let (_, _, w, h) = k.default_rect(false);
        let c = render_widget(k, w, h, &sys_time, &snap, &pomo, false, &cfg);
        let non_zero = c.pixels.iter().filter(|&&p| (p >> 24) > 0).count();
        let opaque_text = c.pixels.iter().filter(|&&p| (p >> 24) >= 240).count();
        assert!(non_zero > 500, "Widget {:?} rendered blank", k);
        assert!(opaque_text > 20, "Widget {:?} missing opaque crisp text/elements", k);
    }
    println!("[PASS] All 12 translucent glass widgets rendered with vector icons & light typography");
    println!("=== ALL SELF-TESTS PASSED ===");
    0
}

fn main() {
    // Mitigate CWD DLL hijacking before loading any system libraries
    unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }

    if std::env::args().any(|a| a == "--self-test") {
        std::process::exit(run_self_test());
    }

    unsafe {
        // Single-instance guard on current desktop
        let tray_cls_w = to_wide(TRAY_CLASS);
        if !FindWindowW(tray_cls_w.as_ptr(), std::ptr::null()).is_null() {
            return;
        }

        let hinst = GetModuleHandleW(std::ptr::null());
        let w_cls_w = to_wide(WIDGET_CLASS);
        let s_cls_w = to_wide(SEARCH_CLASS);

        let wc_tray = WNDCLASSW {
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinst,
            lpszClassName: tray_cls_w.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc_tray);

        let wc_widget = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(widget_wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            lpszClassName: w_cls_w.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc_widget);

        let search_brush = CreateSolidBrush(0x0026_1A16);
        let wc_search = WNDCLASSW {
            lpfnWndProc: Some(search_wnd_proc),
            hInstance: hinst,
            hbrBackground: search_brush,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            lpszClassName: s_cls_w.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc_search);

        let tray_hwnd = CreateWindowExW(
            0,
            tray_cls_w.as_ptr(),
            to_wide("GlassWidgets").as_ptr(),
            0,
            0, 0, 0, 0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if tray_hwnd.is_null() {
            let _ = GetLastError();
            return;
        }

        // System tray icon
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = tray_hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
        let tip = to_wide("GlassWidgets — Clic droit : options");
        for (i, &ch) in tip.iter().take(127).enumerate() {
            nid.szTip[i] = ch;
        }
        Shell_NotifyIconW(NIM_ADD, &nid);

        // Hidden floating quick-search popup
        let search_popup = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            s_cls_w.as_ptr(),
            to_wide("Recherche (Entrée)").as_ptr(),
            WS_POPUP | WS_BORDER,
            28, 356, 330, 62,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        let search_edit = CreateWindowExW(
            0,
            to_wide("EDIT").as_ptr(),
            to_wide("").as_ptr(),
            WS_CHILD | WS_VISIBLE | (ES_AUTOHSCROLL as u32),
            12, 16, 304, 28,
            search_popup,
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        let search_font = CreateFontW(
            -16, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0,
            DEFAULT_CHARSET as u32, 0, 0, ANTIALIASED_QUALITY as u32,
            (DEFAULT_PITCH | FF_SWISS) as u32,
            to_wide("Segoe UI").as_ptr(),
        );
        SendMessageW(search_edit, WM_SETFONT, search_font as WPARAM, 1);

        // Start async telemetry
        let shared = Arc::new(Mutex::new(TelemetrySnapshot::default()));
        spawn_telemetry_workers(Arc::clone(&shared));

        // Create all 12 layered glass widget windows
        let layout = load_layout();
        let config = load_config();
        let active_saved = if layout.two_screens { &layout.positions_2 } else { &layout.positions_1 };
        let mut widgets = Vec::with_capacity(WidgetKind::ALL.len());
        for &kind in &WidgetKind::ALL {
            let (dx, dy, w, h) = kind.default_rect(layout.two_screens);
            let (x, y) = active_saved.get(kind.id()).copied().unwrap_or((dx, dy));
            let title = to_wide(&format!("GlassWidget_{}", kind.id()));
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w_cls_w.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                x, y, w, h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            if !hwnd.is_null() {
                widgets.push(WidgetWindow { kind, hwnd, x, y, w, h });
            }
        }

        let init_handles: Vec<HWND> = widgets.iter().map(|w| w.hwnd).collect();
        APP.with(|cell| {
            *cell.borrow_mut() = Some(AppState {
                widgets,
                layout,
                config,
                telemetry: shared,
                pomo: PomodoroState::new(),
                visible: true,
                drag: None,
                search_popup,
                search_edit,
                search_youtube: false,
                search_font: search_font as isize,
                search_brush: search_brush as isize,
                last_day: 0,
                tick_count: 0,
            });
        });

        // Initial full paint, then show behind apps on desktop
        redraw_widgets(true);
        for wh in init_handles {
            ShowWindow(wh, SW_SHOWNOACTIVATE);
            SetWindowPos(wh, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }

        SetTimer(tray_hwnd, TIMER_TICK, 1000, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.hwnd == search_edit && msg.message == WM_KEYDOWN {
                if msg.wParam == VK_RETURN as usize {
                    submit_search_popup();
                    continue;
                } else if msg.wParam == VK_ESCAPE as usize {
                    ShowWindow(search_popup, SW_HIDE);
                    continue;
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
