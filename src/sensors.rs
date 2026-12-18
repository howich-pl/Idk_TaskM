//! Температуры: NVMe SMART (IOCTL), HWiNFO shared memory, NVML (NVIDIA).
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, BOOL};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES};
use windows::Win32::System::IO::DeviceIoControl;
use crate::model::{DriveInfo, NvGpu, Sensor};
use crate::native::wide;

const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D1400;
const IOCTL_DISK_PERFORMANCE: u32 = 0x00070020;
const IOCTL_DISK_GET_LENGTH_INFO: u32 = 0x0007405C;

#[repr(C)] struct StorageQuery { prop: u32, qtype: u32, extra: [u8; 4] }
#[repr(C)] struct ProtoSpec { proto: u32, dtype: u32, req: u32, sub: u32, off: u32, len: u32, ret: u32, sub2: u32, sub3: u32, sub4: u32 }
#[repr(C)] #[derive(Default)] struct DiskPerf { read: i64, write: i64, rt: i64, wt: i64, idle: i64, rc: u32, wc: u32, qd: u32, sc: u32, qt: i64, dev: u32, mgr: [u16; 8] }

pub struct Drive { pub info: DriveInfo, h: HANDLE, nvme: bool, prev: DiskPerf, prev_t: std::time::Instant }

pub fn open_drives() -> Vec<Drive> {
    let mut out = Vec::new();
    unsafe {
        for i in 0..16u32 {
            let p = wide(&format!("\\\\.\\PhysicalDrive{}", i));
            let Ok(h) = CreateFileW(PCWSTR(p.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) else { continue };
            // модель + шина
            let mut buf = [0u8; 1024];
            let q = StorageQuery { prop: 0, qtype: 0, extra: [0; 4] };
            let mut ret = 0u32;
            let mut model = format!("Диск {}", i); let mut bus = "Другой".to_string(); let mut nvme = false;
            if DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, Some(&q as *const _ as *const c_void), 12, Some(buf.as_mut_ptr() as *mut c_void), buf.len() as u32, Some(&mut ret), None).is_ok() {
                let product_off = u32::from_le_bytes(buf[16..20].try_into().unwrap()) as usize;
                let bus_type = u32::from_le_bytes(buf[28..32].try_into().unwrap());
                if product_off > 0 && product_off < buf.len() {
                    let s = &buf[product_off..]; let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                    let m = String::from_utf8_lossy(&s[..n]).trim().to_string();
                    if !m.is_empty() { model = m; }
                }
                (bus, nvme) = match bus_type { 17 => ("NVMe".to_string(), true), 11 => ("SATA".into(), false), 7 => ("USB".into(), false), 10 => ("RAID".into(), false), _ => ("Другой".into(), false) };
            }
            let mut size = 0i64; let mut r2 = 0u32;
            let _ = DeviceIoControl(h, IOCTL_DISK_GET_LENGTH_INFO, None, 0, Some(&mut size as *mut i64 as *mut c_void), 8, Some(&mut r2), None);
            out.push(Drive { info: DriveInfo { index: i, model, bus, size: size.max(0) as u64, ..Default::default() }, h, nvme, prev: DiskPerf::default(), prev_t: std::time::Instant::now() });
        }
    }
    out
}

pub fn sample_drives(drives: &mut [Drive]) {
    unsafe {
        let now = std::time::Instant::now();
        for d in drives.iter_mut() {
            let dt = now.duration_since(d.prev_t).as_secs_f64().max(0.001);
            let dt100 = dt * 1e7;
            let mut perf = DiskPerf::default(); let mut ret = 0u32;
            if DeviceIoControl(d.h, IOCTL_DISK_PERFORMANCE, None, 0, Some(&mut perf as *mut _ as *mut c_void), std::mem::size_of::<DiskPerf>() as u32, Some(&mut ret), None).is_ok() {
                d.info.read = ((perf.read.saturating_sub(d.prev.read)) as f64 / dt) as f32;
                d.info.write = ((perf.write.saturating_sub(d.prev.write)) as f64 / dt) as f32;
                let di = perf.idle.saturating_sub(d.prev.idle) as f64;
                d.info.active = (100.0 * (1.0 - di / dt100)).clamp(0.0, 100.0) as f32;
                d.prev = perf;
            }
            d.prev_t = now;
            if d.nvme {
                // SMART/Health log page 0x02: температура в Кельвинах, байты 1-2
                let mut buf = [0u8; 564];
                let q = StorageQuery { prop: 50, qtype: 0, extra: [0; 4] }; // ProtocolSpecificProperty
                let ps = ProtoSpec { proto: 3, dtype: 2, req: 2, sub: 0, off: 40, len: 512, ret: 0, sub2: 0, sub3: 0, sub4: 0 };
                std::ptr::copy_nonoverlapping(&q as *const _ as *const u8, buf.as_mut_ptr(), 12);
                std::ptr::copy_nonoverlapping(&ps as *const _ as *const u8, buf.as_mut_ptr().add(12), 40);
                let mut r = 0u32;
                if DeviceIoControl(d.h, IOCTL_STORAGE_QUERY_PROPERTY, Some(buf.as_ptr() as *const c_void), buf.len() as u32, Some(buf.as_mut_ptr() as *mut c_void), buf.len() as u32, Some(&mut r), None).is_ok() {
                    // Output is STORAGE_PROTOCOL_DATA_DESCRIPTOR: 8-byte descriptor
                    // header followed by STORAGE_PROTOCOL_SPECIFIC_DATA. The
                    // ProtocolDataOffset is relative to that protocol structure.
                    let protocol_struct = 8usize;
                    let offset_field = protocol_struct + 16;
                    if r as usize >= offset_field + 4 {
                        let data_offset = u32::from_le_bytes(buf[offset_field..offset_field + 4].try_into().unwrap()) as usize;
                        let temp_at = protocol_struct.saturating_add(data_offset).saturating_add(1);
                        if temp_at + 1 < r as usize && temp_at + 1 < buf.len() {
                            let kelvin = u16::from_le_bytes([buf[temp_at], buf[temp_at + 1]]);
                            if (200..=500).contains(&kelvin) {
                                d.info.temp = Some(kelvin as f32 - 273.15);
                            }
                        }
                    }
                }
            }
            crate::model::push_hist(&mut d.info.hist_r, d.info.read / 1048576.0);
            crate::model::push_hist(&mut d.info.hist_w, d.info.write / 1048576.0);
        }
    }
}
pub fn close_drives(drives: &mut Vec<Drive>) { for d in drives.drain(..) { unsafe { let _ = CloseHandle(d.h); } } }

// ---------- HWiNFO shared memory ----------
#[link(name = "kernel32")]
extern "system" {
    fn OpenFileMappingW(access: u32, inherit: BOOL, name: PCWSTR) -> HANDLE;
    fn MapViewOfFile(h: HANDLE, access: u32, hi: u32, lo: u32, size: usize) -> *mut c_void;
    fn UnmapViewOfFile(p: *const c_void) -> BOOL;
}
#[repr(C)] struct HwHeader { sig: u32, ver: u32, rev: u32, poll: i64, s_sec: u32, s_elem: u32, s_off: u32, s_cnt: u32, r_sec: u32, r_elem: u32, r_off: u32, r_cnt: u32 }

pub struct HwInfo { map: *mut u8, h: HANDLE }
unsafe impl Send for HwInfo {}
impl HwInfo {
    pub fn try_open() -> Option<Self> {
        unsafe {
            let name = wide("Global\\HWiNFO_SENS_SM2");
            let h = OpenFileMappingW(0x0004, BOOL(0), PCWSTR(name.as_ptr()));
            if h.0.is_null() { return None; }
            let p = MapViewOfFile(h, 0x0004, 0, 0, 0) as *mut u8;
            if p.is_null() { let _ = CloseHandle(h); return None; }
            let hdr = &*(p as *const HwHeader);
            if hdr.sig != 0x4E695748 || hdr.ver < 2 { let _ = UnmapViewOfFile(p as *const c_void); let _ = CloseHandle(h); return None; }
            Some(Self { map: p, h })
        }
    }
    pub fn read(&self) -> Vec<Sensor> {
        let mut out = Vec::new();
        unsafe {
            let hdr = &*(self.map as *const HwHeader);
            let cstr = |p: *const u8, max: usize| -> String {
                let s = std::slice::from_raw_parts(p, max);
                let n = s.iter().position(|&c| c == 0).unwrap_or(max);
                String::from_utf8_lossy(&s[..n]).trim().to_string()
            };
            for i in 0..hdr.r_cnt as usize {
                let e = self.map.add(hdr.r_off as usize + i * hdr.r_elem as usize);
                let unit0 = *e.add(268);
                if unit0 != 0xB0 { continue; } // '°' -> температура
                let label = cstr(e.add(12), 128);
                let label_u = cstr(e.add(140), 128);
                let label = if label_u.is_empty() { label } else { label_u };
                let value = *(e.add(hdr.r_elem as usize - 32) as *const f64) as f32;
                if !value.is_finite() || value < -50.0 || value > 150.0 { continue; }
                let si = *(e as *const u32) as usize;
                let sname = if si < hdr.s_cnt as usize {
                    cstr(self.map.add(hdr.s_off as usize + si * hdr.s_elem as usize + 8), 128)
                } else { String::new() };
                let l = (label.clone() + " " + &sname).to_lowercase();
                let group = if l.contains("cpu") || l.contains("tctl") || l.contains("package") || l.contains("ccd") || l.contains("core") { "CPU" }
                    else if l.contains("gpu") || l.contains("radeon") || l.contains("geforce") || l.contains("hot spot") { "GPU" }
                    else if l.contains("drive") || l.contains("ssd") || l.contains("nvme") || l.contains("hdd") || l.contains("990") { "Диски" }
                    else { "Система" };
                out.push(Sensor { group: group.into(), label: format!("{} — {}", sname, label), value, source: "HWiNFO".into() });
            }
        }
        out
    }
}
impl Drop for HwInfo { fn drop(&mut self) { unsafe { let _ = UnmapViewOfFile(self.map as *const c_void); let _ = CloseHandle(self.h); } } }

pub fn pick_cpu_temp(sensors: &[Sensor]) -> Option<f32> {
    let cpu: Vec<&Sensor> = sensors.iter().filter(|s| s.group == "CPU").collect();
    for pat in ["tctl", "package", "cpu ("] { if let Some(s) = cpu.iter().find(|s| s.label.to_lowercase().contains(pat)) { return Some(s.value); } }
    cpu.first().map(|s| s.value)
}
pub fn pick_gpu_temp(sensors: &[Sensor]) -> Option<f32> {
    sensors.iter().filter(|s| s.group == "GPU").map(|s| s.value).reduce(f32::max)
}

// ---------- NVML ----------
pub fn spawn_nvml() -> Arc<Mutex<Vec<NvGpu>>> {
    let out = Arc::new(Mutex::new(Vec::new()));
    let o = out.clone();
    std::thread::spawn(move || {
        use nvml_wrapper::{enum_wrappers::device::TemperatureSensor, Nvml};
        let mut nvml = Nvml::init().ok();
        loop {
            if nvml.is_none() { nvml = Nvml::init().ok(); }
            if let Some(n) = &nvml {
                let mut gpus = Vec::new();
                let driver = n.sys_driver_version().unwrap_or_default();
                if let Ok(cnt) = n.device_count() {
                    for i in 0..cnt {
                        if let Ok(d) = n.device_by_index(i) {
                            gpus.push(NvGpu {
                                name: d.name().unwrap_or_else(|_| "NVIDIA GPU".into()),
                                temp: d.temperature(TemperatureSensor::Gpu).ok().map(|t| t as f32),
                                util: d.utilization_rates().map(|u| u.gpu as f32).unwrap_or(0.0),
                                vram_used: d.memory_info().map(|m| m.used).unwrap_or(0),
                                vram_total: d.memory_info().map(|m| m.total).unwrap_or(0),
                                driver: driver.clone(),
                            });
                        }
                    }
                }
                *o.lock().unwrap() = gpus;
            }
            std::thread::sleep(std::time::Duration::from_millis(1000));
        }
    });
    out
}