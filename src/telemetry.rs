use std::ffi::c_void;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

static MEDIA_CHILD: OnceLock<Mutex<Option<Child>>> = OnceLock::new();

pub fn stop_telemetry() {
    if let Some(m) = MEDIA_CHILD.get() {
        if let Ok(mut guard) = m.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows_sys::Win32::System::Threading::GetSystemTimes;

#[derive(Debug, Clone)]
pub struct TelemetrySnapshot {
    pub cpu_pct: u32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub ram_pct: u32,
    pub disk_free_gb: u32,
    pub disk_pct: u32,
    pub bat_pct: u32,
    pub on_ac: bool,

    pub gpu_name: String,
    pub gpu_util: u32,
    pub gpu_temp: u32,
    pub vram_used_gb: f32,
    pub vram_total_gb: f32,
    pub vram_pct: u32,
    pub gpu_power_w: u32,

    pub weather_temp: String,
    pub weather_cond: String,
    pub weather_meta: String,

    pub media_title: String,
    pub media_artist: String,
    pub media_playing: bool,
    pub media_override_until: Option<Instant>,

    pub uptime_str: String,
    pub local_ip: String,
    pub host_name: String,
}

impl Default for TelemetrySnapshot {
    fn default() -> Self {
        let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC-WIN11".to_string());
        Self {
            cpu_pct: 0,
            ram_used_gb: 0.0,
            ram_total_gb: 32.0,
            ram_pct: 0,
            disk_free_gb: 0,
            disk_pct: 0,
            bat_pct: 100,
            on_ac: true,
            gpu_name: "NVIDIA GPU".to_string(),
            gpu_util: 0,
            gpu_temp: 0,
            vram_used_gb: 0.0,
            vram_total_gb: 8.0,
            vram_pct: 0,
            gpu_power_w: 0,
            weather_temp: "...".to_string(),
            weather_cond: "Chargement météo...".to_string(),
            weather_meta: "".to_string(),
            media_title: "Aucun média".to_string(),
            media_artist: "Spotify / YouTube".to_string(),
            media_playing: false,
            media_override_until: None,
            uptime_str: "0j 00h 00m".to_string(),
            local_ip: "...".to_string(),
            host_name: host,
        }
    }
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

#[repr(C)]
struct NvmlUtil {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
struct NvmlMem {
    total: u64,
    free: u64,
    used: u64,
}

type NvmlInitFn = unsafe extern "C" fn() -> i32;
type NvmlGetHandleFn = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type NvmlGetNameFn = unsafe extern "C" fn(*mut c_void, *mut u8, u32) -> i32;
type NvmlGetUtilFn = unsafe extern "C" fn(*mut c_void, *mut NvmlUtil) -> i32;
type NvmlGetTempFn = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type NvmlGetMemFn = unsafe extern "C" fn(*mut c_void, *mut NvmlMem) -> i32;
type NvmlGetPowerFn = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;

fn sanitize_text(s: &str, max_chars: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn run_hidden_ps(script: &str) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

pub fn spawn_telemetry_workers(shared: Arc<Mutex<TelemetrySnapshot>>) {
    // 1. Fast native Win32 + NVML worker (0 external processes, 0 UI blocking!)
    let s_sys = Arc::clone(&shared);
    thread::spawn(move || unsafe {
        let mut prev_idle = 0u64;
        let mut prev_kern = 0u64;
        let mut prev_user = 0u64;
        {
            let mut fi: FILETIME = std::mem::zeroed();
            let mut fk: FILETIME = std::mem::zeroed();
            let mut fu: FILETIME = std::mem::zeroed();
            if GetSystemTimes(&mut fi, &mut fk, &mut fu) != 0 {
                prev_idle = ft_to_u64(fi);
                prev_kern = ft_to_u64(fk);
                prev_user = ft_to_u64(fu);
            }
        }

        // Load NVML once via canonical System32 path (immune to CWD DLL hijacking)
        let mut nvml_dev: *mut c_void = std::ptr::null_mut();
        let mut fn_util: Option<NvmlGetUtilFn> = None;
        let mut fn_temp: Option<NvmlGetTempFn> = None;
        let mut fn_mem: Option<NvmlGetMemFn> = None;
        let mut fn_pwr: Option<NvmlGetPowerFn> = None;
        let dll_w: Vec<u16> = "C:\\Windows\\System32\\nvml.dll\0".encode_utf16().collect();
        let h_nvml = LoadLibraryW(dll_w.as_ptr());
        if !h_nvml.is_null() {
            let p_init = GetProcAddress(h_nvml, b"nvmlInit_v2\0".as_ptr());
            let p_dev = GetProcAddress(h_nvml, b"nvmlDeviceGetHandleByIndex_v2\0".as_ptr());
            if let (Some(p_init), Some(p_dev)) = (p_init, p_dev) {
                let init: NvmlInitFn = std::mem::transmute(p_init);
                let get_h: NvmlGetHandleFn = std::mem::transmute(p_dev);
                if init() == 0 && get_h(0, &mut nvml_dev) == 0 && !nvml_dev.is_null() {
                    if let Some(p_n) = GetProcAddress(h_nvml, b"nvmlDeviceGetName\0".as_ptr()) {
                        let get_name: NvmlGetNameFn = std::mem::transmute(p_n);
                        let mut buf = [0u8; 96];
                        if get_name(nvml_dev, buf.as_mut_ptr(), buf.len() as u32) == 0 {
                            let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                            let raw = String::from_utf8_lossy(&buf[..nul]);
                            let short = raw
                                .replace("NVIDIA GeForce ", "")
                                .replace(" Laptop GPU", "");
                            let clean = sanitize_text(&short, 28);
                            if !clean.is_empty() {
                                if let Ok(mut snap) = s_sys.lock() {
                                    snap.gpu_name = clean;
                                }
                            }
                        }
                    }
                    if let Some(p_u) = GetProcAddress(h_nvml, b"nvmlDeviceGetUtilizationRates\0".as_ptr()) {
                        fn_util = Some(std::mem::transmute(p_u));
                    }
                    if let Some(p_t) = GetProcAddress(h_nvml, b"nvmlDeviceGetTemperature\0".as_ptr()) {
                        fn_temp = Some(std::mem::transmute(p_t));
                    }
                    if let Some(p_m) = GetProcAddress(h_nvml, b"nvmlDeviceGetMemoryInfo\0".as_ptr()) {
                        fn_mem = Some(std::mem::transmute(p_m));
                    }
                    if let Some(p_p) = GetProcAddress(h_nvml, b"nvmlDeviceGetPowerUsage\0".as_ptr()) {
                        fn_pwr = Some(std::mem::transmute(p_p));
                    }
                }
            }
        }

        let drive_c: Vec<u16> = "C:\\\0".encode_utf16().collect();
        let mut tick = 0u64;

        loop {
            // CPU
            let mut cpu_pct = 0u32;
            let mut fi: FILETIME = std::mem::zeroed();
            let mut fk: FILETIME = std::mem::zeroed();
            let mut fu: FILETIME = std::mem::zeroed();
            if GetSystemTimes(&mut fi, &mut fk, &mut fu) != 0 {
                let id = ft_to_u64(fi);
                let ke = ft_to_u64(fk);
                let us = ft_to_u64(fu);
                let d_id = id.saturating_sub(prev_idle);
                let d_tot = ke.saturating_sub(prev_kern) + us.saturating_sub(prev_user);
                if d_tot > 0 {
                    cpu_pct = (((d_tot.saturating_sub(d_id)) as f64 / d_tot as f64) * 100.0)
                        .round()
                        .clamp(0.0, 100.0) as u32;
                }
                prev_idle = id;
                prev_kern = ke;
                prev_user = us;
            }

            // RAM
            let mut ms: MEMORYSTATUSEX = std::mem::zeroed();
            ms.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            GlobalMemoryStatusEx(&mut ms);
            let ram_total_gb = (ms.ullTotalPhys as f64 / 1_073_741_824.0) as f32;
            let ram_used_gb = ((ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys)) as f64 / 1_073_741_824.0) as f32;
            let ram_pct = ms.dwMemoryLoad;

            // Battery
            let mut ps: SYSTEM_POWER_STATUS = std::mem::zeroed();
            GetSystemPowerStatus(&mut ps);
            let bat_pct = if ps.BatteryLifePercent <= 100 { ps.BatteryLifePercent as u32 } else { 100 };
            let on_ac = ps.ACLineStatus == 1;

            // Uptime
            let up_sec = GetTickCount64() / 1000;
            let days = up_sec / 86400;
            let hours = (up_sec % 86400) / 3600;
            let mins = (up_sec % 3600) / 60;
            let uptime_str = format!("{}j {:02}h {:02}m", days, hours, mins);

            // Disk C (every 10s)
            let mut disk_update = None;
            if tick % 5 == 0 {
                let mut free_b = 0u64;
                let mut total_b = 0u64;
                let mut total_free_b = 0u64;
                if GetDiskFreeSpaceExW(drive_c.as_ptr(), &mut free_b, &mut total_b, &mut total_free_b) != 0 && total_b > 0 {
                    let free_gb = (free_b / 1_073_741_824) as u32;
                    let used_pct = (((total_b.saturating_sub(free_b)) as f64 / total_b as f64) * 100.0).round() as u32;
                    disk_update = Some((free_gb, used_pct));
                }
            }

            // NVML GPU
            let mut gpu_vals = None;
            if !nvml_dev.is_null() {
                let mut util = 0u32;
                let mut temp = 0u32;
                let mut v_used = 0.0f32;
                let mut v_tot = 8.0f32;
                let mut v_pct = 0u32;
                let mut pwr_w = 0u32;
                if let Some(f) = fn_util {
                    let mut u = NvmlUtil { gpu: 0, memory: 0 };
                    if f(nvml_dev, &mut u) == 0 { util = u.gpu.min(100); }
                }
                if let Some(f) = fn_temp {
                    let _ = f(nvml_dev, 0, &mut temp);
                }
                if let Some(f) = fn_mem {
                    let mut m = NvmlMem { total: 0, free: 0, used: 0 };
                    if f(nvml_dev, &mut m) == 0 && m.total > 0 {
                        v_used = (m.used as f64 / 1_073_741_824.0) as f32;
                        v_tot = (m.total as f64 / 1_073_741_824.0) as f32;
                        v_pct = ((m.used as f64 / m.total as f64) * 100.0).round().clamp(0.0, 100.0) as u32;
                    }
                }
                if let Some(f) = fn_pwr {
                    let mut mw = 0u32;
                    if f(nvml_dev, &mut mw) == 0 { pwr_w = (mw + 500) / 1000; }
                }
                gpu_vals = Some((util, temp, v_used, v_tot, v_pct, pwr_w));
            }

            if let Ok(mut snap) = s_sys.lock() {
                snap.cpu_pct = cpu_pct;
                snap.ram_used_gb = ram_used_gb;
                snap.ram_total_gb = ram_total_gb;
                snap.ram_pct = ram_pct;
                snap.bat_pct = bat_pct;
                snap.on_ac = on_ac;
                snap.uptime_str = uptime_str;
                if let Some((fg, dp)) = disk_update {
                    snap.disk_free_gb = fg;
                    snap.disk_pct = dp;
                }
                if let Some((u, t, vu, vt, vp, pw)) = gpu_vals {
                    snap.gpu_util = u;
                    snap.gpu_temp = t;
                    snap.vram_used_gb = vu;
                    snap.vram_total_gb = vt;
                    snap.vram_pct = vp;
                    snap.gpu_power_w = pw;
                }
            }

            tick += 1;
            thread::sleep(Duration::from_millis(1500));
        }
    });

    // 2. Local IP + Weather worker (runs once at boot, then every 15 minutes — 0% CPU!)
    let s_net = Arc::clone(&shared);
    thread::spawn(move || {
        // Local IP via UDP connect trick (0 packets sent, instant!)
        let ip = std::net::UdpSocket::bind("0.0.0.0:0")
            .and_then(|sock| {
                sock.connect("8.8.8.8:80")?;
                Ok(sock.local_addr()?.ip().to_string())
            })
            .unwrap_or_else(|_| "Hors ligne".to_string());
        if let Ok(mut snap) = s_net.lock() {
            snap.local_ip = ip;
        }

        loop {
            if let Some(raw) = run_hidden_ps(
                "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; (Invoke-WebRequest -Uri 'https://wttr.in/?format=%t|%C|%h|%w&lang=fr' -TimeoutSec 6 -UseBasicParsing).Content.Trim()",
            ) {
                let parts: Vec<&str> = raw.split('|').collect();
                if parts.len() >= 4 {
                    let temp = sanitize_text(parts[0].trim().trim_start_matches('+'), 12);
                    let cond = sanitize_text(parts[1], 40);
                    let hum = sanitize_text(parts[2], 12);
                    let wind: String = parts[3]
                        .trim()
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '/' || *c == ' ')
                        .take(16)
                        .collect();
                    let meta = format!("Humidité {} · Vent {}", hum, wind.trim());
                    if let Ok(mut snap) = s_net.lock() {
                        snap.weather_temp = temp;
                        snap.weather_cond = cond;
                        snap.weather_meta = meta;
                    }
                }
            }
            thread::sleep(Duration::from_secs(900));
        }
    });

    // 3. Single persistent SMTC media worker (reads Spotify / YouTube / Brave live!)
    let s_med = Arc::clone(&shared);
    thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        let pid = std::process::id();
        let ps_loop = format!(r#"
$ppid = {pid}
[Console]::OutputEncoding=[System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$at = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {{ $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' }})[0]
function Aw($t,$ty){{ $m=$at.MakeGenericMethod($ty); $n=$m.Invoke($null,@($t)); $n.Wait(800)|Out-Null; if($n.IsCompleted){{$n.Result}} }}
[Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType=WindowsRuntime] | Out-Null
$mgr = Aw ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
$last = ""
while($true){{
  try {{ [void][System.Diagnostics.Process]::GetProcessById($ppid) }} catch {{ break }}
  $ti="Aucun média"; $ar="Spotify / YouTube"; $pl="0"
  try {{
    if(-not $mgr){{ $mgr = Aw ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]) }}
    if($mgr){{
      $s = $mgr.GetCurrentSession()
      if($s){{
        $p = Aw ($s.TryGetMediaPropertiesAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
        $pb = $s.GetPlaybackInfo()
        if($p){{
          $t=($p.Title -replace "[\r\n|]"," ").Trim(); $a=($p.Artist -replace "[\r\n|]"," ").Trim()
          if($t){{$ti=$t}}; if($a){{$ar=$a}}else{{$ar="Média actif"}}
        }}
        if($pb -and $pb.PlaybackStatus.ToString() -eq "Playing"){{$pl="1"}}
      }}
    }}
  }} catch {{}}
  $line = "$ti|$ar|$pl"
  if($line -ne $last){{ [Console]::Out.WriteLine($line); [Console]::Out.Flush(); $last=$line }}
  Start-Sleep -Milliseconds 1000
}}
"#);
        let Ok(mut child) = Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_loop])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let stdout_opt = child.stdout.take();
        let holder = MEDIA_CHILD.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = holder.lock() {
            *guard = Some(child);
        }
        if let Some(stdout) = stdout_opt {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                let parts: Vec<&str> = line.split('|').collect();
                if parts.len() >= 3 {
                    if let Ok(mut snap) = s_med.lock() {
                        snap.media_title = sanitize_text(parts[0], 80);
                        snap.media_artist = sanitize_text(parts[1], 64);
                        let reported_playing = parts[2] == "1";
                        let override_active = snap
                            .media_override_until
                            .map(|t| Instant::now() < t)
                            .unwrap_or(false);
                        if !override_active || reported_playing == snap.media_playing {
                            snap.media_playing = reported_playing;
                            if reported_playing == snap.media_playing {
                                snap.media_override_until = None;
                            }
                        }
                    }
                }
            }
        }
        stop_telemetry();
    });
}
