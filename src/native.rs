//! Win32: процессы, системные счётчики, shell-действия, хоткей, автозагрузка.
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, FILETIME, HANDLE, HWND, LPARAM, TRUE};
use windows::Win32::Storage::FileSystem::{CreateFileW, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE};
use windows::Win32::System::Diagnostics::Debug::{MiniDumpWriteDump, MiniDumpNormal};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::SystemInformation::{GetSystemInfo, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO};
use windows::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SUSPEND_RESUME, PROCESS_TERMINATE, PROCESS_VM_READ,
};
use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteExW, ShellExecuteW, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
    SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
};

// ---- прямые extern'ы там, где сигнатуры стабильны десятилетиями ----
#[repr(C)] #[derive(Default, Clone, Copy)]
pub struct IoCounters { pub reads: u64, pub writes: u64, pub others: u64, pub read_b: u64, pub write_b: u64, pub other_b: u64 }
#[repr(C)] #[derive(Default)]
pub struct ProcMem { pub cb: u32, pub faults: u32, pub peak_ws: usize, pub ws: usize, pub q_peak_paged: usize, pub q_paged: usize, pub q_peak_np: usize, pub q_np: usize, pub pagefile: usize, pub peak_pagefile: usize }
#[repr(C)] #[derive(Default, Clone, Copy)]
struct CoreTimes { idle: i64, kernel: i64, user: i64, dpc: i64, intr: i64, intr_count: u32 }

#[link(name = "ntdll")]
extern "system" {
    fn NtSuspendProcess(h: HANDLE) -> i32;
    fn NtResumeProcess(h: HANDLE) -> i32;
    fn NtQuerySystemInformation(cls: u32, buf: *mut c_void, len: u32, ret: *mut u32) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetProcessIoCounters(h: HANDLE, io: *mut IoCounters) -> BOOL;
    fn GetProcessHandleCount(h: HANDLE, n: *mut u32) -> BOOL;
    fn K32GetProcessMemoryInfo(h: HANDLE, m: *mut ProcMem, cb: u32) -> BOOL;
    fn SetPriorityClass(h: HANDLE, cls: u32) -> BOOL;
    fn GetPriorityClass(h: HANDLE) -> u32;
    fn SetProcessAffinityMask(h: HANDLE, mask: usize) -> BOOL;
    fn GetProcessAffinityMask(h: HANDLE, p: *mut usize, s: *mut usize) -> BOOL;
    fn FindWindowW(cls: PCWSTR, title: PCWSTR) -> HWND;
}

pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }
pub fn pwstr(p: PWSTR) -> String { unsafe { if p.is_null() { return String::new(); } let mut n = 0; while *p.0.add(n) != 0 { n += 1; } String::from_utf16_lossy(std::slice::from_raw_parts(p.0, n)) } }
pub fn u16z(b: &[u16]) -> String { let n = b.iter().position(|&c| c == 0).unwrap_or(b.len()); String::from_utf16_lossy(&b[..n]) }
fn ft(f: FILETIME) -> u64 { ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64 }
pub fn is_admin() -> bool { unsafe { IsUserAnAdmin().as_bool() } }
pub unsafe fn find_window(title: &str) -> windows::core::Result<HWND> { Ok(FindWindowW(PCWSTR::null(), PCWSTR(wide(title).as_ptr()))) }

// ---------- Процессы ----------
pub struct Entry { pub pid: u32, pub ppid: u32, pub name: String, pub threads: u32 }

pub fn proc_snapshot() -> Vec<Entry> {
    let mut out = Vec::with_capacity(400);
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(h, &mut e).is_ok() {
            loop {
                out.push(Entry { pid: e.th32ProcessID, ppid: e.th32ParentProcessID, name: u16z(&e.szExeFile), threads: e.cntThreads });
                if Process32NextW(h, &mut e).is_err() { break; }
            }
        }
        let _ = CloseHandle(h);
    }
    out
}

struct Cached { creation: u64, h: HANDLE, path: String, prev_cpu: u64, prev_io: u64, prev_t: std::time::Instant }
pub struct ProcCache { map: HashMap<u32, Cached>, pub cores: u32 }

pub struct Metrics { pub cpu: f32, pub mem: u64, pub disk: f32, pub io_r: u64, pub io_w: u64, pub handles: u32, pub prio: u32, pub path: String, pub creation: u64 }

impl ProcCache {
    pub fn new() -> Self {
        let cores = unsafe { let mut si: SYSTEM_INFO = std::mem::zeroed(); GetSystemInfo(&mut si); si.dwNumberOfProcessors.max(1) };
        Self { map: HashMap::new(), cores }
    }
    pub fn creation(&self, pid: u32) -> Option<u64> { self.map.get(&pid).map(|c| c.creation) }

    pub fn metrics(&mut self, pid: u32, now: std::time::Instant) -> Option<Metrics> {
        unsafe {
            if !self.map.contains_key(&pid) {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid).ok()?;
                let mut cr: FILETIME = std::mem::zeroed(); let mut ex = cr; let mut k = cr; let mut u = cr;
                if GetProcessTimes(h, &mut cr, &mut ex, &mut k, &mut u).is_err() { let _ = CloseHandle(h); return None; }
                let mut buf = [0u16; 1024]; let mut len = buf.len() as u32;
                let path = if QueryFullProcessImageNameW(h, windows::Win32::System::Threading::PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len).is_ok() { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() };
                self.map.insert(pid, Cached { creation: ft(cr), h, path, prev_cpu: ft(k) + ft(u), prev_io: 0, prev_t: now });
            }
            let c = self.map.get_mut(&pid)?;
            let mut cr: FILETIME = std::mem::zeroed(); let mut ex = cr; let mut k = cr; let mut u = cr;
            if GetProcessTimes(c.h, &mut cr, &mut ex, &mut k, &mut u).is_err() { return None; }
            if ft(cr) != c.creation { return None; } // PID переиспользован
            let dt100 = (now.duration_since(c.prev_t).as_nanos() / 100).max(1) as f64;
            let cpu_now = ft(k) + ft(u);
            let cpu = ((cpu_now.saturating_sub(c.prev_cpu)) as f64 / (dt100 * self.cores as f64) * 100.0).clamp(0.0, 100.0) as f32;
            c.prev_cpu = cpu_now;
            let mut io: IoCounters = std::mem::zeroed();
            GetProcessIoCounters(c.h, &mut io);
            let io_sum = io.read_b + io.write_b;
            let disk = ((io_sum.saturating_sub(c.prev_io)) as f64 / dt100 * 1e7) as f32;
            c.prev_io = io_sum; c.prev_t = now;
            let mut m: ProcMem = std::mem::zeroed(); m.cb = std::mem::size_of::<ProcMem>() as u32;
            K32GetProcessMemoryInfo(c.h, &mut m, m.cb);
            let mut hc = 0u32; GetProcessHandleCount(c.h, &mut hc);
            Some(Metrics { cpu, mem: m.ws as u64, disk, io_r: io.read_b, io_w: io.write_b, handles: hc, prio: GetPriorityClass(c.h), path: c.path.clone(), creation: c.creation })
        }
    }
    pub fn retain(&mut self, alive: &HashSet<u32>) {
        self.map.retain(|pid, c| { if alive.contains(pid) { true } else { unsafe { let _ = CloseHandle(c.h); } false } });
    }
}

fn with_rights<T>(pid: u32, rights: u32, f: impl FnOnce(HANDLE) -> Result<T, String>) -> Result<T, String> {
    unsafe {
        let h = OpenProcess(windows::Win32::System::Threading::PROCESS_ACCESS_RIGHTS(rights), false, pid)
            .map_err(|e| format!("OpenProcess(PID {}): {} (код {})", pid, e, e.code().0))?;
        let result = f(h);
        let _ = CloseHandle(h);
        result
    }
}
pub fn terminate(pid: u32) -> Result<(), String> {
    with_rights(pid, PROCESS_TERMINATE.0, |h| unsafe {
        TerminateProcess(h, 1).map_err(|e| format!("TerminateProcess(PID {}): {} (код {})", pid, e, e.code().0))
    })
}
pub fn suspend(pid: u32) -> Result<(), String> {
    with_rights(pid, PROCESS_SUSPEND_RESUME.0, |h| unsafe {
        let status = NtSuspendProcess(h);
        if status >= 0 { Ok(()) } else { Err(format!("NtSuspendProcess(PID {}): NTSTATUS 0x{:08X}", pid, status as u32)) }
    })
}
pub fn resume(pid: u32) -> Result<(), String> {
    with_rights(pid, PROCESS_SUSPEND_RESUME.0, |h| unsafe {
        let status = NtResumeProcess(h);
        if status >= 0 { Ok(()) } else { Err(format!("NtResumeProcess(PID {}): NTSTATUS 0x{:08X}", pid, status as u32)) }
    })
}
pub fn set_priority(pid: u32, cls: u32) -> Result<(), String> {
    with_rights(pid, 0x0200, |h| unsafe {
        if SetPriorityClass(h, cls).as_bool() { Ok(()) } else {
            let e = windows::Win32::Foundation::GetLastError();
            Err(format!("SetPriorityClass(PID {}): Win32 ошибка {}", pid, e.0))
        }
    })
}

pub fn get_affinity(pid: u32) -> Option<(usize, usize)> {
    with_rights(pid, 0x0400, |h| unsafe { let (mut p, mut s) = (0usize, 0usize); if GetProcessAffinityMask(h, &mut p, &mut s).as_bool() { Ok((p, s)) } else { Err("GetProcessAffinityMask завершился ошибкой".into()) } }).ok()
}
pub fn set_affinity(pid: u32, mask: usize) -> Result<(), String> {
    with_rights(pid, 0x0200, |h| unsafe {
        if SetProcessAffinityMask(h, mask).as_bool() { Ok(()) } else {
            let e = windows::Win32::Foundation::GetLastError();
            Err(format!("SetProcessAffinityMask(PID {}): Win32 ошибка {}", pid, e.0))
        }
    })
}

pub fn write_dump(pid: u32, name: &str) -> Result<String, String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid).map_err(|e| format!("Не удалось открыть процесс (нужен админ?): {e}"))?;
        let path = std::env::temp_dir().join(format!("{}_{}.dmp", name.trim_end_matches(".exe"), pid));
        let ph = wide(&path.to_string_lossy());
        let f = CreateFileW(PCWSTR(ph.as_ptr()), 0x40000000, FILE_SHARE_MODE(0), None, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, None)
            .map_err(|e| format!("Не удалось создать файл: {e}"))?;
        let r = MiniDumpWriteDump(h, pid, f, MiniDumpNormal, None, None, None);
        let _ = CloseHandle(f); let _ = CloseHandle(h);
        r.map(|_| path.to_string_lossy().to_string()).map_err(|_| "MiniDumpWriteDump: отказано в доступе".to_string())
    }
}

/// Завершение дерева по согласованному снимку PID/PPID.
pub fn kill_tree(root: u32, entries: &[Entry]) -> (usize, Vec<String>) {
    // Строим дерево по одному атомарному снимку Toolhelp. Не зависим от ProcCache:
    // защищённые процессы часто не удаётся открыть для чтения метрик, но их PID/PPID доступны.
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let alive: HashSet<u32> = entries.iter().map(|e| e.pid).collect();
    for e in entries {
        if alive.contains(&e.ppid) { children.entry(e.ppid).or_default().push(e.pid); }
    }
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![(root, false)];
    while let Some((pid, expanded)) = stack.pop() {
        if expanded { order.push(pid); continue; }
        if !seen.insert(pid) { continue; }
        stack.push((pid, true));
        if let Some(ch) = children.get(&pid) {
            for child in ch { stack.push((*child, false)); }
        }
    }
    let mut succeeded = 0;
    let mut errors = Vec::new();
    for pid in order {
        match terminate(pid) {
            Ok(()) => succeeded += 1,
            Err(e) => errors.push(e),
        }
    }
    (succeeded, errors)
}

// ---------- Система ----------
pub struct SysCpu { prev: (u64, u64), prev_cores: Vec<CoreTimes> }
impl SysCpu {
    pub fn new() -> Self { Self { prev: (0, 0), prev_cores: Vec::new() } }
    pub fn sample(&mut self, ncores: u32) -> (f32, Vec<f32>) {
        unsafe {
            let (mut i, mut k, mut u): (FILETIME, FILETIME, FILETIME) = std::mem::zeroed();
            let total = if GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)).is_ok() {
                let (idle, busy) = (ft(i), ft(k) + ft(u));
                let d = (idle.saturating_sub(self.prev.0), busy.saturating_sub(self.prev.1));
                self.prev = (idle, busy);
                if d.1 > 0 { (100.0 * (1.0 - d.0 as f64 / d.1 as f64)).clamp(0.0, 100.0) as f32 } else { 0.0 }
            } else { 0.0 };
            let n = ncores as usize;
            let mut buf: Vec<CoreTimes> = vec![CoreTimes::default(); n];
            let st = NtQuerySystemInformation(8, buf.as_mut_ptr() as *mut c_void, (n * std::mem::size_of::<CoreTimes>()) as u32, std::ptr::null_mut());
            let mut per = vec![0.0f32; n];
            if st >= 0 {
                if self.prev_cores.len() == n {
                    for j in 0..n {
                        let dk = buf[j].kernel.saturating_sub(self.prev_cores[j].kernel);
                        let di = buf[j].idle.saturating_sub(self.prev_cores[j].idle);
                        if dk > 0 { per[j] = (100.0 * (1.0 - di as f64 / dk as f64)).clamp(0.0, 100.0) as f32; }
                    }
                }
                self.prev_cores = buf;
            }
            (total, per)
        }
    }
}

pub fn memory() -> (u64, u64, u64, u64, u64) {
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed(); m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m).is_ok() { (m.ullTotalPhys, m.ullAvailPhys, m.ullTotalPageFile, m.ullAvailPageFile, m.ullTotalPhys - m.ullAvailPhys) } else { (0, 0, 0, 0, 0) }
    }
}
pub fn uptime() -> u64 { unsafe { GetTickCount64() / 1000 } }
pub fn cpu_mhz() -> u32 {
    use windows::Win32::System::Registry::*;
    unsafe {
        let mut h = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"), 0, KEY_READ, &mut h) == windows::Win32::Foundation::ERROR_SUCCESS {
            let (mut v, mut ty, mut len) = (0u32, windows::Win32::System::Registry::REG_VALUE_TYPE(0), 4u32);
            let name = wide("~MHz");
            RegQueryValueExW(h, PCWSTR(name.as_ptr()), None, Some(&mut ty), Some(&mut v as *mut u32 as *mut u8), Some(&mut len));
            let _ = RegCloseKey(h); v
        } else { 0 }
    }
}

pub struct NetState { prev: HashMap<u64, (u64, u64)>, prev_t: std::time::Instant }
impl NetState {
    pub fn new() -> Self { Self { prev: HashMap::new(), prev_t: std::time::Instant::now() } }
    pub fn sample(&mut self) -> (f32, f32, Vec<crate::model::Adapter>) {
        use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
        use crate::model::Adapter;
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        let mut adapters = Vec::new();
        let (mut ins, mut outs) = (0u64, 0u64);
        unsafe {
            if GetIfTable2(&mut table).0 != 0 || table.is_null() { return (0.0, 0.0, adapters); }
            let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
            let now = std::time::Instant::now();
            let dt = now.duration_since(self.prev_t).as_secs_f64().max(0.001);
            let (mut s, mut r) = (0u64, 0u64);
            for row in rows {
                if row.OperStatus.0 != 1 || row.Type == 24 { continue; } // up, не loopback
                ins += row.InOctets; outs += row.OutOctets;
                if let Some((pi, po)) = self.prev.get(&row.InterfaceLuid.Value) {
                    r += row.InOctets.saturating_sub(*pi); s += row.OutOctets.saturating_sub(*po);
                }
                self.prev.insert(row.InterfaceLuid.Value, (row.InOctets, row.OutOctets));
                adapters.push(Adapter { name: u16z(&row.Alias), speed: row.TransmitLinkSpeed, up: true });
            }
            self.prev_t = now;
            FreeMibTable(table as *const c_void);
            ((s as f64 / dt) as f32, (r as f64 / dt) as f32, adapters)
        }
    }
}

pub fn visible_window_pids() -> HashSet<u32> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let set = &mut *(lp.0 as *mut HashSet<u32>);
        if IsWindowVisible(h).as_bool() && GetWindowTextLengthW(h) > 0 {
            let mut pid = 0; GetWindowThreadProcessId(h, Some(&mut pid)); set.insert(pid);
        }
        TRUE
    }
    let mut set = HashSet::new();
    unsafe { let _ = EnumWindows(Some(cb), LPARAM(&mut set as *mut _ as isize)); }
    set
}
pub fn foreground_pid() -> u32 { unsafe { let mut pid = 0; GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)); pid } }

pub fn switch_to(pid: u32) -> bool {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let (pid, found) = &mut *(lp.0 as *mut (u32, HWND));
        let mut p = 0; GetWindowThreadProcessId(h, Some(&mut p));
        if p == *pid && IsWindowVisible(h).as_bool() && GetWindowTextLengthW(h) > 0 { *found = h; return BOOL(0); }
        TRUE
    }
    let mut st = (pid, HWND::default());
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut st as *mut _ as isize));
        if st.1 != HWND::default() { let _ = ShowWindow(st.1, SW_RESTORE); SetForegroundWindow(st.1).as_bool() } else { false }
    }
}

// ---------- Shell ----------
pub fn open_location(path: &str) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path)).spawn();
}
pub fn properties(path: &str) {
    unsafe {
        let f = wide(path); let v = wide("properties");
        let mut si: SHELLEXECUTEINFOW = std::mem::zeroed();
        si.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        si.fMask = SEE_MASK_INVOKEIDLIST; si.lpVerb = PCWSTR(v.as_ptr()); si.lpFile = PCWSTR(f.as_ptr()); si.nShow = SW_SHOW.0;
        let _ = ShellExecuteExW(&mut si);
    }
}
pub fn open_url(url: &str) { unsafe { let u = wide(url); ShellExecuteW(HWND::default(), w!("open"), PCWSTR(u.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOW); } }
pub fn search_online(name: &str) { open_url(&format!("https://www.google.com/search?q={}+process+windows", name.replace(' ', "+"))); }
pub fn run_task(cmd: &str, admin: bool) -> bool {
    let cmd = cmd.trim(); if cmd.is_empty() { return false; }
    let (file, params) = if let Some(rest) = cmd.strip_prefix('"') {
        match rest.split_once('"') { Some((f, p)) => (f.to_string(), p.trim().to_string()), None => (rest.to_string(), String::new()) }
    } else { match cmd.split_once(' ') { Some((f, p)) => (f.to_string(), p.to_string()), None => (cmd.to_string(), String::new()) } };
    unsafe {
        let f = wide(&file); let p = wide(&params);
        let verb = if admin { w!("runas") } else { w!("open") };
        let r = ShellExecuteW(HWND::default(), verb, PCWSTR(f.as_ptr()),
            if params.is_empty() { PCWSTR::null() } else { PCWSTR(p.as_ptr()) }, PCWSTR::null(), SW_SHOW);
        r.0 as isize > 32
    }
}
pub fn restart_as_admin() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false; };
    let e = wide(&exe.to_string_lossy());
    let args = wide("--elevated-restart");
    unsafe {
        let result = ShellExecuteW(
            HWND::default(),
            w!("runas"),
            PCWSTR(e.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_SHOW,
        );
        result.0 as isize > 32
    }
}

// ---------- Глобальный хоткей ----------
#[derive(Debug)] pub enum HotkeyEvent { ToggleMain, ToggleOverlay }
pub fn spawn_hotkey(initial: crate::model::HotkeyCfg, tx: std::sync::mpsc::Sender<HotkeyEvent>) -> std::sync::mpsc::Sender<crate::model::HotkeyCfg> {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY};
    let (cfg_tx, cfg_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut cur = initial; let mut registered = false;
        let vk = |k: &str| -> u32 {
            if let Some(n) = k.strip_prefix('F') { if let Ok(n) = n.parse::<u32>() { if (1..=12).contains(&n) { return 0x6F + n; } } }
            k.chars().next().map(|c| c.to_ascii_uppercase() as u32).unwrap_or('M' as u32)
        };
        loop {
            while let Ok(n) = cfg_rx.try_recv() { cur = n; if registered { unsafe { let _ = UnregisterHotKey(None, 1); } registered = false; } }
            if !registered {
                let mut m = HOT_KEY_MODIFIERS(0x4000); // NOREPEAT
                if cur.ctrl { m |= MOD_CONTROL; } if cur.alt { m |= MOD_ALT; } if cur.shift { m |= MOD_SHIFT; } if cur.win { m |= MOD_WIN; }
                unsafe {
                    registered = RegisterHotKey(None, 1, m, vk(&cur.key)).is_ok();
                    let _ = RegisterHotKey(None, 2, MOD_CONTROL | MOD_ALT | HOT_KEY_MODIFIERS(0x4000), 'O' as u32);
                }
            }
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_HOTKEY {
                        let _ = tx.send(if msg.wParam.0 == 1 { HotkeyEvent::ToggleMain } else { HotkeyEvent::ToggleOverlay });
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    });
    cfg_tx
}

// ---------- Автозагрузка ----------
#[derive(Clone)]
pub struct StartupItem { pub name: String, pub cmd: String, pub loc: String, pub enabled: bool, pub hive: u32, pub key: String }
pub fn startup_list() -> Vec<StartupItem> {
    use windows::Win32::System::Registry::*;
    let mut out = Vec::new();
    let keys = [
        (0u32, HKEY_CURRENT_USER, "HKCU", "Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
        (1u32, HKEY_LOCAL_MACHINE, "HKLM", "Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
        (1u32, HKEY_LOCAL_MACHINE, "HKLM", "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run"),
    ];
    unsafe {
        for (hive_id, hive, tag, key) in keys {
            let kw = wide(key); let mut h = HKEY::default();
            if RegOpenKeyExW(hive, PCWSTR(kw.as_ptr()), 0, KEY_READ, &mut h) != windows::Win32::Foundation::ERROR_SUCCESS { continue; }
            let appr_key = wide(&format!("{}\\Explorer\\StartupApproved\\Run", key));
            let mut ah = HKEY::default();
            let has_appr = RegOpenKeyExW(hive, PCWSTR(appr_key.as_ptr()), 0, KEY_READ, &mut ah) == windows::Win32::Foundation::ERROR_SUCCESS;
            let mut i = 0u32;
            loop {
                let mut name = [0u16; 512]; let mut nl = name.len() as u32;
                let mut data = [0u8; 4096]; let mut dl = data.len() as u32; let mut ty = 0u32;
                if RegEnumValueW(h, i, PWSTR(name.as_mut_ptr()), &mut nl, None, Some(&mut ty as *mut u32), Some(data.as_mut_ptr()), Some(&mut dl)) != windows::Win32::Foundation::ERROR_SUCCESS { break; }
                i += 1;
                if ty != 1 && ty != 2 { continue; }
                let nm = String::from_utf16_lossy(&name[..nl as usize]);
                let cmd = u16z(&data[..dl as usize / 2].chunks(2).map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect::<Vec<u16>>());
                let mut enabled = true;
                if has_appr {
                    let nw = wide(&nm); let mut ab = [0u8; 12]; let mut al = 12u32;
                    if RegQueryValueExW(ah, PCWSTR(nw.as_ptr()), None, None, Some(ab.as_mut_ptr()), Some(&mut al)) == windows::Win32::Foundation::ERROR_SUCCESS {
                        enabled = ab[0] != 0x03;
                    }
                }
                out.push(StartupItem { name: nm, cmd, loc: format!("{}\\…\\Run", tag), enabled, hive: hive_id, key: key.into() });
            }
            let _ = RegCloseKey(h); if has_appr { let _ = RegCloseKey(ah); }
        }
    }
    out
}
pub fn startup_toggle(it: &StartupItem, enable: bool) -> bool {
    use windows::Win32::System::Registry::*;
    unsafe {
        let hive = if it.hive == 0 { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE };
        let kw = wide(&format!("{}\\Explorer\\StartupApproved\\Run", it.key));
        let mut h = HKEY::default();
        if RegCreateKeyExW(hive, PCWSTR(kw.as_ptr()), 0, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut h, None) != windows::Win32::Foundation::ERROR_SUCCESS { return false; }
        let nw = wide(&it.name);
        let data = [if enable { 2u8 } else { 3u8 }, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let r = RegSetValueExW(h, PCWSTR(nw.as_ptr()), 0, REG_BINARY, Some(&data));
        let _ = RegCloseKey(h);
        r == windows::Win32::Foundation::ERROR_SUCCESS
    }
}
pub fn startup_delete(it: &StartupItem) -> bool {
    use windows::Win32::System::Registry::*;
    unsafe {
        let hive = if it.hive == 0 { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE };
        let kw = wide(&it.key); let mut h = HKEY::default();
        if RegOpenKeyExW(hive, PCWSTR(kw.as_ptr()), 0, KEY_SET_VALUE, &mut h) != windows::Win32::Foundation::ERROR_SUCCESS { return false; }
        let nw = wide(&it.name);
        let r = RegDeleteValueW(h, PCWSTR(nw.as_ptr()));
        let _ = RegCloseKey(h);
        r == windows::Win32::Foundation::ERROR_SUCCESS
    }
}