use chrono::{SecondsFormat, Utc};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::ffi::OsStringExt;
use std::ptr::null_mut;
use std::thread;
use std::time::Duration;
use winapi::shared::minwindef::{BOOL, LPARAM, UINT};
use winapi::shared::windef::HWND;
use winapi::um::handleapi::{CloseHandle, INVALID_HANDLE_VALUE};
use winapi::um::processthreadsapi::OpenProcess;
use winapi::um::psapi::GetModuleBaseNameW;
use winapi::um::tlhelp32::{
    CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS,
};
use winapi::um::winnt::{PROCESS_QUERY_INFORMATION, PROCESS_VM_READ};
use winapi::um::winuser::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible,
};

#[derive(Debug, Clone)]
struct Config {
    log_file: String,
    interval_seconds: u64,
    version: String,
    once: bool,
    suppress_initial: bool,
}

#[derive(Debug, Clone)]
struct ChildWindowInfo {
    class_name: String,
    text: String,
}

#[derive(Debug, Clone)]
struct Rf2WindowInfo {
    process_name: String,
    pid: u32,
    ppid: u32,
    window_title: String,
    window_class: String,
    diagnostic: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Rf2WindowIdentity {
    process_name: String,
    pid: u32,
    window_title: String,
    diagnostic: String,
}

#[derive(Debug, Serialize)]
struct GameDaemonLogLine<'a> {
    #[serde(rename = "className")]
    class_name: &'a str,

    hostname: &'a str,
    level: &'a str,
    message: String,
    service: &'a str,
    timestamp: String,
    version: &'a str,

    #[serde(rename = "eventType")]
    event_type: &'a str,

    #[serde(rename = "processName")]
    process_name: &'a str,

    pid: u32,
    ppid: u32,

    #[serde(rename = "windowTitle")]
    window_title: &'a str,

    #[serde(rename = "windowClass")]
    window_class: &'a str,

    diagnostic: &'a str,
}

fn main() {
    let config = parse_args_or_exit();

    let hostname = hostname::get()
        .unwrap_or_else(|_| OsString::from("unknown"))
        .to_string_lossy()
        .to_string();

    let mut previous: HashMap<Rf2WindowIdentity, Rf2WindowInfo> = HashMap::new();
    let mut first_scan = true;

    loop {
        let current = scan_rf2_unusual_windows();

        if !(first_scan && config.suppress_initial) {
            log_changes(
                &config.log_file,
                &hostname,
                &config.version,
                &previous,
                &current,
            );
        }

        previous = current;
        first_scan = false;

        if config.once {
            break;
        }

        thread::sleep(Duration::from_secs(config.interval_seconds));
    }
}

fn parse_args_or_exit() -> Config {
    let args: Vec<String> = env::args().collect();

    let mut log_file: Option<String> = None;
    let mut interval_seconds: u64 = 10;
    let mut version = "CUSTOM".to_string();
    let mut once = false;
    let mut suppress_initial = false;

    let mut i = 1;

    while i < args.len() {
        match args[i].as_str() {
            "--log-file" => {
                if let Some(value) = args.get(i + 1) {
                    log_file = Some(value.clone());
                    i += 2;
                } else {
                    eprintln!("Missing value for --log-file");
                    print_usage_and_exit();
                }
            }
            "--interval-seconds" => {
                if let Some(value) = args.get(i + 1) {
                    interval_seconds = value.parse::<u64>().unwrap_or_else(|_| {
                        eprintln!("Invalid value for --interval-seconds: {}", value);
                        std::process::exit(1);
                    });

                    if interval_seconds == 0 {
                        eprintln!("--interval-seconds must be greater than 0");
                        std::process::exit(1);
                    }

                    i += 2;
                } else {
                    eprintln!("Missing value for --interval-seconds");
                    print_usage_and_exit();
                }
            }
            "--version" => {
                if let Some(value) = args.get(i + 1) {
                    version = value.clone();
                    i += 2;
                } else {
                    eprintln!("Missing value for --version");
                    print_usage_and_exit();
                }
            }
            "--once" => {
                once = true;
                i += 1;
            }
            "--suppress-initial" => {
                suppress_initial = true;
                i += 1;
            }
            "--help" | "-h" => {
                print_usage_and_exit();
            }
            unknown => {
                eprintln!("Unknown argument: {}", unknown);
                print_usage_and_exit();
            }
        }
    }

    let Some(log_file) = log_file else {
        eprintln!("Missing required argument: --log-file");
        print_usage_and_exit();
    };

    Config {
        log_file,
        interval_seconds,
        version,
        once,
        suppress_initial,
    }
}

fn print_usage_and_exit() -> ! {
    eprintln!(
        r#"Usage:
  rf2-unusual-window-monitor.exe --log-file "C:\Logs\game-daemon.log" [options]

Options:
  --log-file            Path to game-daemon JSON-lines log file
  --interval-seconds    Poll interval in seconds. Default: 10
  --version             Value for the version field. Default: CUSTOM
  --once                Run one scan and exit
  --suppress-initial    Do not log windows that already exist on startup
"#
    );

    std::process::exit(1);
}

fn scan_rf2_unusual_windows() -> HashMap<Rf2WindowIdentity, Rf2WindowInfo> {
    let ppid_map = get_parent_process_id_map();
    let mut scan_context = ScanContext {
        windows: Vec::new(),
        ppid_map,
    };

    unsafe {
        EnumWindows(
            Some(enum_windows_proc),
            &mut scan_context as *mut ScanContext as LPARAM,
        );
    }

    scan_context
        .windows
        .into_iter()
        .map(|window| (window.identity(), window))
        .collect()
}

struct ScanContext {
    windows: Vec<Rf2WindowInfo>,
    ppid_map: HashMap<u32, u32>,
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let scan_context = &mut *(lparam as *mut ScanContext);

    let window_title = get_window_text(hwnd);

    if window_title.is_empty() {
        return 1;
    }

    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }

    let window_class = get_window_class(hwnd);

    // For this monitor, useful RF2 diagnostics are native Windows dialogs.
    if window_class != "#32770" {
        return 1;
    }

    let mut process_id: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut process_id);

    if process_id == 0 {
        return 1;
    }

    let process_handle = OpenProcess(
        PROCESS_QUERY_INFORMATION | PROCESS_VM_READ,
        0,
        process_id,
    );

    if process_handle.is_null() {
        return 1;
    }

    let mut process_name_buffer: [u16; 260] = [0; 260];

    GetModuleBaseNameW(
        process_handle,
        null_mut(),
        process_name_buffer.as_mut_ptr(),
        process_name_buffer.len() as UINT,
    );

    let process_name = wide_ptr_to_string(&process_name_buffer);

    CloseHandle(process_handle);

    if !is_rf2_process(&process_name) {
        return 1;
    }

    let child_windows = get_child_windows(hwnd);

    if !is_unusual_rf2_dialog(&window_title, &child_windows) {
        return 1;
    }

    let diagnostic = extract_diagnostic_text(&window_title, &child_windows)
        .unwrap_or_else(|| window_title.clone());

    let parent_process_id = scan_context
        .ppid_map
        .get(&process_id)
        .copied()
        .unwrap_or(0);

    scan_context.windows.push(Rf2WindowInfo {
        process_name,
        pid: process_id,
        ppid: parent_process_id,
        window_title,
        window_class,
        diagnostic,
    });

    1
}

impl Rf2WindowInfo {
    fn identity(&self) -> Rf2WindowIdentity {
        Rf2WindowIdentity {
            process_name: self.process_name.clone(),
            pid: self.pid,
            window_title: self.window_title.clone(),
            diagnostic: self.diagnostic.clone(),
        }
    }
}

fn log_changes(
    log_file: &str,
    hostname: &str,
    version: &str,
    previous: &HashMap<Rf2WindowIdentity, Rf2WindowInfo>,
    current: &HashMap<Rf2WindowIdentity, Rf2WindowInfo>,
) {
    let previous_keys: HashSet<Rf2WindowIdentity> = previous.keys().cloned().collect();
    let current_keys: HashSet<Rf2WindowIdentity> = current.keys().cloned().collect();

    for appeared in current_keys.difference(&previous_keys) {
        if let Some(window) = current.get(appeared) {
            append_game_daemon_log_line(
                log_file,
                hostname,
                version,
                "rf2_unusual_window_appeared",
                window,
            );
        }
    }

    for disappeared in previous_keys.difference(&current_keys) {
        if let Some(window) = previous.get(disappeared) {
            append_game_daemon_log_line(
                log_file,
                hostname,
                version,
                "rf2_unusual_window_disappeared",
                window,
            );
        }
    }
}

fn append_game_daemon_log_line(
    log_file: &str,
    hostname: &str,
    version: &str,
    event_type: &'static str,
    window: &Rf2WindowInfo,
) {
    let level = level_for_rf2_event(&window.window_title, &window.diagnostic);

    let message = match event_type {
        "rf2_unusual_window_appeared" => {
            format!(
                "rFactor2 unusual window appeared: {} - {}",
                window.window_title, window.diagnostic
            )
        }
        "rf2_unusual_window_disappeared" => {
            format!(
                "rFactor2 unusual window disappeared: {} - {}",
                window.window_title, window.diagnostic
            )
        }
        _ => {
            format!(
                "rFactor2 unusual window event: {} - {}",
                window.window_title, window.diagnostic
            )
        }
    };

    let line = GameDaemonLogLine {
        class_name: "Rf2UnusualWindowMonitor",
        hostname,
        level,
        message,
        service: "game-daemon",
        timestamp: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        version,
        event_type,
        process_name: &window.process_name,
        pid: window.pid,
        ppid: window.ppid,
        window_title: &window.window_title,
        window_class: &window.window_class,
        diagnostic: &window.diagnostic,
    };

    match serde_json::to_string(&line) {
        Ok(json) => {
            if let Err(error) = append_line(log_file, &json) {
                eprintln!("Failed to append to log file '{}': {}", log_file, error);
            }
        }
        Err(error) => {
            eprintln!("Failed to serialize log line: {}", error);
        }
    }
}

fn append_line(path: &str, line: &str) -> std::io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{}", line)?;
    Ok(())
}

fn is_rf2_process(process_name: &str) -> bool {
    let process = process_name.trim().to_lowercase();

    process.contains("rfactor2.exe") || process.contains("rfactor2 dedicated.exe")
}

fn is_unusual_rf2_dialog(title: &str, children: &[ChildWindowInfo]) -> bool {
    let combined = build_dialog_search_text(title, children);

    let positive_phrases = [
        "error",
        "failed",
        "cannot",
        "unable",
        "already running",
        "server network initialize",
        "ensure ports set",
        "ports set in multiplayer.ini",
        "ports",
    ];

    positive_phrases
        .iter()
        .any(|phrase| combined.contains(phrase))
}

fn build_dialog_search_text(title: &str, children: &[ChildWindowInfo]) -> String {
    let mut parts = vec![title.trim().to_string()];

    for child in children {
        if !child.class_name.eq_ignore_ascii_case("Static") {
            continue;
        }

        let text = child.text.trim();

        if text.is_empty() {
            continue;
        }

        parts.push(text.to_string());
    }

    parts.join(" ").to_lowercase()
}

fn extract_diagnostic_text(title: &str, children: &[ChildWindowInfo]) -> Option<String> {
    let title_lower = title.trim().to_lowercase();

    let mut static_texts: Vec<String> = children
        .iter()
        .filter(|child| child.class_name.eq_ignore_ascii_case("Static"))
        .map(|child| child.text.trim().to_string())
        .filter(|text| !text.is_empty())
        .collect();

    static_texts.dedup();

    if static_texts.is_empty() {
        return None;
    }

    // Error/dialog titles usually have the useful body as the first Static.
    if title_lower.contains("error") {
        return static_texts.first().cloned();
    }

    let preferred_phrases = [
        "already running",
        "ensure ports set",
        "ports set in multiplayer.ini",
        "server network initialize",
        "failed",
        "cannot",
        "unable",
    ];

    for text in &static_texts {
        let lower = text.to_lowercase();

        if preferred_phrases
            .iter()
            .any(|phrase| lower.contains(phrase))
        {
            return Some(text.clone());
        }
    }

    None
}

fn level_for_rf2_event(title: &str, diagnostic: &str) -> &'static str {
    let combined = format!("{} {}", title.to_lowercase(), diagnostic.to_lowercase());

    if combined.contains("error")
        || combined.contains("failed")
        || combined.contains("cannot")
        || combined.contains("unable")
        || combined.contains("already running")
        || combined.contains("ports")
        || combined.contains("server network initialize")
    {
        "warn"
    } else {
        "info"
    }
}

unsafe fn get_window_text(hwnd: HWND) -> String {
    let length = GetWindowTextLengthW(hwnd);

    if length == 0 {
        return String::new();
    }

    let mut buffer: Vec<u16> = vec![0; (length + 1) as usize];

    GetWindowTextW(hwnd, buffer.as_mut_ptr(), length + 1);

    wide_ptr_to_string(&buffer)
}

unsafe fn get_window_class(hwnd: HWND) -> String {
    let mut buffer: [u16; 256] = [0; 256];

    let length = GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);

    if length == 0 {
        return String::new();
    }

    wide_ptr_to_string(&buffer)
}

unsafe fn get_child_windows(hwnd: HWND) -> Vec<ChildWindowInfo> {
    let mut children: Vec<ChildWindowInfo> = Vec::new();

    EnumChildWindows(
        hwnd,
        Some(enum_child_windows_proc),
        &mut children as *mut Vec<ChildWindowInfo> as LPARAM,
    );

    children
}

unsafe extern "system" fn enum_child_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let children = &mut *(lparam as *mut Vec<ChildWindowInfo>);

    let class_name = get_window_class(hwnd);
    let text = get_window_text(hwnd);

    if !class_name.is_empty() || !text.is_empty() {
        children.push(ChildWindowInfo { class_name, text });
    }

    1
}

fn get_parent_process_id_map() -> HashMap<u32, u32> {
    let mut map = HashMap::new();

    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);

        if snapshot == INVALID_HANDLE_VALUE {
            return map;
        }

        let mut process_entry: PROCESSENTRY32 = std::mem::zeroed();
        process_entry.dwSize = std::mem::size_of::<PROCESSENTRY32>() as u32;

        if Process32First(snapshot, &mut process_entry) != 0 {
            loop {
                map.insert(
                    process_entry.th32ProcessID,
                    process_entry.th32ParentProcessID,
                );

                if Process32Next(snapshot, &mut process_entry) == 0 {
                    break;
                }
            }
        }

        CloseHandle(snapshot);
    }

    map
}

fn wide_ptr_to_string(buffer: &[u16]) -> String {
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());

    OsString::from_wide(&buffer[..len])
        .to_string_lossy()
        .trim()
        .to_string()
}