use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::SetProcessDPIAware;

#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(lpSystemTime: *mut SYSTEMTIME);
}

pub const APP_NAME: &str = "lcu-auto-accept";
const LOG_MAX_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
}

fn default_enabled() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            x: None,
            y: None,
        }
    }
}

pub fn cfg_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(APP_NAME)
}

pub fn cfg_path() -> PathBuf {
    cfg_dir().join("config.json")
}

pub fn log_path() -> PathBuf {
    cfg_dir().join("app.log")
}

fn local_timestamp() -> String {
    let mut st = SYSTEMTIME::default();
    unsafe {
        GetLocalTime(&mut st);
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

static LOG_LOCK: OnceLock<Mutex<bool>> = OnceLock::new();

pub fn log(msg: &str) {
    let lock = LOG_LOCK.get_or_init(|| Mutex::new(false));
    let Ok(mut dir_ready) = lock.lock() else {
        return;
    };
    let dir = cfg_dir();
    if !*dir_ready {
        let _ = fs::create_dir_all(&dir);
        *dir_ready = true;
    }
    let path = dir.join("app.log");
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > LOG_MAX_BYTES {
            let _ = fs::rename(&path, dir.join("app.log.1"));
        }
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{} {}", local_timestamp(), msg);
    }
}

pub fn load_cfg() -> Config {
    fs::read_to_string(cfg_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Config>(&s).ok())
        .unwrap_or_default()
}

pub fn save_cfg(cfg: &Config) {
    let dir = cfg_dir();
    let _ = fs::create_dir_all(&dir);
    let tmp = dir.join("config.json.tmp");
    let dst = dir.join("config.json");

    let Ok(json) = serde_json::to_string_pretty(cfg) else {
        return;
    };
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.flush()?;
        f.sync_all()?;
        drop(f);
        if let Err(e) = fs::rename(&tmp, &dst) {
            // 防御杀软瞬时文件扫描引起的短暂拒绝访问
            std::thread::sleep(std::time::Duration::from_millis(8));
            fs::rename(&tmp, &dst).or(Err(e))?;
        }
        Ok(())
    })();

    if let Err(e) = res {
        log(&format!("保存配置失败: {e}"));
        let _ = fs::remove_file(&tmp);
    }
}

pub fn init_dpi_awareness() -> &'static str {
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() {
            return "per-monitor-v2";
        }
        if SetProcessDPIAware().as_bool() {
            return "legacy";
        }
    }
    "none"
}

pub fn dpi_scale() -> f32 {
    unsafe {
        let d = GetDpiForSystem();
        if d > 0 {
            d as f32 / 96.0
        } else {
            1.0
        }
    }
}
