mod audio;
mod bluetooth;
mod config;
mod daemon;
mod gui;
mod msbc;

use config::{Config, APP_NAME};
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::exit;
use std::thread;
use std::time::Duration;

const OMARCHY_MANIFEST: &str = include_str!("../data/omarchy/shriar.watchaudio/manifest.json");
const OMARCHY_QML: &str = include_str!("../data/omarchy/shriar.watchaudio/BarWidget.qml");
const OMARCHY_EN: &str = include_str!("../data/omarchy/shriar.watchaudio/i18n/en.json");

fn usage() {
    println!(
        "{APP_NAME} {} — watch microphone & speaker bridge for Linux\n\
         \n\
         Usage:\n\
           watchaudio              open the small control window\n\
           watchaudio gui          open the small control window\n\
           watchaudio on|off       start/stop the watch link\n\
           watchaudio toggle       toggle the watch link\n\
           watchaudio status       show state\n\
           watchaudio daemon       run the HFP daemon (used by systemd)\n\
           watchaudio setup-omarchy  install/refresh the Omarchy bar icon\n",
        env!("CARGO_PKG_VERSION")
    );
}

fn cmd_on() -> i32 {
    if config::service_active() {
        println!("WatchAudio is already on");
        return 0;
    }
    if let Err(e) = config::systemctl(&["start", "watchaudio.service"]) {
        eprintln!("WatchAudio failed to start: {e}");
        return 1;
    }
    thread::sleep(Duration::from_millis(400));
    if config::service_active() {
        println!("WatchAudio on");
        0
    } else {
        eprintln!("WatchAudio failed to start — check: journalctl --user -u watchaudio.service");
        1
    }
}

fn cmd_off() -> i32 {
    if !config::service_active() {
        println!("WatchAudio is already off");
        return 0;
    }
    if let Err(e) = config::systemctl(&["stop", "watchaudio.service"]) {
        eprintln!("WatchAudio failed to stop: {e}");
        return 1;
    }
    println!("WatchAudio off");
    0
}

fn cmd_toggle() -> i32 {
    if config::service_active() {
        cmd_off()
    } else {
        cmd_on()
    }
}

fn cmd_status() -> i32 {
    let cfg = Config::load_or_init();
    let active = config::service_active();
    println!("service: {}", if active { "active" } else { "inactive" });
    println!("state: {}", config::read_state());
    println!("watch: {}", if cfg.watch_addr.is_empty() { "(not selected)" } else { &cfg.watch_addr });
    println!("caller: {}", cfg.caller_name);
    0
}

fn omarchy_dir() -> PathBuf {
    if let Some(x) = env::var_os("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("omarchy");
        }
    }
    config::home_dir().join(".config").join("omarchy")
}

fn setup_omarchy() -> i32 {
    let omarchy = omarchy_dir();
    if !omarchy.exists() {
        println!("Omarchy config directory not found; skipping bar plugin.");
        return 0;
    }
    let plugin = omarchy.join("plugins").join("shriar.watchaudio");
    let i18n = plugin.join("i18n");
    if let Err(e) = fs::create_dir_all(&i18n) {
        eprintln!("failed to create plugin directory: {e}");
        return 1;
    }
    for (path, content) in [
        (plugin.join("manifest.json"), OMARCHY_MANIFEST),
        (plugin.join("BarWidget.qml"), OMARCHY_QML),
        (i18n.join("en.json"), OMARCHY_EN),
    ] {
        if let Err(e) = fs::write(&path, content) {
            eprintln!("failed to write {}: {e}", path.display());
            return 1;
        }
    }

    let shell_path = omarchy.join("shell.json");
    if shell_path.exists() {
        match fs::read_to_string(&shell_path)
            .map_err(|e| e.to_string())
            .and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()))
        {
            Ok(mut root) => {
                let new_item = json!({ "id": "shriar.watchaudio" });
                let mut inserted = false;
                if let Some(layout) = root
                    .get_mut("bar")
                    .and_then(|b| b.get_mut("layout"))
                    .and_then(|l| l.as_object_mut())
                {
                    for (section, arr) in layout.iter_mut() {
                        if let Some(list) = arr.as_array_mut() {
                            list.retain(|item| {
                                let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                id != "shriar.watch-mic"
                                    && id != "shriar.watch-mic-pinned"
                                    && id != "shriar.watchaudio"
                            });
                            if section == "right" && !inserted {
                                // place next to Bluetooth if present, otherwise before Audio / at end
                                let mut pos = list.len();
                                if let Some(i) = list.iter().position(|item| {
                                    item.get("id").and_then(|v| v.as_str()) == Some("omarchy.audio")
                                }) {
                                    pos = i;
                                }
                                if let Some(i) = list.iter().position(|item| {
                                    item.get("id").and_then(|v| v.as_str()) == Some("omarchy.bluetooth")
                                }) {
                                    pos = i + 1;
                                }
                                list.insert(pos.min(list.len()), new_item.clone());
                                inserted = true;
                            }
                        }
                    }
                }
                if !inserted {
                    if !root.is_object() {
                        root = json!({});
                    }
                    if !root.get("bar").map(|v| v.is_object()).unwrap_or(false) {
                        root["bar"] = json!({});
                    }
                    if !root["bar"].get("layout").map(|v| v.is_object()).unwrap_or(false) {
                        root["bar"]["layout"] = json!({});
                    }
                    if !root["bar"]["layout"]
                        .get("right")
                        .map(|v| v.is_array())
                        .unwrap_or(false)
                    {
                        root["bar"]["layout"]["right"] = json!([]);
                    }
                    if let Some(list) = root["bar"]["layout"]["right"].as_array_mut() {
                        list.push(new_item);
                    }
                }
                if let Ok(text) = serde_json::to_string_pretty(&root) {
                    let tmp = shell_path.with_extension("json.tmp");
                    if fs::write(&tmp, format!("{text}\n")).is_ok() {
                        let _ = fs::rename(&tmp, &shell_path);
                    }
                }
                println!("Omarchy bar icon installed: shriar.watchaudio");
            }
            Err(e) => {
                eprintln!("failed to update shell.json: {e}");
                return 1;
            }
        }
    }
    0
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "gui" {
        if let Err(e) = gui::run() {
            eprintln!("WatchAudio GUI error: {e}");
            exit(1);
        }
        return;
    }
    let code = match args[0].as_str() {
        "daemon" => daemon::run_daemon(),
        "on" | "start" => cmd_on(),
        "off" | "stop" => cmd_off(),
        "toggle" => cmd_toggle(),
        "status" => cmd_status(),
        "setup-omarchy" => setup_omarchy(),
        "version" | "--version" | "-V" => {
            println!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"));
            0
        }
        "help" | "--help" | "-h" => {
            usage();
            0
        }
        "set-caller" => {
            // helper for scripts: watchaudio set-caller "Name"
            let mut cfg = Config::load_or_init();
            cfg.caller_name = args[1..].join(" ").trim().to_string();
            if cfg.caller_name.is_empty() {
                cfg.caller_name = config::hostname();
            }
            match cfg.save() {
                Ok(()) => {
                    println!("caller name set to: {}", cfg.caller_name);
                    0
                }
                Err(e) => {
                    eprintln!("failed to save config: {e}");
                    1
                }
            }
        }
        other => {
            eprintln!("Unknown command: {other}\n");
            usage();
            1
        }
    };
    exit(code);
}
