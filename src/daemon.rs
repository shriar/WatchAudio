use crate::audio::{VirtualAudio, VirtualAudioCore};
use crate::bluetooth;
use crate::config::{self, Config};
use crate::msbc::Msbc;
use std::ffi::c_void;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const HFP_CHANNEL: u8 = 1;
const RING_START_DELAY: f64 = 1.5;
const RING_INTERVAL: f64 = 2.0;
const RING_TIMEOUT: f64 = 90.0;
const AG_FEATURES: i64 = (1 << 0) | (1 << 1) | (1 << 5) | (1 << 6) | (1 << 7) | (1 << 9) | (1 << 10) | (1 << 11);
const HF_FEATURE_CODEC_NEGOTIATION: i64 = 1 << 7;
const SCO_CODEC_MSBC: i32 = 2;

const AF_BLUETOOTH: i32 = 31;
const BTPROTO_RFCOMM: i32 = 3;
const BTPROTO_SCO: i32 = 2;
const SOL_BLUETOOTH: i32 = 274;
const BT_VOICE: i32 = 11;
const BT_VOICE_TRANSPARENT: u16 = 3;

static SIGNAL_STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(sig: libc::c_int) {
    config::log(format!("signal {sig}, stopping"));
    SIGNAL_STOP.store(true, Ordering::SeqCst);
}

#[repr(C)]
struct SockaddrRc {
    rc_family: u16,
    rc_bdaddr: [u8; 6],
    rc_channel: u8,
}

fn mac_to_ba(addr: &str) -> Result<[u8; 6], String> {
    let parts: Vec<&str> = addr.split(':').collect();
    if parts.len() != 6 {
        return Err(format!("invalid Bluetooth address: {addr}"));
    }
    let mut b = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        let v = u8::from_str_radix(p, 16).map_err(|_| format!("invalid Bluetooth address: {addr}"))?;
        // bdaddr_t is stored little-endian (reverse of printed MAC)
        b[5 - i] = v;
    }
    Ok(b)
}

fn sockaddr_rc(addr: &str, channel: u8) -> Result<SockaddrRc, String> {
    Ok(SockaddrRc {
        rc_family: AF_BLUETOOTH as u16,
        rc_bdaddr: mac_to_ba(addr)?,
        rc_channel: channel,
    })
}

fn set_nonblocking(fd: RawFd, on: bool) -> Result<(), String> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(format!("fcntl: {}", std::io::Error::last_os_error()));
    }
    let nf = if on { flags | libc::O_NONBLOCK } else { flags & !libc::O_NONBLOCK };
    if unsafe { libc::fcntl(fd, libc::F_SETFL, nf) } < 0 {
        return Err(format!("fcntl: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

fn connect_bt(addr: &str, socktype: i32, proto: i32, channel: u8, timeout_ms: u64) -> Result<RawFd, String> {
    let fd = unsafe { libc::socket(AF_BLUETOOTH, socktype | libc::SOCK_CLOEXEC, proto) };
    if fd < 0 {
        return Err(format!("socket: {}", std::io::Error::last_os_error()));
    }
    if proto == BTPROTO_SCO {
        let val = BT_VOICE_TRANSPARENT;
        let rc = unsafe {
            libc::setsockopt(
                fd,
                SOL_BLUETOOTH,
                BT_VOICE,
                &val as *const u16 as *const c_void,
                std::mem::size_of::<u16>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            config::log(format!("setsockopt BT_VOICE failed: {}", std::io::Error::last_os_error()));
        }
    }
    let sa = sockaddr_rc(addr, channel)?;
    set_nonblocking(fd, true)?;
    let rc = unsafe {
        libc::connect(
            fd,
            &sa as *const SockaddrRc as *const libc::sockaddr,
            std::mem::size_of::<SockaddrRc>() as libc::socklen_t,
        )
    };
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINPROGRESS) {
            unsafe { libc::close(fd) };
            return Err(format!("connect: {err}"));
        }
        let mut pfd = libc::pollfd { fd, events: libc::POLLOUT, revents: 0 };
        let prc = unsafe { libc::poll(&mut pfd, 1, timeout_ms as i32) };
        if prc <= 0 {
            unsafe { libc::close(fd) };
            return Err("connect timeout".to_string());
        }
        let mut soerr: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                &mut soerr as *mut _ as *mut c_void,
                &mut len,
            );
        }
        if soerr != 0 {
            unsafe { libc::close(fd) };
            return Err(format!("connect: {}", std::io::Error::from_raw_os_error(soerr)));
        }
    }
    set_nonblocking(fd, false)?;
    Ok(fd)
}

fn set_socket_timeout(fd: RawFd, opt: i32, ms: i64) {
    let tv = libc::timeval {
        tv_sec: (ms / 1000) as libc::time_t,
        tv_usec: ((ms % 1000) * 1000) as libc::suseconds_t,
    };
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            opt,
            &tv as *const libc::timeval as *const c_void,
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        );
    }
}

fn h2_feed(buf: &mut Vec<u8>, data: &[u8]) -> Vec<[u8; 60]> {
    let mut packets = Vec::new();
    for &b in data {
        let n = buf.len();
        if n == 0 {
            if b != 0x01 {
                continue;
            }
        } else if n == 1 {
            if !((b & 0x0f) == 0x08
                && ((b >> 4) & 1) == ((b >> 5) & 1)
                && ((b >> 6) & 1) == ((b >> 7) & 1))
            {
                buf.clear();
                continue;
            }
        } else if n == 2 {
            if b != 0xAD {
                buf.clear();
                continue;
            }
        } else if n == 3 || n == 4 {
            if b != 0x00 {
                buf.clear();
                continue;
            }
        }
        buf.push(b);
        if buf.len() == 60 {
            let mut pkt = [0u8; 60];
            pkt.copy_from_slice(buf);
            packets.push(pkt);
            buf.clear();
        }
    }
    packets
}

fn h2_make_packet(frame: &[u8], seq: &mut u64) -> [u8; 60] {
    const SNTABLE: [u8; 4] = [0x08, 0x38, 0xC8, 0xF8];
    let mut pkt = [0u8; 60];
    pkt[0] = 0x01;
    pkt[1] = SNTABLE[(*seq % 4) as usize];
    *seq += 1;
    let n = frame.len().min(58);
    pkt[2..2 + n].copy_from_slice(&frame[..n]);
    pkt
}

fn rf_send(fd: RawFd, data: &[u8]) -> Result<(), String> {
    let mut off = 0usize;
    while off < data.len() {
        let n = unsafe {
            libc::send(
                fd,
                data[off..].as_ptr() as *const c_void,
                data.len() - off,
                libc::MSG_NOSIGNAL,
            )
        };
        if n > 0 {
            off += n as usize;
        } else if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("send: {err}"));
        } else {
            break;
        }
    }
    Ok(())
}

struct ScoShared {
    stop: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    fd: Arc<Mutex<Option<RawFd>>>,
}

fn sco_thread_main(
    addr: String,
    core: Arc<VirtualAudioCore>,
    shared: ScoShared,
    silence: Vec<u8>,
) {
    config::log("opening SCO audio link (mSBC 16 kHz)");
    let fd = match connect_bt(&addr, libc::SOCK_SEQPACKET, BTPROTO_SCO, 0, 8000) {
        Ok(fd) => fd,
        Err(e) => {
            config::log(format!("SCO connect failed: {e}"));
            *shared.error.lock().unwrap() = Some(e);
            return;
        }
    };
    set_socket_timeout(fd, libc::SO_RCVTIMEO, 500);
    set_socket_timeout(fd, libc::SO_SNDTIMEO, 500);
    *shared.fd.lock().unwrap() = Some(fd);
    config::log("SCO audio link established");

    let mut dec = match Msbc::new() {
        Some(m) => m,
        None => {
            config::log("could not initialize mSBC decoder");
            *shared.error.lock().unwrap() = Some("mSBC decoder init failed".to_string());
            unsafe { libc::close(fd) };
            *shared.fd.lock().unwrap() = None;
            return;
        }
    };
    let mut enc = match Msbc::new() {
        Some(m) => m,
        None => {
            config::log("could not initialize mSBC encoder");
            *shared.error.lock().unwrap() = Some("mSBC encoder init failed".to_string());
            unsafe { libc::close(fd) };
            *shared.fd.lock().unwrap() = None;
            return;
        }
    };

    core.set_tx_active(true);
    let mut last_rx = Instant::now();
    let mut frames: u64 = 0;
    let mut pcm_bytes: u64 = 0;
    let mut tx_count: u64 = 0;
    let mut tx_audio: u64 = 0;
    let mut h2buf: Vec<u8> = Vec::new();
    let mut tx_seq: u64 = 0;
    let mut rbuf = [0u8; 4096];

    while !shared.stop.load(Ordering::SeqCst) {
        let n = unsafe { libc::recv(fd, rbuf.as_mut_ptr() as *mut c_void, rbuf.len(), 0) };
        if n > 0 {
            last_rx = Instant::now();
            for pkt in h2_feed(&mut h2buf, &rbuf[..n as usize]) {
                let mut out = [0u8; 1024];
                if let Some(decoded) = dec.decode(&pkt[2..60], &mut out) {
                    core.feed(&out[..decoded]);
                    pcm_bytes += decoded as u64;
                    frames += 1;
                }
            }

            let mut frame: Option<Vec<u8>> = None;
            if let Some(down) = core.take_tx_pcm(240) {
                let mut out = [0u8; 100];
                if let Some(enc_n) = enc.encode(&down, &mut out) {
                    frame = Some(out[..enc_n].to_vec());
                    tx_audio += 1;
                }
            }
            let send_frame = frame.unwrap_or_else(|| silence.clone());
            let pkt = h2_make_packet(&send_frame, &mut tx_seq);
            let sent = unsafe {
                libc::send(fd, pkt.as_ptr() as *const c_void, pkt.len(), libc::MSG_NOSIGNAL)
            };
            if sent < 0 && !shared.stop.load(Ordering::SeqCst) {
                let err = std::io::Error::last_os_error();
                config::log(format!("SCO send error: {err}"));
                *shared.error.lock().unwrap() = Some(format!("SCO send: {err}"));
                break;
            }
            tx_count += 1;
        } else if n == 0 {
            // no data, keep waiting
        } else {
            let err = std::io::Error::last_os_error();
            let code = err.raw_os_error();
            if code == Some(libc::EAGAIN) || code == Some(libc::EWOULDBLOCK) {
                if last_rx.elapsed() > Duration::from_secs(3) {
                    config::log("SCO: no audio from watch for 3 s, ending");
                    *shared.error.lock().unwrap() = Some("SCO audio timeout".to_string());
                    break;
                }
                continue;
            }
            if code == Some(libc::EINTR) {
                continue;
            }
            if !shared.stop.load(Ordering::SeqCst) {
                config::log(format!("SCO recv error: {err}"));
                *shared.error.lock().unwrap() = Some(format!("SCO recv: {err}"));
            }
            break;
        }
    }

    core.set_tx_active(false);
    unsafe { libc::close(fd) };
    *shared.fd.lock().unwrap() = None;
    config::log(format!(
        "SCO closed (pcm={pcm_bytes} bytes, frames={frames}, tx={tx_count}, tx_audio={tx_audio})"
    ));
}

pub struct WatchMic {
    cfg: Config,
    vmic: VirtualAudio,
    rf_fd: Option<RawFd>,
    done: bool,
    exit_code: i32,
    slc: bool,
    hf_features: i64,
    bcs_sent: bool,
    bcs_due: Option<Instant>,
    bcs_done: bool,
    codec: i32,
    clip_enabled: bool,
    ringing: bool,
    call_active: bool,
    call: i32,
    callsetup: i32,
    ring_started: Option<Instant>,
    ring_due: Option<Instant>,
    last_ring: Option<Instant>,
    user_ended: bool,
    sco_stop: Arc<AtomicBool>,
    sco_error: Arc<Mutex<Option<String>>>,
    sco_fd: Arc<Mutex<Option<RawFd>>>,
    sco_thread: Option<JoinHandle<()>>,
    msbc_silence: Vec<u8>,
}

impl WatchMic {
    pub fn new(cfg: Config) -> Result<Self, String> {
        let silence = compute_silence()?;
        Ok(Self {
            cfg,
            vmic: VirtualAudio::new(),
            rf_fd: None,
            done: false,
            exit_code: 0,
            slc: false,
            hf_features: 0,
            bcs_sent: false,
            bcs_due: None,
            bcs_done: false,
            codec: SCO_CODEC_MSBC,
            clip_enabled: false,
            ringing: false,
            call_active: false,
            call: 0,
            callsetup: 0,
            ring_started: None,
            ring_due: None,
            last_ring: None,
            user_ended: false,
            sco_stop: Arc::new(AtomicBool::new(false)),
            sco_error: Arc::new(Mutex::new(None)),
            sco_fd: Arc::new(Mutex::new(None)),
            sco_thread: None,
            msbc_silence: silence,
        })
    }

    fn watch_addr(&self) -> &str {
        self.cfg.watch_addr.trim()
    }

    fn caller_name(&self) -> &str {
        let s = self.cfg.caller_name.trim();
        if s.is_empty() {
            "Linux PC"
        } else {
            s
        }
    }

    fn rf_send(&self, data: &[u8]) {
        if let Some(fd) = self.rf_fd {
            if let Err(e) = rf_send(fd, data) {
                config::log(format!("RFCOMM send error: {e}"));
            }
        }
    }

    fn reply(&self, line: &str) {
        self.rf_send(format!("\r\n{line}\r\n").as_bytes());
    }

    fn ok(&self) {
        self.rf_send(b"\r\nOK\r\n");
    }

    fn send_ciev(&self, index: i32, value: i32) {
        self.reply(&format!("+CIEV: {index},{value}"));
    }

    fn connect_rfcomm(&mut self) -> bool {
        match connect_bt(self.watch_addr(), libc::SOCK_STREAM, BTPROTO_RFCOMM, HFP_CHANNEL, 2000) {
            Ok(fd) => {
                self.rf_fd = Some(fd);
                config::log(format!("RFCOMM connected to watch (HFP channel {HFP_CHANNEL})"));
                true
            }
            Err(e) => {
                config::log(format!("RFCOMM connect: {e}"));
                false
            }
        }
    }

    fn setup_bluetooth(&mut self) -> Result<(), String> {
        if self.watch_addr().is_empty() {
            return Err("no watch selected (set watch address in WatchAudio)".to_string());
        }
        if !bluetooth::ensure_connected(self.watch_addr()) {
            return Err("watch is not connected via Bluetooth".to_string());
        }
        for attempt in 0..4 {
            config::log(format!(
                "releasing watch HFP profile from WirePlumber (attempt {})",
                attempt + 1
            ));
            let _ = bluetooth::disconnect_profile(self.watch_addr());
            thread::sleep(Duration::from_millis(400));
            if self.connect_rfcomm() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(300));
        }
        Err("could not connect to watch HFP channel".to_string())
    }

    fn begin_ring(&mut self) {
        if self.ringing || self.call_active {
            return;
        }
        config::log("ringing watch - tap Answer on the watch");
        config::set_state("ringing");
        self.ringing = true;
        self.callsetup = 1;
        self.call = 0;
        self.ring_started = Some(Instant::now());
        self.last_ring = None;
        self.ring_due = None;
        self.send_ciev(3, 1);
    }

    fn answer_call(&mut self) {
        if self.call_active {
            return;
        }
        config::log("watch answered - call active, streaming microphone");
        config::set_state("active");
        self.ringing = false;
        self.call_active = true;
        self.callsetup = 0;
        self.call = 1;
        self.send_ciev(2, 1);
        self.send_ciev(3, 0);
        self.start_sco();
    }

    fn end_call_from_watch(&mut self, ringing: bool) {
        config::set_state("off");
        self.user_ended = true;
        self.ringing = false;
        self.call_active = false;
        self.call = 0;
        self.callsetup = 0;
        if ringing {
            self.send_ciev(3, 0);
            config::log("call declined on watch");
        } else {
            self.send_ciev(2, 0);
            config::log("call ended on watch");
        }
        self.done = true;
    }

    fn start_sco(&mut self) {
        let addr = self.watch_addr().to_string();
        let core = self.vmic.core();
        self.sco_stop.store(false, Ordering::SeqCst);
        *self.sco_error.lock().unwrap() = None;
        let shared = ScoShared {
            stop: self.sco_stop.clone(),
            error: self.sco_error.clone(),
            fd: self.sco_fd.clone(),
        };
        let silence = self.msbc_silence.clone();
        self.sco_thread = Some(thread::spawn(move || sco_thread_main(addr, core, shared, silence)));
    }

    fn stop_sco(&mut self) {
        self.sco_stop.store(true, Ordering::SeqCst);
        if let Some(fd) = self.sco_fd.lock().unwrap().as_ref().copied() {
            unsafe {
                libc::shutdown(fd, libc::SHUT_RDWR);
            }
        }
        if let Some(t) = self.sco_thread.take() {
            let _ = t.join();
        }
    }

    fn handle_at(&mut self, raw: &[u8]) {
        let line = String::from_utf8_lossy(raw);
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        config::log(format!("AT << {line}"));
        let up = line.to_uppercase();
        if up.starts_with("AT+BRSF=") {
            self.hf_features = line
                .split_once('=')
                .and_then(|(_, v)| v.trim().parse::<i64>().ok())
                .unwrap_or(0);
            self.reply(&format!("+BRSF: {AG_FEATURES}"));
            self.ok();
        } else if up.starts_with("AT+BAC=") {
            self.ok();
        } else if up.starts_with("AT+BCS=") {
            let codec = line
                .split_once('=')
                .and_then(|(_, v)| v.trim().parse::<i32>().ok())
                .unwrap_or(0);
            self.ok();
            if !self.call_active {
                if codec != SCO_CODEC_MSBC {
                    config::log(format!("watch selected codec {codec}, only mSBC is supported"));
                    self.exit_code = 1;
                    self.done = true;
                    return;
                }
                self.codec = codec;
                self.bcs_done = true;
                self.ring_due = Some(Instant::now() + Duration::from_secs_f64(RING_START_DELAY));
                config::log("codec: mSBC (16 kHz)");
            }
        } else if up.starts_with("AT+BCC") {
            self.ok();
            if !self.call_active {
                self.reply(&format!("+BCS: {SCO_CODEC_MSBC}"));
            }
        } else if up.starts_with("AT+CIND=?") {
            self.reply(
                "+CIND: (\"service\",(0-1)),(\"call\",(0-1)),(\"callsetup\",(0-3)),(\"callheld\",(0-2)),(\"signal\",(0-5)),(\"roam\",(0-1)),(\"battchg\",(0-5))",
            );
            self.ok();
        } else if up.starts_with("AT+CIND?") {
            self.reply(&format!("+CIND: 1,{},{},0,5,0,5", self.call, self.callsetup));
            self.ok();
        } else if up.starts_with("AT+CMER") {
            self.ok();
            self.slc = true;
            self.bcs_due = Some(Instant::now() + Duration::from_millis(300));
        } else if up.starts_with("AT+CHLD=?") {
            self.reply("+CHLD: (0,1,2,3)");
            self.ok();
        } else if up.starts_with("AT+CHLD=") {
            self.ok();
            if self.ringing || self.call_active {
                self.end_call_from_watch(self.ringing);
            }
        } else if up.starts_with("AT+CLIP=") {
            self.clip_enabled = line
                .split_once('=')
                .map(|(_, v)| v.trim() != "0")
                .unwrap_or(false);
            self.ok();
        } else if up.starts_with("AT+CCWA=")
            || up.starts_with("AT+CMEE=")
            || up.starts_with("AT+NREC=")
            || up.starts_with("AT+VGS=")
            || up.starts_with("AT+VGM=")
        {
            self.ok();
        } else if up.starts_with("AT+CLCC") {
            if self.call_active {
                self.reply(&format!(
                    "+CLCC: 1,1,0,0,0,\"{}\",129",
                    self.caller_name()
                ));
            } else if self.ringing {
                self.reply(&format!(
                    "+CLCC: 1,1,4,0,0,\"{}\",129",
                    self.caller_name()
                ));
            }
            self.ok();
        } else if up.starts_with("AT+COPS?") {
            self.reply("+COPS: 0,0,\"WatchAudio\"");
            self.ok();
        } else if up.starts_with("AT+COPS=") || up.starts_with("AT+CNUM") {
            self.ok();
        } else if up.starts_with("AT+BIND=?") {
            self.reply("+BIND: (2)");
            self.ok();
        } else if up.starts_with("AT+BIND?") {
            self.reply("+BIND: 1,0");
            self.reply("+BIND: 2,1");
            self.ok();
        } else if up.starts_with("AT+BIND=")
            || up.starts_with("AT+BIEV=")
            || up.starts_with("AT+CMUT=")
        {
            self.ok();
        } else if up.starts_with("ATA") {
            self.ok();
            if self.ringing {
                self.answer_call();
            }
        } else if up.starts_with("AT+CHUP") || up == "ATH" {
            self.ok();
            if self.ringing || self.call_active {
                self.end_call_from_watch(self.ringing);
            }
        } else if up.starts_with("ATD") {
            self.ok();
            config::log(format!("ignoring outgoing call from watch: {line}"));
        } else if up.starts_with("AT") {
            self.ok();
        } else {
            config::log(format!("non-AT line ignored: {line}"));
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if let Some(err) = self.sco_error.lock().unwrap().clone() {
            config::log(format!("SCO failed: {err}"));
            self.exit_code = 1;
            self.done = true;
            return;
        }
        if self.slc && !self.bcs_sent {
            if let Some(due) = self.bcs_due {
                if now >= due {
                    self.bcs_sent = true;
                    if self.hf_features & HF_FEATURE_CODEC_NEGOTIATION != 0 {
                        config::log(format!("selecting mSBC codec (+BCS: {SCO_CODEC_MSBC})"));
                        self.reply(&format!("+BCS: {SCO_CODEC_MSBC}"));
                    } else {
                        config::log("watch does not support codec negotiation; aborting");
                        self.exit_code = 1;
                        self.done = true;
                        return;
                    }
                }
            }
        }
        if self.bcs_done && !self.ringing && !self.call_active {
            if let Some(due) = self.ring_due {
                if now >= due {
                    self.ring_due = None;
                    self.begin_ring();
                }
            }
        }
        if self.ringing {
            if let Some(started) = self.ring_started {
                if started.elapsed().as_secs_f64() > RING_TIMEOUT {
                    config::log(format!("no answer on watch after {} s, cancelling", RING_TIMEOUT as i64));
                    self.send_ciev(3, 0);
                    self.ringing = false;
                    self.exit_code = 1;
                    self.done = true;
                    return;
                }
            }
            if self.last_ring.map(|t| now.duration_since(t).as_secs_f64() >= RING_INTERVAL).unwrap_or(true) {
                self.last_ring = Some(now);
                self.reply("RING");
                if self.clip_enabled {
                    self.reply(&format!("+CLIP: \"{}\",129", self.caller_name()));
                }
            }
        }
    }

    fn loop_forever(&mut self) {
        let mut buf: Vec<u8> = Vec::new();
        while !self.done && !SIGNAL_STOP.load(Ordering::SeqCst) {
            let Some(fd) = self.rf_fd else { break };
            let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let rc = unsafe { libc::poll(&mut pfd, 1, 100) };
            if rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
                let mut tmp = [0u8; 1024];
                let n = unsafe {
                    libc::recv(fd, tmp.as_mut_ptr() as *mut c_void, tmp.len(), libc::MSG_DONTWAIT)
                };
                if n > 0 {
                    buf.extend_from_slice(&tmp[..n as usize]);
                    loop {
                        let pos = buf.iter().position(|&b| b == b'\r' || b == b'\n');
                        let Some(idx) = pos else { break };
                        let line: Vec<u8> = buf.drain(..=idx).collect();
                        let line = &line[..line.len().saturating_sub(1)];
                        if !line.is_empty() {
                            self.handle_at(line);
                        }
                        if self.done || SIGNAL_STOP.load(Ordering::SeqCst) {
                            break;
                        }
                    }
                } else if n == 0 {
                    config::log("RFCOMM closed by watch");
                    self.exit_code = 1;
                    break;
                } else {
                    let err = std::io::Error::last_os_error();
                    let code = err.raw_os_error();
                    if code != Some(libc::EAGAIN) && code != Some(libc::EWOULDBLOCK) && code != Some(libc::EINTR) {
                        config::log(format!("RFCOMM recv error: {err}"));
                        self.exit_code = 1;
                        break;
                    }
                }
            }
            if !self.done && !SIGNAL_STOP.load(Ordering::SeqCst) {
                self.tick();
            }
        }
    }

    fn cleanup(&mut self) {
        config::set_state("off");
        config::log("cleaning up");
        if self.rf_fd.is_some() {
            if self.call_active {
                self.send_ciev(2, 0);
                self.call_active = false;
            } else if self.ringing {
                self.send_ciev(3, 0);
                self.ringing = false;
            }
            thread::sleep(Duration::from_millis(50));
        }
        self.stop_sco();
        if let Some(fd) = self.rf_fd.take() {
            unsafe { libc::close(fd) };
        }
        if !self.watch_addr().is_empty() {
            config::log("returning watch HFP profile to WirePlumber");
            let _ = bluetooth::connect_profile(self.watch_addr());
            thread::sleep(Duration::from_millis(500));
        }
        self.vmic.stop();
        config::log("watchaudio stopped");
    }

    pub fn run(mut self) -> i32 {
        SIGNAL_STOP.store(false, Ordering::SeqCst);
        unsafe {
            libc::signal(libc::SIGTERM, on_signal as *const () as usize);
            libc::signal(libc::SIGINT, on_signal as *const () as usize);
        }
        config::set_state("off");
        let result = (|| -> Result<(), String> {
            self.vmic.start()?;
            self.setup_bluetooth()?;
            config::log("HFP link ready; starting service level connection");
            self.loop_forever();
            Ok(())
        })();
        if let Err(e) = result {
            config::log(format!("fatal: {e}"));
            self.exit_code = 1;
        }
        self.cleanup();
        self.exit_code
    }
}

fn compute_silence() -> Result<Vec<u8>, String> {
    let mut enc = Msbc::new().ok_or_else(|| "cannot initialize mSBC encoder".to_string())?;
    let zeros = [0u8; 240];
    let mut out = [0u8; 100];
    match enc.encode(&zeros, &mut out) {
        Some(n) => Ok(out[..n].to_vec()),
        None => Err("mSBC silence encode failed".to_string()),
    }
}

pub fn run_daemon() -> i32 {
    let cfg = Config::load_or_init();
    if cfg.watch_addr.trim().is_empty() {
        config::log("fatal: no watch Bluetooth address configured");
        return 1;
    }
    match WatchMic::new(cfg) {
        Ok(wm) => wm.run(),
        Err(e) => {
            config::log(format!("fatal: {e}"));
            1
        }
    }
}

