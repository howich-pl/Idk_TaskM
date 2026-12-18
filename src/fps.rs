//! Честный FPS через PresentMon (ETW). PresentMon.exe кладётся рядом с exe или в PATH.
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::*;
use crate::model::FpsInfo;

struct Job(HANDLE);
unsafe impl Send for Job {}
impl Job {
    fn new() -> Option<Self> {
        unsafe {
            let h = CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?;
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = 0x2000; // KILL_ON_JOB_CLOSE
            SetInformationJobObject(h, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32).ok()?;
            Some(Self(h))
        }
    }
    fn assign(&self, child: &Child) {
        use std::os::windows::io::AsRawHandle;
        unsafe { let _ = AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())); }
    }
}

pub struct FpsMonitor {
    pub state: Arc<Mutex<FpsInfo>>,
    child: Option<Child>,
    job: Option<Job>,
    pub target: String,
    pub manual: Option<String>,
    candidate: String, candidate_since: Instant,
}

fn find_presentmon() -> Option<std::path::PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("PresentMon.exe");
            if p.exists() { return Some(p); }
        }
    }
    Some(std::path::PathBuf::from("PresentMon.exe")) // из PATH
}

impl FpsMonitor {
    pub fn new() -> Self {
        Self { state: Arc::new(Mutex::new(FpsInfo { status: "PresentMon не запущен".into(), ..Default::default() })), child: None, job: Job::new(), target: String::new(), manual: None, candidate: String::new(), candidate_since: Instant::now() }
    }
    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() { let _ = c.kill(); let _ = c.wait(); }
        self.target.clear();
        let mut s = self.state.lock().unwrap(); s.fps = None; s.target.clear();
    }
    pub fn start(&mut self, exe_name: &str) {
        self.stop();
        self.target = exe_name.to_string();
        {
            let mut s = self.state.lock().unwrap();
            s.target = exe_name.into(); s.fps = None;
            s.status = if crate::native::is_admin() { "ожидание кадров…".into() } else { "FPS требует запуска от администратора".into() };
        }
        let Some(pm) = find_presentmon() else { self.state.lock().unwrap().status = "PresentMon.exe не найден (положите рядом с exe)".into(); return; };
        let child = Command::new(pm)
            .args(["-process_name", exe_name, "-output_stdout", "-stop_existing_session"])
            .stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null())
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .spawn();
        match child {
            Ok(mut c) => {
                if let Some(j) = &self.job { j.assign(&c); }
                let stdout = c.stdout.take().unwrap();
                let state = self.state.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stdout);
                    let mut line = String::new();
                    let mut col: Option<usize> = None;
                    let mut frames: VecDeque<(Instant, f64)> = VecDeque::new();
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) { Ok(0) | Err(_) => break, _ => {} }
                        let parts: Vec<&str> = line.trim().split(',').collect();
                        if col.is_none() {
                            col = parts.iter().position(|p| p.eq_ignore_ascii_case("msBetweenDisplayChange"))
                                .or_else(|| parts.iter().position(|p| p.eq_ignore_ascii_case("msBetweenPresents")));
                            continue;
                        }
                        if let Some(v) = parts.get(col.unwrap()).and_then(|s| s.parse::<f64>().ok()) {
                            if v <= 0.0 || v > 5000.0 { continue; }
                            let now = Instant::now();
                            frames.push_back((now, v));
                            while frames.front().map(|(t, _)| now.duration_since(*t) > Duration::from_millis(1200)).unwrap_or(false) { frames.pop_front(); }
                            if frames.len() >= 5 {
                                let avg: f64 = frames.iter().map(|(_, v)| v).sum::<f64>() / frames.len() as f64;
                                let mut s = state.lock().unwrap();
                                s.fps = Some((1000.0 / avg) as f32); s.status = "PresentMon (ETW)".into();
                            }
                        }
                    }
                    let mut s = state.lock().unwrap(); s.fps = None;
                    if s.status.starts_with("PresentMon") { s.status = "нет present-активности (не игра/не рендерит)".into(); }
                });
                self.child = Some(c);
            }
            Err(_) => { self.state.lock().unwrap().status = "не удалось запустить PresentMon".into(); }
        }
    }
    /// Авто-attach к foreground-процессу (с дебаунсом 2 с).
    pub fn auto_tick(&mut self, enabled: bool, fg_name: &str, self_pid: u32, fg_pid: u32) {
        if let Some(m) = &self.manual { if self.target != *m { self.start(m); } return; }
        if !enabled || fg_pid == self_pid || fg_name.is_empty() { return; }
        if fg_name == self.target { self.candidate.clear(); return; }
        if fg_name != self.candidate { self.candidate = fg_name.into(); self.candidate_since = Instant::now(); return; }
        if self.candidate_since.elapsed() > Duration::from_secs(2) { let n = self.candidate.clone(); self.start(&n); self.candidate.clear(); }
    }
}
impl Drop for FpsMonitor { fn drop(&mut self) { self.stop(); } } // Job убьёт PresentMon даже при падении