use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub const HFP_PROFILE_UUID: &str = "0000111e-0000-1000-8000-00805f9b34fb";
pub const SOURCE_NAME: &str = "watch_mic";
pub const SINK_NAME: &str = "watch_speaker";
pub const SOURCE_DESC: &str = "Watch Mic";
pub const SINK_DESC: &str = "Watch Speaker";
pub const APP_NAME: &str = "WatchAudio";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub watch_addr: String,
    #[serde(default)]
    pub caller_name: String,
}

pub fn home_dir() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn config_dir() -> PathBuf {
    if let Some(x) = env::var_os("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("watchaudio");
        }
    }
    home_dir().join(".config").join("watchaudio")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn state_dir() -> PathBuf {
    if let Some(x) = env::var_os("XDG_STATE_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("watchaudio");
        }
    }
    home_dir().join(".local").join("state").join("watchaudio")
}

pub fn state_path() -> PathBuf {
    state_dir().join("state.json")
}

pub fn speaker_prev_path() -> PathBuf {
    state_dir().join("speaker_prev")
}

pub fn runtime_dir() -> PathBuf {
    if let Some(x) = env::var_os("XDG_RUNTIME_DIR") {
        if !x.is_empty() {
            return PathBuf::from(x);
        }
    }
    PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() }))
}

pub fn runtime_state_path() -> PathBuf {
    runtime_dir().join("watchaudio-runtime.json")
}

pub fn mic_fifo() -> PathBuf {
    runtime_dir().join("watchaudio-mic.fifo")
}

pub fn speaker_fifo() -> PathBuf {
    runtime_dir().join("watchaudio-speaker.fifo")
}

pub fn hostname() -> String {
    let mut buf = [0u8; 256];
    unsafe {
        if libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            if let Ok(s) = std::str::from_utf8(&buf[..end]) {
                let s = s.trim();
                if !s.is_empty() {
                    return s.to_string();
                }
            }
        }
    }
    if let Ok(s) = env::var("HOSTNAME") {
        if !s.trim().is_empty() {
            return s.trim().to_string();
        }
    }
    fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Linux PC".to_string())
}

pub fn log(msg: impl AsRef<str>) {
    use std::io::Write;
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&now, &mut tm) };
    let _ = writeln!(
        std::io::stderr(),
        "{:02}:{:02}:{:02} {}",
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        msg.as_ref()
    );
}

impl Default for Config {
    fn default() -> Self {
        Self {
            watch_addr: env::var("WATCHAUDIO_ADDR").unwrap_or_default(),
            caller_name: env::var("WATCHAUDIO_CALLER")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(hostname),
        }
    }
}

impl Config {
    pub fn load() -> Option<Self> {
        let text = fs::read_to_string(config_path()).ok()?;
        let mut cfg: Config = serde_json::from_str(&text).ok()?;
        if cfg.caller_name.trim().is_empty() {
            cfg.caller_name = hostname();
        }
        Some(cfg)
    }

    pub fn load_or_init() -> Self {
        let existed = config_path().exists();
        let mut cfg = Self::load().unwrap_or_default();
        if cfg.watch_addr.trim().is_empty() {
            if let Some(addr) = crate::bluetooth::first_hfp_addr() {
                cfg.watch_addr = addr;
            }
        }
        if !existed || cfg.watch_addr.trim().is_empty() {
            let _ = cfg.save();
        }
        cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = config_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("create config dir: {e}"))?;
        let data = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = dir.join("config.json.tmp");
        fs::write(&tmp, data).map_err(|e| format!("write config: {e}"))?;
        fs::rename(&tmp, config_path()).map_err(|e| format!("save config: {e}"))?;
        Ok(())
    }
}

pub fn set_state(state: &str) {
    let dir = state_dir();
    let _ = fs::create_dir_all(&dir);
    let tmp = dir.join("state.json.tmp");
    let data = serde_json::json!({ "state": state }).to_string();
    if fs::write(&tmp, data).is_ok() {
        let _ = fs::rename(&tmp, state_path());
    }
}

pub fn read_state() -> String {
    fs::read_to_string(state_path())
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("state").and_then(|s| s.as_str()).map(str::to_string))
        .unwrap_or_else(|| "off".to_string())
}

pub fn service_active() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", "watchaudio.service"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn systemctl(args: &[&str]) -> Result<(), String> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|e| format!("systemctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("systemctl {:?} failed", args)
        } else {
            err
        })
    }
}
