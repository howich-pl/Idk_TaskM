//! PDH: GPU Engine по процессам (как в оригинальном TM) + PhysicalDisk.
use std::collections::HashMap;
use windows::core::{w, PCWSTR};
use windows::Win32::System::Performance::*;

// PDH handles are opaque pointer-sized handles in the Windows PDH API.
type PdhQueryHandle = isize;
type PdhCounterHandle = isize;

pub struct Pdh { q: PdhQueryHandle, gpu: PdhCounterHandle, dr: PdhCounterHandle, dw: PdhCounterHandle, gpu_ok: bool }

impl Pdh {
    pub fn new() -> Self {
        unsafe {
            let mut q = 0isize;
            let mut gpu = 0isize; let mut dr = gpu; let mut dw = gpu;
            let ok = PdhOpenQueryW(PCWSTR::null(), 0, &mut q) == 0;
            let mut gpu_ok = false;
            if ok {
                gpu_ok = PdhAddEnglishCounterW(q, w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut gpu) == 0;
                PdhAddEnglishCounterW(q, w!("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec"), 0, &mut dr);
                PdhAddEnglishCounterW(q, w!("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec"), 0, &mut dw);
                PdhCollectQueryData(q); // прайминг
            }
            Self { q, gpu, dr, dw, gpu_ok }
        }
    }
    /// -> (по PID, по типам движков)
    pub fn sample(&mut self) -> (HashMap<u32, f32>, HashMap<String, f32>, f32, f32) {
        let mut per_pid: HashMap<u32, f32> = HashMap::new();
        let mut per_eng: HashMap<String, f32> = HashMap::new();
        unsafe {
            if PdhCollectQueryData(self.q) != 0 { return (per_pid, per_eng, 0.0, 0.0); }
            if self.gpu_ok {
                let (mut size, mut count) = (0u32, 0u32);
                let st = PdhGetFormattedCounterArrayW(self.gpu, PDH_FMT_DOUBLE, &mut size, &mut count, None);
                if st == 0x800007D2 && size > 0 {
                    let mut buf = vec![0u8; size as usize];
                    if PdhGetFormattedCounterArrayW(self.gpu, PDH_FMT_DOUBLE, &mut size, &mut count, Some(buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W)) == 0 {
                        let items = std::slice::from_raw_parts(buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W, count as usize);
                        let mut pid_eng: HashMap<(u32, String), f32> = HashMap::new();
                        for it in items {
                            if it.FmtValue.CStatus > 1 { continue; }
                            let v = it.FmtValue.Anonymous.doubleValue;
                            if !v.is_finite() || v <= 0.0 { continue; }
                            let name = crate::native::pwstr(it.szName);
                            let eng = name.rsplit("engtype_").next().unwrap_or("Other").to_string();
                            *per_eng.entry(eng.clone()).or_insert(0.0) += v as f32;
                            if let Some(rest) = name.strip_prefix("pid_") {
                                if let Ok(pid) = rest.split('_').next().unwrap_or("").parse::<u32>() {
                                    *pid_eng.entry((pid, eng)).or_insert(0.0) += v as f32;
                                }
                            }
                        }
                        for ((pid, _), v) in pid_eng { let e = per_pid.entry(pid).or_insert(0.0); *e = e.max(v.min(100.0)); }
                        for v in per_eng.values_mut() { *v = v.min(100.0); }
                    }
                }
            }
            let scalar = |c: PdhCounterHandle| -> f32 {
                let mut val: PDH_FMT_COUNTERVALUE = std::mem::zeroed();
                if PdhGetFormattedCounterValue(c, PDH_FMT_DOUBLE, None, &mut val) == 0 && val.CStatus <= 1 {
                    let v = val.Anonymous.doubleValue; if v.is_finite() && v > 0.0 { v as f32 } else { 0.0 }
                } else { 0.0 }
            };
            let (r, w_) = (scalar(self.dr), scalar(self.dw));
            (per_pid, per_eng, r, w_)
        }
    }
}