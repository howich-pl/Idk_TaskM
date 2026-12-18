//! Температуры: Windows Storage API / NVMe SMART, Windows WMI/ACPI, NVML (NVIDIA).
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES};
use windows::Win32::System::IO::DeviceIoControl;
use crate::model::{DriveInfo, NvGpu, Sensor};
use crate::native::wide;

const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D1400;
const IOCTL_DISK_PERFORMANCE: u32 = 0x00070020;
const IOCTL_DISK_GET_LENGTH_INFO: u32 = 0x0007405C;
const STORAGE_DEVICE_TEMPERATURE_PROPERTY: u32 = 52;
const STORAGE_DEVICE_PROTOCOL_SPECIFIC_PROPERTY: u32 = 50;
const NVME_LOG_PAGE_HEALTH_INFO: u32 = 2;
const STORAGE_QUERY_HEADER_SIZE: usize = 8;
const PROTOCOL_SPECIFIC_SIZE: usize = 40;
const NVME_HEALTH_LOG_SIZE: usize = 512;

#[repr(C)] struct StorageQuery { prop: u32, qtype: u32, extra: [u8; 4] }
#[repr(C)] struct ProtoSpec { proto: u32, dtype: u32, req: u32, sub: u32, off: u32, len: u32, ret: u32, sub2: u32, sub3: u32, sub4: u32 }
#[repr(C)] #[derive(Default)] struct DiskPerf { read: i64, write: i64, rt: i64, wt: i64, idle: i64, rc: u32, wc: u32, qd: u32, sc: u32, qt: i64, dev: u32, mgr: [u16; 8] }

pub struct Drive { pub info: DriveInfo, h: HANDLE, nvme: bool, prev: DiskPerf, prev_t: std::time::Instant }

pub fn open_drives() -> Vec<Drive> {
    let mut out = Vec::new();
    unsafe {
        for i in 0..16u32 {
            let p = wide(&format!("\\\\.\\PhysicalDrive{}", i));
            // Сначала открываем только на чтение; при отказе пробуем прежний
            // режим без запрошенного доступа, чтобы не терять сведения о диске.
            let h = CreateFileW(PCWSTR(p.as_ptr()), 0x8000_0000u32, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None)
                .or_else(|_| CreateFileW(PCWSTR(p.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None));
            let Ok(h) = h else { continue };
            // модель + шина
            let mut buf = [0u8; 1024];
            let q = StorageQuery { prop: 0, qtype: 0, extra: [0; 4] };
            let mut ret = 0u32;
            let mut model = format!("Диск {}", i); let mut bus = "Другой".to_string(); let mut nvme = false;
            if DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, Some(&q as *const _ as *const c_void), std::mem::size_of::<StorageQuery>() as u32, Some(buf.as_mut_ptr() as *mut c_void), buf.len() as u32, Some(&mut ret), None).is_ok() {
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
            out.push(Drive { info: DriveInfo { index: i, model, bus, size: size.max(0) as u64, temp_status: "Ожидание данных датчика".into(), ..Default::default() }, h, nvme, prev: DiskPerf::default(), prev_t: std::time::Instant::now() });
        }
    }
    out
}

fn read_storage_temperature(h: HANDLE, nvme: bool) -> Result<f32, String> {
    // STORAGE_PROPERTY_QUERY is 8 bytes before AdditionalParameters. Property 52
    // is StorageDeviceTemperatureProperty; returned values are Celsius.
    let mut query = [0u8; 12]; // sizeof(STORAGE_PROPERTY_QUERY), including AdditionalParameters[1]
    query[0..4].copy_from_slice(&STORAGE_DEVICE_TEMPERATURE_PROPERTY.to_le_bytes());
    query[4..8].copy_from_slice(&0u32.to_le_bytes()); // PropertyStandardQuery
    let mut out = [0u8; 128];
    let mut returned = 0u32;
    let q = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(query.as_ptr() as *const c_void),
            query.len() as u32,
            Some(out.as_mut_ptr() as *mut c_void),
            out.len() as u32,
            Some(&mut returned),
            None,
        )
    };
    if q.is_ok() && returned as usize >= 28 {
        let descriptor_size = u32::from_le_bytes(out[4..8].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(out[12..14].try_into().unwrap()) as usize;
        if count > 0 && descriptor_size >= 40 && returned as usize >= 40 {
            // STORAGE_TEMPERATURE_INFO starts at byte 24; Temperature is SHORT at +2.
            let mut candidates = Vec::new();
            for i in 0..count.min(6) {
                let at = 24 + i * 16 + 2;
                if at + 2 > returned as usize || at + 2 > out.len() { break; }
                let index_at = 24 + i * 16;
                let sensor_index = u16::from_le_bytes([out[index_at], out[index_at + 1]]) as usize;
                let c = i16::from_le_bytes([out[at], out[at + 1]]) as f32;
                if (-20.0..=125.0).contains(&c) { candidates.push((sensor_index, c)); }
            }
            if let Some((_, temp)) = candidates.iter().find(|(i, _)| *i == 0).or_else(|| candidates.first()) {
                return Ok(*temp);
            }
        }
    }

    if nvme {
        read_nvme_smart_temperature(h)
    } else {
        let detail = q.err().map(|e| e.to_string()).unwrap_or_else(|| "драйвер не вернул данные датчика".into());
        Err(format!("Температура недоступна через драйвер накопителя ({})", detail))
    }
}

fn read_nvme_smart_temperature(h: HANDLE) -> Result<f32, String> {
    // Microsoft: AdditionalParameters начинается сразу после 8-байтового
    // STORAGE_PROPERTY_QUERY. ProtocolDataOffset считается от начала
    // STORAGE_PROTOCOL_SPECIFIC_DATA, а не от начала общего буфера.
    let input_len = STORAGE_QUERY_HEADER_SIZE + PROTOCOL_SPECIFIC_SIZE;
    let total_len = input_len + NVME_HEALTH_LOG_SIZE;
    let mut buf = vec![0u8; total_len];
    let q = StorageQuery { prop: STORAGE_DEVICE_PROTOCOL_SPECIFIC_PROPERTY, qtype: 0, extra: [0; 4] };
    let ps = ProtoSpec {
        proto: 3, // ProtocolTypeNvme
        dtype: 2, // NVMeDataTypeLogPage
        req: NVME_LOG_PAGE_HEALTH_INFO,
        sub: 0,
        off: PROTOCOL_SPECIFIC_SIZE as u32,
        len: NVME_HEALTH_LOG_SIZE as u32,
        ret: 0,
        sub2: 0,
        sub3: 0,
        sub4: 0,
    };
    unsafe {
        std::ptr::copy_nonoverlapping(&q as *const _ as *const u8, buf.as_mut_ptr(), STORAGE_QUERY_HEADER_SIZE);
        std::ptr::copy_nonoverlapping(
            &ps as *const _ as *const u8,
            buf.as_mut_ptr().add(STORAGE_QUERY_HEADER_SIZE),
            PROTOCOL_SPECIFIC_SIZE,
        );
    }
    let mut returned = 0u32;
    let ptr = buf.as_mut_ptr();
    let result = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(ptr as *const c_void),
            input_len as u32,
            Some(ptr as *mut c_void),
            total_len as u32,
            Some(&mut returned),
            None,
        )
    };
    if let Err(e) = result {
        return Err(format!("NVMe SMART: {}", e));
    }
    if (returned as usize) < STORAGE_QUERY_HEADER_SIZE + PROTOCOL_SPECIFIC_SIZE {
        return Err("NVMe SMART: неполный ответ драйвера".into());
    }

    let version = u32::from_le_bytes(buf[0..4].try_into().unwrap()) as usize;
    let size = u32::from_le_bytes(buf[4..8].try_into().unwrap()) as usize;
    let protocol_at = STORAGE_QUERY_HEADER_SIZE;
    let data_offset = u32::from_le_bytes(buf[protocol_at + 16..protocol_at + 20].try_into().unwrap()) as usize;
    let data_len = u32::from_le_bytes(buf[protocol_at + 20..protocol_at + 24].try_into().unwrap()) as usize;
    if version < STORAGE_QUERY_HEADER_SIZE + PROTOCOL_SPECIFIC_SIZE
        || size < STORAGE_QUERY_HEADER_SIZE + PROTOCOL_SPECIFIC_SIZE
        || data_offset < PROTOCOL_SPECIFIC_SIZE
        || data_len < NVME_HEALTH_LOG_SIZE
    {
        return Err("NVMe SMART: некорректный дескриптор ответа".into());
    }
    let log_at = protocol_at.saturating_add(data_offset);
    if log_at + 3 > returned as usize || log_at + 3 > buf.len() {
        return Err("NVMe SMART: буфер SMART неполный".into());
    }
    // NVMe Health Information Log: bytes 1..2 = Composite Temperature in Kelvin.
    let kelvin = u16::from_le_bytes([buf[log_at + 1], buf[log_at + 2]]);
    if !(200..=500).contains(&kelvin) {
        return Err(format!("NVMe SMART: некорректная температура {} K", kelvin));
    }
    Ok(kelvin as f32 - 273.15)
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
            // Сначала используем стандартный Windows Storage Temperature Property.
            // Запрос не требует внешней утилиты и работает со всеми накопителями, чей драйвер
            // экспортирует STORAGE_DEVICE_TEMPERATURE_DATA_DESCRIPTOR.
            match read_storage_temperature(d.h, d.nvme) {
                Ok(temp) => {
                    d.info.temp = Some(temp);
                    d.info.temp_status = "Датчик доступен (Windows Storage API)".into();
                }
                Err(reason) => {
                    d.info.temp = None;
                    d.info.temp_status = reason;
                }
            }
            if let Some(t) = d.info.temp {
                crate::model::push_hist(&mut d.info.hist_temp, t);
            }
            crate::model::push_hist(&mut d.info.hist_r, d.info.read / 1048576.0);
            crate::model::push_hist(&mut d.info.hist_w, d.info.write / 1048576.0);
        }
    }
}
pub fn close_drives(drives: &mut Vec<Drive>) { for d in drives.drain(..) { unsafe { let _ = CloseHandle(d.h); } } }

// ---------- Встроенные Windows WMI/ACPI thermal zones ----------
/// Читает термозоны, опубликованные прошивкой через стандартный WMI namespace
/// ROOT\\WMI. Это штатный интерфейс Windows.
pub struct WmiSensorReader {
    conn: Option<wmi::WMIConnection>,
}

impl WmiSensorReader {
    pub fn new() -> Self {
        Self { conn: wmi::WMIConnection::with_namespace_path("ROOT\\WMI").ok() }
    }

    pub fn read(&mut self) -> Vec<Sensor> {
        use serde::Deserialize;

        #[derive(Deserialize)]
        struct ThermalZoneRow {
            #[serde(rename = "InstanceName")]
            instance_name: String,
            #[serde(rename = "CurrentTemperature")]
            current_temperature: u32,
        }

        if self.conn.is_none() {
            self.conn = wmi::WMIConnection::with_namespace_path("ROOT\\WMI").ok();
        }
        let Some(conn) = self.conn.as_ref() else { return Vec::new() };
        let query = "SELECT InstanceName, CurrentTemperature FROM MSAcpi_ThermalZoneTemperature";
        let rows: Result<Vec<ThermalZoneRow>, _> = conn.raw_query(query);
        let Ok(rows) = rows else { return Vec::new() };

        let mut out = Vec::new();
        for row in rows {
            // MSAcpi_ThermalZoneTemperature возвращает десятые доли Кельвина.
            let celsius = (row.current_temperature as f32 / 10.0) - 273.15;
            if !celsius.is_finite() || !(-20.0..=150.0).contains(&celsius) { continue; }
            let name = if row.instance_name.trim().is_empty() { "Термозона без имени".to_string() } else { row.instance_name };
            let lower = name.to_lowercase();
            let group = if lower.contains("cpu") || lower.contains("processor") { "CPU" }
                else if lower.contains("gpu") || lower.contains("graphics") { "GPU" }
                else { "Система" };
            out.push(Sensor {
                group: group.into(),
                label: name,
                value: celsius,
                source: "Windows WMI/ACPI".into(),
                hist: std::collections::VecDeque::new(),
            });
        }
        out
    }
}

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