# GlassWidgets

Ultra-lightweight (~470 KB, ~35 MB RAM) native **Rust + Win32** translucent glass desktop widgets for Windows 10/11 — designed as a zero-lag, crash-free replacement for Rainmeter that sits cleanly above Wallpaper Engine and behind your open apps (`HWND_BOTTOM`).

## Features

- **12 Translucent Glass Widgets** rendered with 32-bit premultiplied per-pixel alpha (`UpdateLayeredWindow`) and crisp 100% opaque text + anti-aliased vector icons:
  - **Digital Clock** (French date, dynamic greeting from `%USERNAME%` or config)
  - **Minimalist Analog Clock** (circular glass face, smooth hands)
  - **Live Music Player** (Windows SMTC for Spotify / YouTube / browsers, vector Prev/Play/Pause/Next icons, instant optimistic play/pause toggle)
  - **Quick Search** (Google & YouTube floating input popup)
  - **App & Game Launcher** (6 customizable colored tiles)
  - **Monthly Calendar** (French calendar with highlighted current day)
  - **Interactive Pomodoro** (25 min Focus / 5 min Break, Start/Pause/Reset/Switch)
  - **Live System Monitor** (CPU %, RAM, Disk C: free space; double-click opens Task Manager)
  - **Live NVIDIA GPU Monitor** (direct `nvml.dll` — GPU name, temp °C, load %, VRAM, power W)
  - **System Uptime & Local IP**
  - **Live Weather** (`wttr.in` HTTPS, updated every 15 min)
  - **Battery & Quick Hub** (AC/battery status, 2 quick shortcuts, and 1-click **1 Écran ↔ 2 Écrans** layout toggle)
- **Drag & Drop with Auto-Save** — positions are saved separately for 1-screen and 2-screen modes in `widgets_layout.json`.
- **System Tray Menu** — right-click the tray icon to show/hide widgets, switch between 1-screen / 2-screen layouts, reset positions, or quit cleanly.
- **Hardened by Design** — see [SECURITY.md](SECURITY.md) (`SetDefaultDllDirectories`, strict URL & executable validation, zero admin rights, zero hardcoded paths).

## Build from Source

### Prerequisites
- Windows 10/11 (x64)
- [Rust](https://rustup.rs/) (`x86_64-pc-windows-gnu` or `x86_64-pc-windows-msvc`)

### Build & Run
```powershell
cargo build --release
Copy-Item -Force target\release\GlassWidgets.exe GlassWidgets.exe
.\GlassWidgets.exe
```

Or run the built-in self-test:
```powershell
Start-Process .\GlassWidgets.exe --self-test -Wait -NoNewWindow
```

## Customization

Copy `widgets_config.example.json` to `widgets_config.json` next to `GlassWidgets.exe` to customize:
- `user_name` — greeting name on the clock widget
- `apps` — up to 6 launcher buttons (`label`, `exe`, `args`, `fill` RGBA, `border` RGBA; supports `%LOCALAPPDATA%`, `%APPDATA%`, `%USERPROFILE%`)
- `quick_left` / `quick_right` — the 2 shortcut buttons in the Battery / Quick Hub widget

`widgets_config.json` and `widgets_layout.json` are gitignored so your personal shortcuts and layout stay private.

## License

MIT — see [LICENSE](LICENSE).
