use crate::config::{
    self, mic_fifo, runtime_state_path, speaker_fifo, SINK_DESC, SINK_NAME, SOURCE_DESC,
    SOURCE_NAME,
};
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::fs;
use std::os::fd::RawFd;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Default, Serialize, Deserialize)]
struct RuntimeState {
    #[serde(default)]
    modules: Vec<String>,
    #[serde(default)]
    prev_default: Option<String>,
    #[serde(default)]
    prev_sink: Option<String>,
}

fn pactl_output(args: &[&str]) -> Result<String, String> {
    let out = Command::new("pactl")
        .args(args)
        .output()
        .map_err(|e| format!("pactl: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn get_default_source() -> Option<String> {
    pactl_output(&["get-default-source"]).ok().filter(|s| !s.is_empty())
}

pub fn get_default_sink() -> Option<String> {
    pactl_output(&["get-default-sink"]).ok().filter(|s| !s.is_empty())
}

pub fn set_default_source(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    pactl_output(&["set-default-source", name]).is_ok()
}

pub fn set_default_sink(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    pactl_output(&["set-default-sink", name]).is_ok()
}

fn list_names(kind: &str) -> Vec<String> {
    let Ok(text) = pactl_output(&["list", "short", kind]) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 2 {
            names.push(parts[1].to_string());
        }
    }
    names
}

pub fn list_source_names() -> Vec<String> {
    list_names("sources")
}

pub fn list_sink_names() -> Vec<String> {
    list_names("sinks")
}

pub fn load_module(args: &[String]) -> Result<String, String> {
    let mut cmd = Command::new("pactl");
    cmd.arg("load-module");
    cmd.args(args);
    let out = cmd.output().map_err(|e| format!("pactl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "pactl load-module {} failed: {}",
            args.first().map(String::as_str).unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|s| s.trim().to_string())
        .ok_or_else(|| "pactl load-module returned no module id".to_string())
}

pub fn unload_module(id: &str) {
    if !id.is_empty() {
        let _ = Command::new("pactl")
            .args(["unload-module", id])
            .output();
    }
}

fn c_path(path: &std::path::Path) -> Option<CString> {
    CString::new(path.to_string_lossy().as_bytes()).ok()
}

fn open_fifo(path: &std::path::Path, flags: RawFd) -> Option<RawFd> {
    let c = c_path(path)?;
    let fd = unsafe { libc::open(c.as_ptr(), flags | libc::O_CLOEXEC) };
    if fd < 0 {
        config::log(format!(
            "open {} failed: {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
        None
    } else {
        Some(fd)
    }
}

fn close_fd(fd: &AtomicI32) {
    let old = fd.swap(-1, Ordering::SeqCst);
    if old >= 0 {
        unsafe { libc::close(old) };
    }
}

struct TxState {
    active: bool,
    pending: Vec<u8>,
}

pub struct VirtualAudioCore {
    tx: Mutex<TxState>,
    mic_fd: AtomicI32,
    speaker_fd: AtomicI32,
    running: AtomicBool,
}

impl VirtualAudioCore {
    fn new() -> Self {
        Self {
            tx: Mutex::new(TxState { active: false, pending: Vec::new() }),
            mic_fd: AtomicI32::new(-1),
            speaker_fd: AtomicI32::new(-1),
            running: AtomicBool::new(false),
        }
    }

    pub fn feed(&self, pcm: &[u8]) {
        if pcm.is_empty() {
            return;
        }
        let fd = self.mic_fd.load(Ordering::SeqCst);
        if fd < 0 {
            return;
        }
        let mut off = 0usize;
        while off < pcm.len() {
            let n = unsafe {
                libc::write(
                    fd,
                    pcm[off..].as_ptr() as *const libc::c_void,
                    pcm.len() - off,
                )
            };
            if n > 0 {
                off += n as usize;
            } else {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
        }
    }

    pub fn set_tx_active(&self, active: bool) {
        let mut tx = self.tx.lock().unwrap();
        tx.active = active;
        tx.pending.clear();
    }

    pub fn take_tx_pcm(&self, nbytes: usize) -> Option<Vec<u8>> {
        let mut tx = self.tx.lock().unwrap();
        if tx.pending.len() >= nbytes {
            let rest = tx.pending.split_off(nbytes);
            let chunk = std::mem::replace(&mut tx.pending, rest);
            Some(chunk)
        } else {
            None
        }
    }

    fn speaker_loop(&self, fd: RawFd) {
        let max_len = 16000 * 2 * 80 / 1000; // 80 ms max latency
        let mut buf = [0u8; 960];
        while self.running.load(Ordering::SeqCst) {
            let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let rc = unsafe { libc::poll(&mut pfd, 1, 200) };
            if rc <= 0 {
                continue;
            }
            if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                // FIFO with no writer: wait briefly instead of spinning.
                thread::sleep(Duration::from_millis(50));
                continue;
            }
            if pfd.revents & libc::POLLIN != 0 {
                let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
                if n > 0 {
                    let mut tx = self.tx.lock().unwrap();
                    if tx.active {
                        tx.pending.extend_from_slice(&buf[..n as usize]);
                        if tx.pending.len() > max_len {
                            let drop = tx.pending.len() - max_len;
                            tx.pending.drain(..drop);
                        }
                    }
                } else {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }
}

pub struct VirtualAudio {
    core: Arc<VirtualAudioCore>,
    modules: Vec<String>,
    speaker_thread: Option<JoinHandle<()>>,
}

impl VirtualAudio {
    pub fn new() -> Self {
        Self {
            core: Arc::new(VirtualAudioCore::new()),
            modules: Vec::new(),
            speaker_thread: None,
        }
    }

    pub fn core(&self) -> Arc<VirtualAudioCore> {
        self.core.clone()
    }

    fn cleanup_stale(&self) {
        let path = runtime_state_path();
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(st) = serde_json::from_str::<RuntimeState>(&text) {
                for id in st.modules.iter().rev() {
                    unload_module(id);
                }
            }
            let _ = fs::remove_file(&path);
        }
        for p in [mic_fifo(), speaker_fifo()] {
            let _ = fs::remove_file(p);
        }
    }

    fn save_runtime_state(&self, prev_source: Option<&str>, prev_sink: Option<&str>) {
        let st = RuntimeState {
            modules: self.modules.clone(),
            prev_default: prev_source.map(str::to_string),
            prev_sink: prev_sink.map(str::to_string),
        };
        if let Ok(data) = serde_json::to_string(&st) {
            let _ = fs::create_dir_all(config::runtime_dir());
            let tmp = runtime_state_path().with_extension("tmp");
            if fs::write(&tmp, data).is_ok() {
                let _ = fs::rename(&tmp, runtime_state_path());
            }
        }
    }

    fn clear_runtime_state(&self) {
        let _ = fs::remove_file(runtime_state_path());
    }

    pub fn start(&mut self) -> Result<(), String> {
        self.cleanup_stale();
        let prev_source = get_default_source();
        let prev_sink = get_default_sink();
        config::log(format!(
            "previous default source: {:?}, sink: {:?}",
            prev_source, prev_sink
        ));

        let m1 = load_module(&[
            "module-pipe-source".to_string(),
            format!("source_name={SOURCE_NAME}"),
            format!("file={}", mic_fifo().display()),
            "format=s16le".to_string(),
            "rate=16000".to_string(),
            "channels=1".to_string(),
            format!(
                "source_properties=\"device.description='{SOURCE_DESC}' node.always-process=true\""
            ),
        ])?;
        self.modules.push(m1);

        let m2 = match load_module(&[
            "module-pipe-sink".to_string(),
            format!("sink_name={SINK_NAME}"),
            format!("file={}", speaker_fifo().display()),
            "format=s16le".to_string(),
            "rate=16000".to_string(),
            "channels=1".to_string(),
            format!("sink_properties=\"device.description='{SINK_DESC}'\""),
        ]) {
            Ok(id) => id,
            Err(e) => {
                for id in self.modules.drain(..).rev() {
                    unload_module(&id);
                }
                return Err(e);
            }
        };
        self.modules.push(m2);

        let mut ready = false;
        for _ in 0..40 {
            if list_source_names().iter().any(|n| n == SOURCE_NAME)
                && list_sink_names().iter().any(|n| n == SINK_NAME)
            {
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if !ready {
            for id in self.modules.drain(..).rev() {
                unload_module(&id);
            }
            return Err("virtual audio devices did not appear".to_string());
        }

        self.save_runtime_state(prev_source.as_deref(), prev_sink.as_deref());
        if set_default_source(SOURCE_NAME) {
            config::log(format!("default source -> {SOURCE_NAME}"));
        } else {
            config::log(format!("warning: could not set default source to {SOURCE_NAME}"));
        }

        let mic_fd = open_fifo(&mic_fifo(), libc::O_WRONLY | libc::O_NONBLOCK)
            .ok_or_else(|| "could not open virtual mic FIFO".to_string())?;
        unsafe {
            // best-effort small pipe buffer to avoid stale audio backlog
            libc::fcntl(mic_fd, libc::F_SETPIPE_SZ, 4096);
        }
        let spk_fd = match open_fifo(&speaker_fifo(), libc::O_RDONLY | libc::O_NONBLOCK) {
            Some(fd) => fd,
            None => {
                unsafe { libc::close(mic_fd) };
                return Err("could not open virtual speaker FIFO".to_string());
            }
        };

        self.core.mic_fd.store(mic_fd, Ordering::SeqCst);
        self.core.speaker_fd.store(spk_fd, Ordering::SeqCst);
        self.core.running.store(true, Ordering::SeqCst);
        let core = self.core.clone();
        self.speaker_thread = Some(thread::spawn(move || core.speaker_loop(spk_fd)));
        config::log(format!(
            "virtual devices ready: source={SOURCE_NAME} sink={SINK_NAME}"
        ));
        Ok(())
    }

    pub fn stop(&mut self) {
        self.core.running.store(false, Ordering::SeqCst);
        self.core.set_tx_active(false);
        if let Some(t) = self.speaker_thread.take() {
            let _ = t.join();
        }
        close_fd(&self.core.mic_fd);
        close_fd(&self.core.speaker_fd);

        for id in self.modules.drain(..).rev() {
            unload_module(&id);
        }
        for p in [mic_fifo(), speaker_fifo()] {
            let _ = fs::remove_file(p);
        }

        // Restore defaults only if they point at our virtual devices (or if we
        // can safely fall back to a real device).
        let srcs = list_source_names();
        let ok_source = |s: &str| s != SOURCE_NAME && !s.starts_with("bluez_input.");
        let prev_src = get_default_source_from_runtime("prev_default");
        let mut source_target = None;
        if let Some(p) = prev_src {
            if srcs.iter().any(|n| n == &p) && ok_source(&p) {
                source_target = Some(p);
            }
        }
        if source_target.is_none() {
            source_target = srcs.iter().find(|n| ok_source(n)).cloned();
        }
        if let Some(t) = source_target {
            set_default_source(&t);
            config::log(format!("default source restored -> {t}"));
        }

        let sinks = list_sink_names();
        let ok_sink = |s: &str| s != SINK_NAME && !s.starts_with("bluez_output.");
        let prev_sink = get_default_sink_from_runtime("prev_sink");
        let mut sink_target = None;
        if let Some(p) = prev_sink {
            if sinks.iter().any(|n| n == &p) && ok_sink(&p) {
                sink_target = Some(p);
            }
        }
        if sink_target.is_none() {
            sink_target = sinks.iter().find(|n| ok_sink(n)).cloned();
        }
        if let Some(t) = sink_target {
            if get_default_sink().as_deref() == Some(SINK_NAME) {
                set_default_sink(&t);
                config::log(format!("default sink restored -> {t}"));
            }
        }

        self.clear_runtime_state();
    }
}

fn runtime_state_field(field: &str) -> Option<String> {
    let text = fs::read_to_string(runtime_state_path()).ok()?;
    let st: RuntimeState = serde_json::from_str(&text).ok()?;
    match field {
        "prev_default" => st.prev_default,
        "prev_sink" => st.prev_sink,
        _ => None,
    }
}

fn get_default_source_from_runtime(field: &str) -> Option<String> {
    runtime_state_field(field)
}

fn get_default_sink_from_runtime(field: &str) -> Option<String> {
    runtime_state_field(field)
}
