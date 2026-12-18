/// Trims `WebKitGTK` features the editor never exercises.
///
/// Wry enables `WebGL`, `WebAudio`, and the page cache by default and
/// `WebKit` defaults to the web-browser cache model; Palim renders
/// one local document, so all of that is resident memory with no
/// user. Hardware acceleration stays on demand unless
/// `PALIM_HW_ACCEL=never` (or `always`) overrides it, and
/// `PALIM_MEM_LIMIT_MB` caps the web/network process memory
/// pressure limit when set.
#[cfg(target_os = "linux")]
pub fn trim_webview(app: &tauri::App) {
    use tauri::Manager as _;
    use webkit2gtk::{
        CacheModel, HardwareAccelerationPolicy, MemoryPressureSettings, SettingsExt as _,
        WebContextExt as _, WebViewExt as _, WebsiteDataManager,
    };

    if std::env::var("PALIM_TRIM").as_deref() == Ok("off") {
        return;
    }

    if let Ok(limit) = std::env::var("PALIM_MEM_LIMIT_MB") {
        if let Ok(limit) = limit.parse::<u32>() {
            let mut pressure = MemoryPressureSettings::new();
            pressure.set_memory_limit(limit);
            pressure.set_poll_interval(5.0);
            WebsiteDataManager::set_memory_pressure_settings(&mut pressure);
        }
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let mode = std::env::var("PALIM_TRIM").unwrap_or_default();
    let _ = window.with_webview(move |platform| {
        let view = platform.inner();
        if mode != "settings" {
            if let Some(context) = view.context() {
                context.set_cache_model(CacheModel::DocumentViewer);
            }
        }
        if mode == "cache" {
            return;
        }
        let Some(settings) = view.settings() else {
            return;
        };
        settings.set_enable_webgl(false);
        settings.set_enable_webaudio(false);
        settings.set_enable_media(false);
        settings.set_enable_media_stream(false);
        settings.set_enable_mediasource(false);
        settings.set_enable_encrypted_media(false);
        settings.set_enable_media_capabilities(false);
        settings.set_enable_webrtc(false);
        settings.set_enable_mock_capture_devices(false);
        settings.set_enable_page_cache(false);
        settings.set_enable_offline_web_application_cache(false);
        settings.set_enable_html5_database(false);
        settings.set_enable_dns_prefetching(false);
        settings.set_enable_fullscreen(false);
        settings.set_enable_back_forward_navigation_gestures(false);
        settings.set_enable_spatial_navigation(false);
        settings.set_enable_site_specific_quirks(false);
        settings.set_enable_hyperlink_auditing(false);
        settings.set_javascript_can_open_windows_automatically(false);
        match std::env::var("PALIM_HW_ACCEL").as_deref() {
            Ok("never") => {
                settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
            }
            Ok("always") => {
                settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Always);
            }
            _ => {}
        }
    });
}

#[cfg(not(target_os = "linux"))]
#[allow(clippy::missing_const_for_fn)]
pub fn trim_webview(_app: &tauri::App) {}

/// Parent pid from a `/proc/<pid>/stat` line, whose comm field
/// may itself contain spaces and parentheses.
#[cfg(target_os = "linux")]
pub fn stat_parent_pid(stat: &str) -> Option<u32> {
    let after_comm = stat.rsplit_once(')')?.1;
    after_comm.split_whitespace().nth(1)?.parse().ok()
}

/// Evicts `WebKit`'s network process once the frontend has loaded.
///
/// `WebKitGTK` has no API to disable that process: it spawns with
/// the web context and costs roughly 22 MiB PSS idle, managing
/// network loads, caches, and storage. Palim's frontend does none
/// of that -- the CSP limits it to its own custom protocol, IPC
/// and grammar assets ride that protocol, settings live in files
/// owned by Rust, and any future networking (LSP, database,
/// plugin registry) belongs to the Rust backend, not the
/// webview. Verified on `WebKitGTK` 2.52: after eviction the UI,
/// Tauri IPC, journaled edits, and lazy tree-sitter grammar
/// fetches all keep working and the process does not respawn;
/// `WebKit` would only relaunch it for a real network or storage
/// load, which the frontend never makes. The delay lets startup
/// storage reads (legacy key-binding migration) settle first.
/// `PALIM_KEEP_NETWORK_PROCESS=1` opts out, as does
/// `PALIM_TRIM=off`.
#[cfg(target_os = "linux")]
pub fn evict_network_process() {
    use std::sync::atomic::{AtomicBool, Ordering};

    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::SeqCst)
        || std::env::var_os("PALIM_KEEP_NETWORK_PROCESS").is_some()
        || std::env::var("PALIM_TRIM").as_deref() == Ok("off")
    {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let own_pid = std::process::id();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return;
        };
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            if stat_parent_pid(&stat) != Some(own_pid) {
                continue;
            }
            let cmdline =
                std::fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            if !cmdline.contains("WebKitNetworkProcess") {
                continue;
            }
            if let Ok(pid) = i32::try_from(pid) {
                // SAFETY: pid is a direct child verified above to
                // be the WebKit network process; SIGTERM is the
                // ordinary termination request WebKit itself
                // handles by relaunching on demand.
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
    });
}

#[cfg(not(target_os = "linux"))]
#[allow(clippy::missing_const_for_fn)]
pub fn evict_network_process() {}
