#![allow(deprecated)]
use crate::audio;
use crate::bluetooth::{self, BtDevice};
use crate::config::{self, Config};
use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;
use std::time::Duration;

const CSS: &str = r#"
.watchaudio-window {
    background-color: #080808;
}
.root {
    background-color: #080808;
}
.title {
    color: #eeeeee;
    font-size: 23px;
    font-weight: 700;
}
.subtitle {
    color: #8f8f8f;
    font-size: 12px;
}
.section-title {
    color: #8c8c8c;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 1px;
}
.card {
    background-color: #121212;
    border: 1px solid #242424;
    border-radius: 14px;
}
.status-off {
    color: #c4c4c4;
    font-size: 21px;
    font-weight: 700;
}
.status-ringing {
    color: #d49a62;
    font-size: 21px;
    font-weight: 700;
}
.status-active {
    color: #c98a54;
    font-size: 21px;
    font-weight: 700;
}
.muted {
    color: #949494;
    font-size: 12px;
}
.accent {
    color: #c98a54;
    font-size: 38px;
}
.primary {
    background-color: #b87845;
    background-image: none;
    color: #0b0b0b;
    border: none;
    border-radius: 10px;
    padding: 10px 16px;
    font-weight: 700;
    font-size: 14px;
    box-shadow: none;
    text-shadow: none;
}
.primary:hover {
    background-color: #c58754;
}
.primary:disabled {
    background-color: #3a3a3a;
    color: #808080;
}
.secondary {
    background-color: #1c1c1c;
    background-image: none;
    color: #dddddd;
    border: 1px solid #2e2e2e;
    border-radius: 9px;
    padding: 6px 12px;
    box-shadow: none;
    text-shadow: none;
}
.secondary:hover {
    background-color: #252525;
}
entry {
    background-color: #0d0d0d;
    background-image: none;
    color: #eeeeee;
    border: 1px solid #2b2b2b;
    border-radius: 9px;
    padding: 8px 10px;
    box-shadow: none;
}
entry:focus {
    border-color: #b87845;
}
dropdown > button, combobox > box > button {
    background-color: #0d0d0d;
    background-image: none;
    color: #eeeeee;
    border: 1px solid #2b2b2b;
    border-radius: 9px;
    padding: 6px 10px;
    box-shadow: none;
}
switch:checked {
    background-color: #b87845;
}
.notice {
    color: #c98a54;
    font-size: 12px;
}
"#;

fn save_caller(cfg: &Rc<RefCell<Config>>, entry: &gtk::Entry, notice: &gtk::Label) {
    let mut name = entry.text().trim().to_string();
    if name.is_empty() {
        name = config::hostname();
    }
    cfg.borrow_mut().caller_name = name.clone();
    entry.set_text(&name);
    match cfg.borrow().save() {
        Ok(()) => {
            if config::service_active() {
                notice.set_text("Caller name saved — restart WatchAudio to apply");
            } else {
                notice.set_text("Caller name saved");
            }
        }
        Err(e) => notice.set_text(&format!("Save failed: {e}")),
    }
}

fn refresh_devices(
    combo: &gtk::ComboBoxText,
    cfg: &Rc<RefCell<Config>>,
    devices: &Rc<RefCell<Vec<BtDevice>>>,
    guard: &Rc<Cell<bool>>,
) {
    let list = bluetooth::list_hfp_devices();
    guard.set(true);
    combo.remove_all();
    let mut selected_index: Option<u32> = None;
    let current = cfg.borrow().watch_addr.clone();
    let mut chosen = current.clone();
    for (i, d) in list.iter().enumerate() {
        let label = if d.connected {
            format!("{}  •  connected", d.name)
        } else {
            d.name.clone()
        };
        combo.append(Some(&d.addr), &label);
        if d.addr == current {
            selected_index = Some(i as u32);
        }
    }
    if list.is_empty() {
        combo.append(Some(""), "No paired HFP watch found");
        selected_index = Some(0);
    } else if selected_index.is_none() {
        chosen = list[0].addr.clone();
        selected_index = Some(0);
    }
    if !chosen.is_empty() && chosen != current {
        cfg.borrow_mut().watch_addr = chosen;
        let _ = cfg.borrow().save();
    }
    if let Some(idx) = selected_index {
        combo.set_active(Some(idx));
    }
    *devices.borrow_mut() = list;
    guard.set(false);
}

fn build_ui(app: &gtk::Application) {
    let cfg = Rc::new(RefCell::new(Config::load_or_init()));
    let devices: Rc<RefCell<Vec<BtDevice>>> = Rc::new(RefCell::new(Vec::new()));
    let combo_guard = Rc::new(Cell::new(false));
    let speaker_guard = Rc::new(Cell::new(false));
    let last_key = Rc::new(RefCell::new(String::new()));

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("WatchAudio")
        .default_width(420)
        .default_height(590)
        .resizable(false)
        .build();
    window.add_css_class("watchaudio-window");

    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.add_css_class("root");
    root.set_margin_top(18);
    root.set_margin_bottom(18);
    root.set_margin_start(18);
    root.set_margin_end(18);
    window.set_child(Some(&root));

    // Header
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let logo = gtk::Label::new(Some("󰍬"));
    logo.add_css_class("accent");
    logo.set_valign(gtk::Align::Center);
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let title = gtk::Label::new(Some("WatchAudio"));
    title.add_css_class("title");
    title.set_halign(gtk::Align::Start);
    let subtitle = gtk::Label::new(Some("Watch mic & speaker bridge"));
    subtitle.add_css_class("subtitle");
    subtitle.set_halign(gtk::Align::Start);
    titles.append(&title);
    titles.append(&subtitle);
    header.append(&logo);
    header.append(&titles);
    root.append(&header);

    // Status card
    let status_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    status_card.add_css_class("card");
    status_card.set_margin_top(4);
    let status_big = gtk::Label::new(Some("Off"));
    status_big.add_css_class("status-off");
    status_big.set_halign(gtk::Align::Start);
    let status_detail = gtk::Label::new(Some("Watch mic & speaker are off"));
    status_detail.add_css_class("muted");
    status_detail.set_halign(gtk::Align::Start);
    status_detail.set_wrap(true);
    let main_button = gtk::Button::with_label("Start WatchAudio");
    main_button.add_css_class("primary");
    status_card.append(&status_big);
    status_card.append(&status_detail);
    status_card.append(&main_button);
    root.append(&status_card);

    // Watch card
    let watch_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    watch_card.add_css_class("card");
    let watch_title = gtk::Label::new(Some("WATCH"));
    watch_title.add_css_class("section-title");
    watch_title.set_halign(gtk::Align::Start);
    watch_card.append(&watch_title);
    let watch_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let watch_combo = gtk::ComboBoxText::new();
    watch_combo.set_hexpand(true);
    let refresh_btn = gtk::Button::with_label("Refresh");
    refresh_btn.add_css_class("secondary");
    watch_row.append(&watch_combo);
    watch_row.append(&refresh_btn);
    watch_card.append(&watch_row);
    root.append(&watch_card);

    // Caller name card
    let caller_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    caller_card.add_css_class("card");
    let caller_title = gtk::Label::new(Some("CALLER NAME"));
    caller_title.add_css_class("section-title");
    caller_title.set_halign(gtk::Align::Start);
    caller_card.append(&caller_title);
    let caller_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let caller_entry = gtk::Entry::new();
    caller_entry.set_hexpand(true);
    caller_entry.set_placeholder_text(Some("Shown on the watch when ringing"));
    caller_entry.set_text(&cfg.borrow().caller_name);
    let save_btn = gtk::Button::with_label("Save");
    save_btn.add_css_class("secondary");
    caller_row.append(&caller_entry);
    caller_row.append(&save_btn);
    caller_card.append(&caller_row);
    let caller_hint = gtk::Label::new(Some("Displayed as the caller name on your watch"));
    caller_hint.add_css_class("muted");
    caller_hint.set_halign(gtk::Align::Start);
    caller_card.append(&caller_hint);
    root.append(&caller_card);

    // Watch Speaker card
    let speaker_card = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    speaker_card.add_css_class("card");
    let speaker_texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
    speaker_texts.set_hexpand(true);
    let speaker_title = gtk::Label::new(Some("Watch Speaker"));
    speaker_title.add_css_class("section-title");
    speaker_title.set_halign(gtk::Align::Start);
    let speaker_hint = gtk::Label::new(Some("Route PC audio to the watch while active"));
    speaker_hint.add_css_class("muted");
    speaker_hint.set_halign(gtk::Align::Start);
    speaker_hint.set_wrap(true);
    speaker_texts.append(&speaker_title);
    speaker_texts.append(&speaker_hint);
    let speaker_switch = gtk::Switch::new();
    speaker_switch.set_valign(gtk::Align::Center);
    speaker_switch.set_sensitive(false);
    speaker_card.append(&speaker_texts);
    speaker_card.append(&speaker_switch);
    root.append(&speaker_card);

    // Footer notice
    let notice = gtk::Label::new(Some(""));
    notice.add_css_class("notice");
    notice.set_halign(gtk::Align::Start);
    notice.set_wrap(true);
    root.append(&notice);
    let footer = gtk::Label::new(Some(&format!(
        "Caller default: {}  ·  no notifications, no shortcut",
        config::hostname()
    )));
    footer.add_css_class("muted");
    footer.set_halign(gtk::Align::Start);
    footer.set_wrap(true);
    root.append(&footer);

    // Initial device list
    refresh_devices(&watch_combo, &cfg, &devices, &combo_guard);
    // If the initial auto-selection changed config, notice is not needed.

    // Device change
    {
        let cfg = cfg.clone();
        let devices = devices.clone();
        let guard = combo_guard.clone();
        let notice = notice.clone();
        watch_combo.connect_changed(move |combo| {
            if guard.get() {
                return;
            }
            if let Some(id) = combo.active_id() {
                let id = id.to_string();
                if id.is_empty() {
                    return;
                }
                if devices.borrow().iter().any(|d| d.addr == id) {
                    cfg.borrow_mut().watch_addr = id;
                    match cfg.borrow().save() {
                        Ok(()) => notice.set_text("Watch saved"),
                        Err(e) => notice.set_text(&format!("Save failed: {e}")),
                    }
                }
            }
        });
    }

    // Refresh button
    {
        let combo = watch_combo.clone();
        let cfg = cfg.clone();
        let devices = devices.clone();
        let guard = combo_guard.clone();
        let notice = notice.clone();
        refresh_btn.connect_clicked(move |_| {
            refresh_devices(&combo, &cfg, &devices, &guard);
            notice.set_text(&format!("Found {} watch device(s)", devices.borrow().len()));
        });
    }

    // Caller name save
    {
        let cfg = cfg.clone();
        let entry = caller_entry.clone();
        let notice = notice.clone();
        save_btn.connect_clicked(move |_| save_caller(&cfg, &entry, &notice));
    }
    {
        let cfg = cfg.clone();
        let entry = caller_entry.clone();
        let notice = notice.clone();
        caller_entry.connect_activate(move |_| save_caller(&cfg, &entry, &notice));
    }

    // Main toggle button
    {
        let notice = notice.clone();
        main_button.connect_clicked(move |_| {
            let active = config::service_active();
            let action = if active { "stop" } else { "start" };
            if let Err(e) = config::systemctl(&[action, "watchaudio.service"]) {
                notice.set_text(&format!("Failed: {e}"));
            } else {
                notice.set_text(if active { "Stopping…" } else { "Starting…" });
            }
        });
    }

    // Speaker switch
    {
        let guard = speaker_guard.clone();
        let notice = notice.clone();
        speaker_switch.connect_state_set(move |_, state| {
            if guard.get() {
                return glib::Propagation::Proceed;
            }
            if state {
                if let Some(cur) = audio::get_default_sink() {
                    if cur != config::SINK_NAME {
                        let _ = fs::create_dir_all(config::state_dir());
                        let _ = fs::write(config::speaker_prev_path(), cur);
                    }
                }
                if !audio::set_default_sink(config::SINK_NAME) {
                    notice.set_text("Could not select Watch Speaker");
                } else {
                    notice.set_text("Watch Speaker selected as output");
                }
            } else {
                let prev = fs::read_to_string(config::speaker_prev_path())
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && s != config::SINK_NAME);
                let names = audio::list_sink_names();
                let target = prev
                    .filter(|p| names.iter().any(|n| n == p))
                    .or_else(|| {
                        names
                            .iter()
                            .find(|n| n.as_str() != config::SINK_NAME && !n.starts_with("bluez_output."))
                            .cloned()
                    });
                if let Some(t) = target {
                    if audio::set_default_sink(&t) {
                        notice.set_text("Restored normal speaker output");
                    }
                }
            }
            glib::Propagation::Proceed
        });
    }

    // Poll daemon state
    {
        let status_big = status_big.clone();
        let status_detail = status_detail.clone();
        let main_button = main_button.clone();
        let speaker_switch = speaker_switch.clone();
        let speaker_guard = speaker_guard.clone();
        let last_key = last_key.clone();
        glib::timeout_add_local(Duration::from_millis(350), move || {
            let active = config::service_active();
            let st = if active { config::read_state() } else { "off".to_string() };
            let key = format!("{}:{}", active, st);
            if *last_key.borrow() != key {
                *last_key.borrow_mut() = key;
                for cls in ["status-off", "status-ringing", "status-active"] {
                    status_big.remove_css_class(cls);
                }
                if !active {
                    status_big.set_text("Off");
                    status_big.add_css_class("status-off");
                    status_detail.set_text("Watch mic & speaker are off");
                    main_button.set_label("Start WatchAudio");
                    speaker_switch.set_sensitive(false);
                    speaker_guard.set(true);
                    speaker_switch.set_active(false);
                    speaker_guard.set(false);
                } else if st == "ringing" {
                    status_big.set_text("Ringing watch…");
                    status_big.add_css_class("status-ringing");
                    status_detail.set_text("Answer the incoming call on your watch");
                    main_button.set_label("Cancel ringing");
                    speaker_switch.set_sensitive(false);
                } else if st == "active" {
                    status_big.set_text("Active");
                    status_big.add_css_class("status-active");
                    status_detail.set_text("Watch mic & speaker are live");
                    main_button.set_label("Stop WatchAudio");
                    speaker_switch.set_sensitive(true);
                    speaker_guard.set(true);
                    speaker_switch.set_active(
                        audio::get_default_sink().as_deref() == Some(config::SINK_NAME),
                    );
                    speaker_guard.set(false);
                } else {
                    status_big.set_text("Connecting…");
                    status_big.add_css_class("status-off");
                    status_detail.set_text("Linking to your watch");
                    main_button.set_label("Stop WatchAudio");
                    speaker_switch.set_sensitive(false);
                }
            }
            glib::ControlFlow::Continue
        });
    }

    window.present();
}

pub fn run() -> Result<(), String> {
    let app = gtk::Application::builder()
        .application_id("org.shriar.WatchAudio")
        .build();
    app.connect_startup(|_| {
        if let Some(display) = gtk::gdk::Display::default() {
            let provider = gtk::CssProvider::new();
            provider.load_from_data(CSS);
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
    app.connect_activate(build_ui);
    // Do not pass our subcommand ("gui") to GApplication as a file to open.
    app.run_with_args::<&str>(&[]);
    Ok(())
}
