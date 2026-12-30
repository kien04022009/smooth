//! Reads paired phones, live battery percentages, and charging status from KDE Connect over its bundled `dbus-1-3.dll`.
use smooth_core::phone::LinkedPhone;
use std::collections::HashSet;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::mem::size_of;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::OnceLock;
use windows::core::{HSTRING, PCSTR};
use windows::Win32::Foundation::{CloseHandle, HMODULE};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};

const DBUS_BUS_SESSION: c_int = 0;
const DBUS_TYPE_BOOLEAN: c_int = b'b' as c_int;
const DBUS_TYPE_INT32: c_int = b'i' as c_int;
const DBUS_TYPE_STRING: c_int = b's' as c_int;
const DBUS_TYPE_ARRAY: c_int = b'a' as c_int;
const DBUS_TYPE_DICT_ENTRY: c_int = b'e' as c_int;
const DBUS_TYPE_VARIANT: c_int = b'v' as c_int;
const CALL_TIMEOUT_MS: c_int = 1500;

type ErrorInitFn = unsafe extern "C" fn(*mut c_void);
type ErrorIsSetFn = unsafe extern "C" fn(*const c_void) -> u32;
type ErrorFreeFn = unsafe extern "C" fn(*mut c_void);
type BusGetPrivateFn = unsafe extern "C" fn(c_int, *mut c_void) -> *mut c_void;
type ConnVoidFn = unsafe extern "C" fn(*mut c_void);
type SendBlockFn = unsafe extern "C" fn(*mut c_void, *mut c_void, c_int, *mut c_void) -> *mut c_void;
type NewMethodCallFn = unsafe extern "C" fn(*const c_char, *const c_char, *const c_char, *const c_char) -> *mut c_void;
type IterInitFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;
type IterInitAppendFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
type IterAppendBasicFn = unsafe extern "C" fn(*mut c_void, c_int, *const c_void) -> u32;
type IterArgTypeFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type IterGetBasicFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
type IterRecurseFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
type IterNextFn = unsafe extern "C" fn(*mut c_void) -> u32;
type MsgUnrefFn = unsafe extern "C" fn(*mut c_void);

#[repr(align(8))]
struct DbusBuf<const N: usize>([u64; N]);

impl<const N: usize> DbusBuf<N> {
    fn zeroed() -> Self {
        Self([0; N])
    }
    fn as_mut_ptr(&mut self) -> *mut c_void {
        self.0.as_mut_ptr().cast()
    }
    fn as_ptr(&self) -> *const c_void {
        self.0.as_ptr().cast()
    }
}

struct LibDbus {
    error_init: ErrorInitFn,
    error_is_set: ErrorIsSetFn,
    error_free: ErrorFreeFn,
    bus_get_private: BusGetPrivateFn,
    connection_close: ConnVoidFn,
    connection_unref: ConnVoidFn,
    send_with_reply_and_block: SendBlockFn,
    message_new_method_call: NewMethodCallFn,
    iter_init: IterInitFn,
    iter_init_append: IterInitAppendFn,
    iter_append_basic: IterAppendBasicFn,
    iter_get_arg_type: IterArgTypeFn,
    iter_get_basic: IterGetBasicFn,
    iter_recurse: IterRecurseFn,
    iter_next: IterNextFn,
    message_unref: MsgUnrefFn,
}

unsafe impl Send for LibDbus {}
unsafe impl Sync for LibDbus {}

fn find_dbus_dll() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Users\Public\KDEConnect\bin\dbus-1-3.dll"),
        PathBuf::from(r"C:\Program Files\KDE Connect\bin\dbus-1-3.dll"),
        PathBuf::from(r"C:\Program Files (x86)\KDE Connect\bin\dbus-1-3.dll"),
    ];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        candidates.push(base.join("Programs").join("KDE Connect").join("bin").join("dbus-1-3.dll"));
        candidates.push(base.join("KDE Connect").join("bin").join("dbus-1-3.dll"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

unsafe fn sym<T: Copy>(module: HMODULE, name: &CStr) -> Option<T> {
    let addr = GetProcAddress(module, PCSTR(name.as_ptr().cast()))?;
    Some(std::mem::transmute_copy(&addr))
}

fn load_libdbus() -> Option<&'static LibDbus> {
    static LIB: OnceLock<Option<LibDbus>> = OnceLock::new();
    LIB.get_or_init(|| {
        let path = find_dbus_dll()?;
        let wide = HSTRING::from(path.as_os_str());
        let module = unsafe { LoadLibraryExW(&wide, None, LOAD_WITH_ALTERED_SEARCH_PATH) }.ok()?;
        unsafe {
            Some(LibDbus {
                error_init: sym(module, c"dbus_error_init")?,
                error_is_set: sym(module, c"dbus_error_is_set")?,
                error_free: sym(module, c"dbus_error_free")?,
                bus_get_private: sym(module, c"dbus_bus_get_private")?,
                connection_close: sym(module, c"dbus_connection_close")?,
                connection_unref: sym(module, c"dbus_connection_unref")?,
                send_with_reply_and_block: sym(module, c"dbus_connection_send_with_reply_and_block")?,
                message_new_method_call: sym(module, c"dbus_message_new_method_call")?,
                iter_init: sym(module, c"dbus_message_iter_init")?,
                iter_init_append: sym(module, c"dbus_message_iter_init_append")?,
                iter_append_basic: sym(module, c"dbus_message_iter_append_basic")?,
                iter_get_arg_type: sym(module, c"dbus_message_iter_get_arg_type")?,
                iter_get_basic: sym(module, c"dbus_message_iter_get_basic")?,
                iter_recurse: sym(module, c"dbus_message_iter_recurse")?,
                iter_next: sym(module, c"dbus_message_iter_next")?,
                message_unref: sym(module, c"dbus_message_unref")?,
            })
        }
    })
    .as_ref()
}

fn daemon_running() -> bool {
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return false;
    };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut found = false;
    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case("kdeconnectd.exe") {
                found = true;
                break;
            }
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    let _ = unsafe { CloseHandle(snap) };
    found
}

struct Conn<'a> {
    lib: &'a LibDbus,
    raw: *mut c_void,
}

impl<'a> Conn<'a> {
    fn open(lib: &'a LibDbus) -> Option<Self> {
        let mut err = DbusBuf::<8>::zeroed();
        unsafe { (lib.error_init)(err.as_mut_ptr()) };
        let raw = unsafe { (lib.bus_get_private)(DBUS_BUS_SESSION, err.as_mut_ptr()) };
        if unsafe { (lib.error_is_set)(err.as_ptr()) } != 0 {
            unsafe { (lib.error_free)(err.as_mut_ptr()) };
            if !raw.is_null() {
                unsafe {
                    (lib.connection_close)(raw);
                    (lib.connection_unref)(raw);
                }
            }
            return None;
        }
        (!raw.is_null()).then_some(Self { lib, raw })
    }

    fn call(&self, dest: &CStr, path: &CStr, iface: &CStr, method: &CStr, build: impl FnOnce(&LibDbus, *mut c_void)) -> Option<*mut c_void> {
        let msg = unsafe { (self.lib.message_new_method_call)(dest.as_ptr(), path.as_ptr(), iface.as_ptr(), method.as_ptr()) };
        if msg.is_null() {
            return None;
        }
        build(self.lib, msg);
        let mut err = DbusBuf::<8>::zeroed();
        unsafe { (self.lib.error_init)(err.as_mut_ptr()) };
        let reply = unsafe { (self.lib.send_with_reply_and_block)(self.raw, msg, CALL_TIMEOUT_MS, err.as_mut_ptr()) };
        unsafe { (self.lib.message_unref)(msg) };
        if unsafe { (self.lib.error_is_set)(err.as_ptr()) } != 0 {
            unsafe { (self.lib.error_free)(err.as_mut_ptr()) };
            if !reply.is_null() {
                unsafe { (self.lib.message_unref)(reply) };
            }
            return None;
        }
        (!reply.is_null()).then_some(reply)
    }

    fn device_names(&self, only_reachable: bool, only_paired: bool) -> Vec<(String, String)> {
        let reply = self.call(c"org.kde.kdeconnect.daemon", c"/modules/kdeconnect", c"org.kde.kdeconnect.daemon", c"deviceNames", |lib, msg| {
            let mut it = DbusBuf::<24>::zeroed();
            unsafe {
                (lib.iter_init_append)(msg, it.as_mut_ptr());
                let r: u32 = u32::from(only_reachable);
                let p: u32 = u32::from(only_paired);
                (lib.iter_append_basic)(it.as_mut_ptr(), DBUS_TYPE_BOOLEAN, (&raw const r).cast());
                (lib.iter_append_basic)(it.as_mut_ptr(), DBUS_TYPE_BOOLEAN, (&raw const p).cast());
            }
        });
        let Some(reply) = reply else {
            return vec![];
        };
        let mut out = vec![];
        let mut it = DbusBuf::<24>::zeroed();
        let mut arr = DbusBuf::<24>::zeroed();
        let mut entry = DbusBuf::<24>::zeroed();
        unsafe {
            if (self.lib.iter_init)(reply, it.as_mut_ptr()) != 0 && (self.lib.iter_get_arg_type)(it.as_mut_ptr()) == DBUS_TYPE_ARRAY {
                (self.lib.iter_recurse)(it.as_mut_ptr(), arr.as_mut_ptr());
                while (self.lib.iter_get_arg_type)(arr.as_mut_ptr()) == DBUS_TYPE_DICT_ENTRY {
                    (self.lib.iter_recurse)(arr.as_mut_ptr(), entry.as_mut_ptr());
                    let mut k: *const c_char = null_mut();
                    let mut v: *const c_char = null_mut();
                    if (self.lib.iter_get_arg_type)(entry.as_mut_ptr()) == DBUS_TYPE_STRING {
                        (self.lib.iter_get_basic)(entry.as_mut_ptr(), (&raw mut k).cast());
                    }
                    if (self.lib.iter_next)(entry.as_mut_ptr()) != 0 && (self.lib.iter_get_arg_type)(entry.as_mut_ptr()) == DBUS_TYPE_STRING {
                        (self.lib.iter_get_basic)(entry.as_mut_ptr(), (&raw mut v).cast());
                    }
                    if !k.is_null() && !v.is_null() {
                        let id = CStr::from_ptr(k).to_string_lossy().into_owned();
                        let name = CStr::from_ptr(v).to_string_lossy().into_owned();
                        out.push((id, name));
                    }
                    if (self.lib.iter_next)(arr.as_mut_ptr()) == 0 {
                        break;
                    }
                }
            }
            (self.lib.message_unref)(reply);
        }
        out
    }

    fn prop_get(&self, path: &CStr, iface: &CStr, prop: &CStr) -> Option<*mut c_void> {
        self.call(c"org.kde.kdeconnect.daemon", path, c"org.freedesktop.DBus.Properties", c"Get", |lib, msg| {
            let mut it = DbusBuf::<24>::zeroed();
            unsafe {
                (lib.iter_init_append)(msg, it.as_mut_ptr());
                let i_ptr: *const c_char = iface.as_ptr();
                let p_ptr: *const c_char = prop.as_ptr();
                (lib.iter_append_basic)(it.as_mut_ptr(), DBUS_TYPE_STRING, (&raw const i_ptr).cast());
                (lib.iter_append_basic)(it.as_mut_ptr(), DBUS_TYPE_STRING, (&raw const p_ptr).cast());
            }
        })
    }

    fn read_i32_prop(&self, path: &CStr, iface: &CStr, prop: &CStr, fallback_method: &CStr) -> Option<i32> {
        if let Some(reply) = self.prop_get(path, iface, prop) {
            let mut it = DbusBuf::<24>::zeroed();
            let mut sub = DbusBuf::<24>::zeroed();
            let mut val: i32 = -1;
            let ok = unsafe {
                let mut found = false;
                if (self.lib.iter_init)(reply, it.as_mut_ptr()) != 0 && (self.lib.iter_get_arg_type)(it.as_mut_ptr()) == DBUS_TYPE_VARIANT {
                    (self.lib.iter_recurse)(it.as_mut_ptr(), sub.as_mut_ptr());
                    if (self.lib.iter_get_arg_type)(sub.as_mut_ptr()) == DBUS_TYPE_INT32 {
                        (self.lib.iter_get_basic)(sub.as_mut_ptr(), (&raw mut val).cast());
                        found = true;
                    }
                }
                (self.lib.message_unref)(reply);
                found
            };
            if ok {
                return Some(val);
            }
        }
        let reply = self.call(c"org.kde.kdeconnect.daemon", path, iface, fallback_method, |_, _| {})?;
        let mut it = DbusBuf::<24>::zeroed();
        let mut val: i32 = -1;
        unsafe {
            let ok = (self.lib.iter_init)(reply, it.as_mut_ptr()) != 0 && (self.lib.iter_get_arg_type)(it.as_mut_ptr()) == DBUS_TYPE_INT32;
            if ok {
                (self.lib.iter_get_basic)(it.as_mut_ptr(), (&raw mut val).cast());
            }
            (self.lib.message_unref)(reply);
            ok.then_some(val)
        }
    }

    fn read_bool_prop(&self, path: &CStr, iface: &CStr, prop: &CStr, fallback_method: &CStr) -> Option<bool> {
        if let Some(reply) = self.prop_get(path, iface, prop) {
            let mut it = DbusBuf::<24>::zeroed();
            let mut sub = DbusBuf::<24>::zeroed();
            let mut val: u32 = 0;
            let ok = unsafe {
                let mut found = false;
                if (self.lib.iter_init)(reply, it.as_mut_ptr()) != 0 && (self.lib.iter_get_arg_type)(it.as_mut_ptr()) == DBUS_TYPE_VARIANT {
                    (self.lib.iter_recurse)(it.as_mut_ptr(), sub.as_mut_ptr());
                    if (self.lib.iter_get_arg_type)(sub.as_mut_ptr()) == DBUS_TYPE_BOOLEAN {
                        (self.lib.iter_get_basic)(sub.as_mut_ptr(), (&raw mut val).cast());
                        found = true;
                    }
                }
                (self.lib.message_unref)(reply);
                found
            };
            if ok {
                return Some(val != 0);
            }
        }
        let reply = self.call(c"org.kde.kdeconnect.daemon", path, iface, fallback_method, |_, _| {})?;
        let mut it = DbusBuf::<24>::zeroed();
        let mut val: u32 = 0;
        unsafe {
            let ok = (self.lib.iter_init)(reply, it.as_mut_ptr()) != 0 && (self.lib.iter_get_arg_type)(it.as_mut_ptr()) == DBUS_TYPE_BOOLEAN;
            if ok {
                (self.lib.iter_get_basic)(it.as_mut_ptr(), (&raw mut val).cast());
            }
            (self.lib.message_unref)(reply);
            ok.then_some(val != 0)
        }
    }
}

impl Drop for Conn<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.lib.connection_close)(self.raw);
            (self.lib.connection_unref)(self.raw);
        }
    }
}

/// Lists paired KDE Connect devices with live battery percentage and charging state when reachable.
pub fn devices() -> Vec<LinkedPhone> {
    if !daemon_running() {
        return vec![];
    }
    let Some(lib) = load_libdbus() else {
        return vec![];
    };
    let Some(conn) = Conn::open(lib) else {
        return vec![];
    };
    let paired = conn.device_names(false, true);
    if paired.is_empty() {
        return vec![];
    }
    let reachable: HashSet<String> = conn.device_names(true, true).into_iter().map(|(id, _)| id).collect();
    let mut out = Vec::with_capacity(paired.len());
    for (id, name) in paired {
        let is_reachable = reachable.contains(&id);
        let (battery, charging) = if is_reachable {
            let path_str = format!("/modules/kdeconnect/devices/{id}/battery");
            if let Ok(path) = CString::new(path_str) {
                let b = conn.read_i32_prop(&path, c"org.kde.kdeconnect.device.battery", c"charge", c"charge").and_then(|v| (0..=100).contains(&v).then_some(v as u8));
                let ch = conn.read_bool_prop(&path, c"org.kde.kdeconnect.device.battery", c"isCharging", c"isCharging").unwrap_or(false);
                (b, ch)
            } else {
                (None, false)
            }
        } else {
            (None, false)
        };
        out.push(LinkedPhone {
            id,
            name,
            model: String::new(),
            os: "KDE Connect".into(),
            connected: is_reachable,
            sync_folder: None,
            battery,
            charging,
        });
    }
    out
}
