//! Phone Link and Cross Device helpers: device matching, sorting, notification filtering, and OTP lookup.
use crate::bluetooth::{Bluetooth, DeviceKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PhoneTab {
    #[default]
    Overview,
    Alerts,
    Devices,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkedPhone {
    pub id: String,
    pub name: String,
    pub model: String,
    pub os: String,
    pub connected: bool,
    pub sync_folder: Option<String>,
    pub battery: Option<u8>,
    pub charging: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhoneView {
    pub name: String,
    pub subtitle: String,
    pub connected: bool,
    pub via_cross_device: bool,
    pub via_bluetooth: bool,
    pub battery: Option<u8>,
    pub charging: bool,
    pub sync_folder: Option<String>,
    pub container: u128,
}

const PHONE_HINTS: &[&str] = &["phone", "galaxy", "s23", "s24", "s25", "pixel", "iphone", "ipad", "xiaomi", "redmi", "oppo", "vivo", "oneplus", "tab"];
const NOTE_HINTS: &[&str] = &["phone link", "yourphone", "your phone", "cross device", "crossdevice", "link to windows", "samsung phone", "liên kết điện thoại", "điện thoại"];

/// Whether a paired Bluetooth device looks like a phone or tablet.
pub fn is_phone_device(d: &Bluetooth) -> bool {
    if d.kind == DeviceKind::Phone {
        return true;
    }
    let name = d.name.to_lowercase();
    PHONE_HINTS.iter().any(|h| name.contains(h))
}

/// Paired phones and tablets ordered connected first, then known battery, then by name.
pub fn phone_devices(all: &[Bluetooth]) -> Vec<&Bluetooth> {
    let mut out: Vec<&Bluetooth> = all.iter().filter(|d| is_phone_device(d)).collect();
    out.sort_by_key(|d| (!d.connected, d.battery.is_none(), d.name.to_lowercase()));
    out
}

/// Selects the active phone/tablet, clamping to the first entry when `index` is out of range.
pub fn pick_device(all: &[Bluetooth], index: usize) -> Option<&Bluetooth> {
    let list = phone_devices(all);
    list.get(index).or_else(|| list.first()).copied()
}

/// Whether a Windows notification likely came from Phone Link or Cross Device.
pub fn is_phone_note(app: &str, title: &str) -> bool {
    let app = app.to_lowercase();
    let title = title.to_lowercase();
    NOTE_HINTS.iter().any(|h| app.contains(h) || title.contains(h))
}

/// Parses Windows Cross Device `DeviceMetadataStorage.json` and keeps linked mobile devices.
pub fn parse_cross_device_json(json: &str) -> Vec<LinkedPhone> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(json) else {
        return vec![];
    };
    let Some(accounts) = root.get("DeviceMetadatas").and_then(|v| v.as_object()) else {
        return vec![];
    };
    let mut out: Vec<LinkedPhone> = vec![];
    let mut seen: Vec<String> = vec![];
    for list in accounts.values().filter_map(|v| v.as_array()) {
        for entry in list {
            if entry.get("IsLinked").and_then(|v| v.as_bool()) != Some(true) {
                continue;
            }
            let Some(meta) = entry.get("Metadata") else {
                continue;
            };
            let Some(inner) = meta.get("Metadata") else {
                continue;
            };
            if !inner.get("IsEnabled").and_then(|v| v.as_bool()).unwrap_or(true) {
                continue;
            }
            let client = inner.get("ClientType").and_then(|v| v.as_str()).unwrap_or("");
            let os_name = inner.get("OsName").and_then(|v| v.as_str()).unwrap_or("");
            let os_low = os_name.to_lowercase();
            let mobile = client == "LTW" || os_low.contains("android") || os_low.contains("ios");
            if !mobile {
                continue;
            }
            let name = inner.get("DisplayName").and_then(|v| v.as_str()).unwrap_or("").trim();
            if name.is_empty() {
                continue;
            }
            let id = meta.get("Id").and_then(|v| v.as_str()).unwrap_or("").trim();
            let dedup_key = if id.is_empty() { name.to_lowercase() } else { id.to_lowercase() };
            if seen.contains(&dedup_key) {
                continue;
            }
            seen.push(dedup_key);
            let raw_model = inner.get("ModelName").and_then(|v| v.as_str()).unwrap_or("").trim();
            let model = if raw_model.eq_ignore_ascii_case("unknown") { String::new() } else { raw_model.to_string() };
            let os_ver = inner.get("OsVersion").and_then(|v| v.as_str()).unwrap_or("").trim();
            let os = format!("{os_name} {os_ver}").trim().to_string();
            out.push(LinkedPhone {
                id: id.to_string(),
                name: name.to_string(),
                model,
                os,
                connected: false,
                sync_folder: None,
                battery: None,
                charging: false,
            });
        }
    }
    out
}

fn core_phone_name(name: &str) -> String {
    let mut s = name.trim().to_lowercase();
    if let Some(rest) = s.strip_prefix("galaxy ") {
        s = rest.trim().to_string();
    }
    if let Some((head, _)) = s.split_once(" của ") {
        s = head.trim().to_string();
    }
    if let Some(head) = s.strip_suffix(" phone") {
        s = head.trim().to_string();
    }
    s
}

/// Whether two device names refer to the same phone or tablet across Cross Device and Bluetooth.
pub fn same_phone_name(a: &str, b: &str) -> bool {
    let (al, bl) = (a.trim().to_lowercase(), b.trim().to_lowercase());
    if al.is_empty() || bl.is_empty() {
        return false;
    }
    if al == bl {
        return true;
    }
    let (ac, bc) = (core_phone_name(&al), core_phone_name(&bl));
    !ac.is_empty() && ac == bc
}

/// Merges KDE Connect phones (with live battery/charging) into the linked list.
pub fn merge_kde_devices(linked: &mut Vec<LinkedPhone>, kde: Vec<LinkedPhone>) {
    for k in kde {
        if let Some(existing) = linked.iter_mut().find(|d| same_phone_name(&d.name, &k.name)) {
            existing.connected |= k.connected;
            if k.battery.is_some() {
                existing.battery = k.battery;
            }
            existing.charging |= k.charging;
        } else {
            linked.push(k);
        }
    }
}

/// Merges Windows Cross Device phones with Bluetooth-paired phones, connected first.
pub fn resolve_phones(linked: &[LinkedPhone], bt: &[Bluetooth]) -> Vec<PhoneView> {
    let mut out: Vec<PhoneView> = linked
        .iter()
        .map(|lp| PhoneView {
            name: lp.name.clone(),
            subtitle: if lp.os.is_empty() { "Cross Device".into() } else { format!("Cross Device · {}", lp.os) },
            connected: lp.connected,
            via_cross_device: true,
            via_bluetooth: false,
            battery: lp.battery,
            charging: lp.charging,
            sync_folder: lp.sync_folder.clone(),
            container: 0,
        })
        .collect();
    for b in bt.iter().filter(|d| is_phone_device(d)) {
        if let Some(v) = out.iter_mut().find(|v| same_phone_name(&v.name, &b.name)) {
            v.via_bluetooth = true;
            v.connected |= b.connected;
            v.battery = v.battery.or(b.battery);
            if v.container == 0 {
                v.container = b.container;
            }
        } else {
            out.push(PhoneView {
                name: b.name.clone(),
                subtitle: "Bluetooth".into(),
                connected: b.connected,
                via_cross_device: false,
                via_bluetooth: true,
                battery: b.battery,
                charging: false,
                sync_folder: None,
                container: b.container,
            });
        }
    }
    out.sort_by_key(|v| (!v.connected, !v.via_cross_device, v.battery.is_none(), v.name.to_lowercase()));
    out
}

/// Selects the active phone across Cross Device and Bluetooth, clamping to the first entry.
pub fn pick_phone(linked: &[LinkedPhone], bt: &[Bluetooth], index: usize) -> Option<PhoneView> {
    let list = resolve_phones(linked, bt);
    list.get(index).or_else(|| list.first()).cloned()
}

/// Extracts a one-time login code from a phone notification if present.
pub fn otp_in(title: &str, body: &str) -> Option<String> {
    crate::codes::find(&format!("{title}\n{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bt(name: &str, connected: bool, battery: Option<u8>, kind: DeviceKind) -> Bluetooth {
        Bluetooth { name: name.into(), connected, battery, kind, container: 0, audio: false }
    }

    #[test]
    fn recognizes_phones_and_tablets_only() {
        let s23 = bt("S23 FE của Kiên", true, Some(84), DeviceKind::Other);
        let tab = bt("Galaxy Tab S7 FE", false, Some(61), DeviceKind::Other);
        let typed = bt("Work handset", false, None, DeviceKind::Phone);
        let buds = bt("WH-1000XM5", true, Some(90), DeviceKind::Headphones);
        let mouse = bt("MX Master 3S", true, Some(45), DeviceKind::Mouse);
        assert!(is_phone_device(&s23) && is_phone_device(&tab) && is_phone_device(&typed));
        assert!(!is_phone_device(&buds) && !is_phone_device(&mouse));
    }

    #[test]
    fn orders_connected_and_battery_first_and_clamps_selection() {
        let all = [
            bt("Galaxy Tab S7 FE", false, Some(61), DeviceKind::Other),
            bt("S23 FE của Kiên", true, None, DeviceKind::Phone),
            bt("Pixel 9", true, Some(82), DeviceKind::Phone),
            bt("Keychron K2", true, Some(70), DeviceKind::Keyboard),
        ];
        let names: Vec<_> = phone_devices(&all).into_iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Pixel 9", "S23 FE của Kiên", "Galaxy Tab S7 FE"]);
        assert_eq!(pick_device(&all, 1).map(|d| d.name.as_str()), Some("S23 FE của Kiên"));
        assert_eq!(pick_device(&all, 99).map(|d| d.name.as_str()), Some("Pixel 9"));
        assert!(pick_device(&[], 0).is_none());
    }

    #[test]
    fn identifies_phone_link_notifications_and_otps() {
        assert!(is_phone_note("Phone Link", "Vietcombank"));
        assert!(is_phone_note("Microsoft.YourPhone", "SMS"));
        assert!(is_phone_note("Cross Device", "S23 FE"));
        assert!(is_phone_note("Samsung Phone", "Missed call"));
        assert!(is_phone_note("Liên kết điện thoại", "Tin nhắn"));
        assert!(!is_phone_note("Discord", "General"));
        assert_eq!(otp_in("Vietcombank", "Mã xác thực OTP: 482 910").as_deref(), Some("482910"));
        assert_eq!(otp_in("Zalo", "Mai 9h họp nhóm nhé"), None);
    }

    #[test]
    fn parses_cross_device_mobile_devices_and_filters_pcs() {
        let json = r#"{
          "DeviceMetadatas": {
            "0003BFFD0FE511F6": [
              {
                "IsLinked": true,
                "Metadata": {
                  "Id": "id-s23",
                  "Metadata": {
                    "ClientType": "LTW",
                    "DisplayName": "S23 FE của Kiên",
                    "OsName": "Android",
                    "OsVersion": "16",
                    "ModelName": "SM-S711B",
                    "IsEnabled": true
                  }
                }
              },
              {
                "IsLinked": true,
                "Metadata": {
                  "Id": "id-pc",
                  "Metadata": {
                    "ClientType": "PL",
                    "DisplayName": "DESKTOP-PTKKE23",
                    "OsName": "Windows",
                    "OsVersion": "10.0.29712",
                    "ModelName": "Unknown",
                    "IsEnabled": true
                  }
                }
              },
              {
                "IsLinked": true,
                "Metadata": {
                  "Id": "id-wea",
                  "Metadata": {
                    "ClientType": "WEA",
                    "DisplayName": "DESKTOP-FUQA93U",
                    "OsName": "Windows",
                    "OsVersion": "10.0.29648",
                    "ModelName": "Unknown",
                    "IsEnabled": true
                  }
                }
              },
              {
                "IsLinked": true,
                "Metadata": {
                  "Id": "id-tab",
                  "Metadata": {
                    "ClientType": "LTW",
                    "DisplayName": "Tab S7 FE của Kiên",
                    "OsName": "Android",
                    "OsVersion": "14",
                    "ModelName": "SM-S928B",
                    "IsEnabled": true
                  }
                }
              }
            ]
          }
        }"#;
        let parsed = parse_cross_device_json(json);
        let names: Vec<_> = parsed.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["S23 FE của Kiên", "Tab S7 FE của Kiên"]);
        assert_eq!(parsed[0].model, "SM-S711B");
        assert_eq!(parsed[0].os, "Android 16");
    }

    #[test]
    fn merges_cross_device_and_bluetooth_and_picks_connected_first() {
        let linked = [
            LinkedPhone { id: "1".into(), name: "S23 FE của Kiên".into(), model: "SM-S711B".into(), os: "Android 16".into(), connected: true, sync_folder: Some(r"C:\Users\x\CrossDevice\S23 FE của Kiên".into()), battery: None, charging: false },
            LinkedPhone { id: "2".into(), name: "Tab S7 FE của Kiên".into(), model: "SM-S928B".into(), os: "Android 14".into(), connected: false, sync_folder: None, battery: None, charging: false },
        ];
        let bt_list = [bt("Galaxy Tab S7 FE", false, Some(64), DeviceKind::Phone)];
        let resolved = resolve_phones(&linked, &bt_list);
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].name, "S23 FE của Kiên");
        assert!(resolved[0].connected && resolved[0].via_cross_device && !resolved[0].via_bluetooth);
        assert_eq!(resolved[1].name, "Tab S7 FE của Kiên");
        assert!(resolved[1].via_cross_device && resolved[1].via_bluetooth);
        assert_eq!(resolved[1].battery, Some(64));
        assert_eq!(pick_phone(&linked, &[], 0).map(|d| d.name), Some("S23 FE của Kiên".into()));
    }

    #[test]
    fn merges_kde_connect_battery_and_unpaired_device() {
        let mut linked = vec![LinkedPhone {
            id: "cross-s23".into(),
            name: "S23 FE của Kiên".into(),
            model: "SM-S711B".into(),
            os: "Android 16".into(),
            connected: false,
            sync_folder: None,
            battery: None,
            charging: false,
        }];
        let kde = vec![
            LinkedPhone {
                id: "kde-s23".into(),
                name: "Galaxy S23 FE".into(),
                model: String::new(),
                os: "KDE Connect".into(),
                connected: true,
                sync_folder: None,
                battery: Some(84),
                charging: true,
            },
            LinkedPhone {
                id: "kde-pixel".into(),
                name: "Pixel 9".into(),
                model: String::new(),
                os: "KDE Connect".into(),
                connected: true,
                sync_folder: None,
                battery: Some(52),
                charging: false,
            },
        ];
        merge_kde_devices(&mut linked, kde);
        assert_eq!(linked.len(), 2);
        assert!(linked[0].connected && linked[0].charging);
        assert_eq!(linked[0].battery, Some(84));
        assert_eq!(linked[1].name, "Pixel 9");
        assert_eq!(linked[1].battery, Some(52));
        let resolved = resolve_phones(&linked, &[]);
        let s23 = resolved.iter().find(|d| d.name == "S23 FE của Kiên").unwrap();
        assert!(s23.charging && s23.battery == Some(84));
    }
}
