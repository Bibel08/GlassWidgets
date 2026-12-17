# Security Policy

## Security Hardening Built Into GlassWidgets

- **No administrator privileges required** — runs purely in user space.
- **Anti-DLL hijacking** — calls `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` at startup and loads `nvml.dll` exclusively via its canonical `C:\Windows\System32\nvml.dll` path.
- **Strict launcher & URL validation** — web search only opens `https://` URLs with strict percent-encoding; local app shortcuts reject UNC network paths (`\\server\...`), arbitrary URI schemes, and control characters, and require existing local executables or explicitly allowlisted Windows tools (`explorer.exe`, `taskmgr.exe`, `wt.exe`, `notepad.exe`, `ms-settings:`).
- **Sanitized external inputs** — weather (`wttr.in` over HTTPS) and SMTC media strings are stripped of control characters and length-capped before rendering; saved widget coordinates are clamped to safe bounds.
- **No telemetry / no tracking** — zero analytics, zero credentials stored, and no personal files (`widgets_config.json`, `widgets_layout.json`) are committed to the repository.

## Reporting a Vulnerability

If you discover a security issue, please open a GitHub Security Advisory or issue on this repository with reproduction details.
