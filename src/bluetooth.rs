use crate::config::HFP_PROFILE_UUID;
use serde_json::Value;
use std::process::Command;
use std::thread;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct BtDevice {
    pub addr: String,
    pub name: String,
    pub connected: bool,
}

fn managed_objects() -> Result<serde_json::Map<String, Value>, String> {
    let out = Command::new("busctl")
        .args([
            "--system",
            "--json=short",
            "call",
            "org.bluez",
            "/",
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
        ])
        .output()
        .map_err(|e| format!("busctl: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("busctl json: {e}"))?;
    v.get("data")
        .and_then(|d| d.get(0))
        .and_then(|d| d.as_object())
        .cloned()
        .ok_or_else(|| "unexpected busctl response".to_string())
}

fn prop<'a>(props: &'a Value, key: &str) -> Option<&'a Value> {
    props.get(key).and_then(|p| p.get("data"))
}

fn prop_str(props: &Value, key: &str) -> String {
    prop(props, key).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn prop_bool(props: &Value, key: &str) -> bool {
    prop(props, key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn prop_strs(props: &Value, key: &str) -> Vec<String> {
    prop(props, key)
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn has_hfp(props_path: &str, name: &str) -> bool {
    let _ = props_path;
    name.to_lowercase().contains("watch")
}

/// Paired or connected Bluetooth devices that expose HFP (or look like a watch).
pub fn list_hfp_devices() -> Vec<BtDevice> {
    let Ok(objs) = managed_objects() else {
        return Vec::new();
    };
    let mut out: Vec<BtDevice> = Vec::new();
    for (_path, interfaces) in objs {
        let Some(obj) = interfaces.as_object() else { continue };
        let Some(props) = obj.get("org.bluez.Device1") else { continue };
        let addr = prop_str(props, "Address");
        if addr.is_empty() {
            continue;
        }
        let name = {
            let n = prop_str(props, "Name");
            if n.is_empty() { prop_str(props, "Alias") } else { n }
        };
        let name = if name.is_empty() { addr.clone() } else { name };
        let connected = prop_bool(props, "Connected");
        let paired = prop_bool(props, "Paired");
        if !paired && !connected {
            continue;
        }
        let uuids = prop_strs(props, "UUIDs");
        if !uuids.iter().any(|u| u.eq_ignore_ascii_case(HFP_PROFILE_UUID))
            && !has_hfp("", &name)
        {
            continue;
        }
        if !out.iter().any(|d| d.addr == addr) {
            out.push(BtDevice { addr, name, connected });
        }
    }
    out.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

pub fn first_hfp_addr() -> Option<String> {
    list_hfp_devices().into_iter().next().map(|d| d.addr)
}

pub fn device_path(addr: &str) -> String {
    if let Ok(objs) = managed_objects() {
        for (path, interfaces) in objs {
            if let Some(props) = interfaces
                .as_object()
                .and_then(|o| o.get("org.bluez.Device1"))
            {
                if prop_str(props, "Address").eq_ignore_ascii_case(addr) {
                    return path;
                }
            }
        }
    }
    format!("/org/bluez/hci0/dev_{}", addr.replace(':', "_"))
}

pub fn is_connected(addr: &str) -> bool {
    let path = device_path(addr);
    let Ok(out) = Command::new("busctl")
        .args([
            "--system",
            "get-property",
            "org.bluez",
            &path,
            "org.bluez.Device1",
            "Connected",
        ])
        .output()
    else {
        return false;
    };
    out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "b true"
}

fn device_call(addr: &str, method: &str, signature: Option<&str>, arg: Option<&str>) -> Result<(), String> {
    let path = device_path(addr);
    let mut cmd = Command::new("busctl");
    cmd.args(["--system", "call", "org.bluez", &path, "org.bluez.Device1", method]);
    if let Some(sig) = signature {
        cmd.arg(sig);
    }
    if let Some(a) = arg {
        cmd.arg(a);
    }
    let out = cmd.output().map_err(|e| format!("busctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { format!("{method} failed") } else { err })
    }
}

pub fn ensure_connected(addr: &str) -> bool {
    if is_connected(addr) {
        return true;
    }
    if let Err(e) = device_call(addr, "Connect", None, None) {
        crate::config::log(format!("Bluetooth Connect(): {e}"));
    }
    for _ in 0..40 {
        if is_connected(addr) {
            return true;
        }
        thread::sleep(Duration::from_millis(250));
    }
    false
}

pub fn disconnect_profile(addr: &str) -> Result<(), String> {
    device_call(addr, "DisconnectProfile", Some("s"), Some(HFP_PROFILE_UUID))
}

pub fn connect_profile(addr: &str) -> Result<(), String> {
    device_call(addr, "ConnectProfile", Some("s"), Some(HFP_PROFILE_UUID))
}
