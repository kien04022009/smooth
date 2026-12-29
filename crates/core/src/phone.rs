//! Phone Link and Cross Device helpers: device matching, sorting, notification filtering, and OTP lookup.
use crate::bluetooth::{Bluetooth, DeviceKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PhoneTab {
    #[default]
    Overview,
    Alerts,
    Devices,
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
}
