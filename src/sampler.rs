//! Фоновый поток: сбор метрик + выполнение команд. UI никогда не блокируется Win32-вызовами.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use crate::model::*;
use crate::native::{self, ProcCache, SysCpu, NetState};

pub enum Cmd {
    Kill(Vec<u32>), KillTree(Vec<u32>), Suspend(Vec<u32>), Resume(Vec<u32>),
    Priority(u32, u32), Affinity(u32, usize), Dump(u32),
    Interval(u64), FpsManual(Option<String>), Quit,
}

pub struct Handles {
    pub cmd_tx: std::sync::mpsc::Sender<Cmd>,
    pub snap_rx: std::sync::mpsc::Receiver<Snapshot>,
    pub evt_rx: std::sync::mpsc::Receiver<String>,
}

pub fn spawn(settings: Arc<Mutex<Settings>>) -> Handles {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let (snap_tx, snap_rx) = std::sync::mpsc::channel();
    let (evt_tx, evt_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || run(cmd_rx, snap_tx, evt_tx, settings));
    Handles { cmd_tx, snap_rx, evt_rx }
}

fn run(cmd_rx: std::sync::mpsc::Receiver<Cmd>, snap_tx: std::sync::mpsc::Sender<Snapshot>, evt_tx: std::sync::mpsc::Sender<String>, settings: Arc<Mutex<Settings>>) {
    let mut cache = ProcCache::new();
    let mut syscpu = SysCpu::new();
    let mut net = NetState::new();
    let mut pdh = crate::pdh::Pdh::new();
    let mut drives = crate::sensors::open_drives();
    let mut hw = crate::sensors::HwInfo::try_open();
    let nv = crate::sensors::spawn_nvml();
    let mut fps = crate::fps::FpsMonitor::new();
    let mut suspended: HashSet<u32> = HashSet::new();
    let mut prev: HashMap<u32, (f32, f32, f32)> = HashMap::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut spikes: HashMap<u32, Instant> = HashMap::new();
    let mut news: HashMap<u32, Instant> = HashMap::new();
    let mut s = Snapshot { cores: cache.cores, cpu_mhz: native::cpu_mhz(), ..Default::default() };
    let mut eng_hists: HashMap<String, Hist> = HashMap::new();
    let mut core_hists: Vec<Hist> = Vec::new();
    let mut interval = settings.lock().unwrap().interval_ms.max(250);
    let mut last_temp = Instant::now() - Duration::from_secs(10);
    let self_pid = std::process::id();

    loop {
        let tick_start = Instant::now();
        // команды
        loop {
            match cmd_rx.try_recv() {
                Ok(Cmd::Quit) => { crate::sensors::close_drives(&mut drives); return; }
                Ok(cmd) => {
                    let entries = native::proc_snapshot();
                    match cmd {
                        Cmd::Kill(pids) => { let mut n = 0; for p in pids { if native::terminate(p) { n += 1; suspended.remove(&p); } } let _ = evt_tx.send(format!("Завершено процессов: {}", n)); }
                        Cmd::KillTree(pids) => { let mut n = 0; for p in pids { n += native::kill_tree(p, &entries, &cache); } let _ = evt_tx.send(format!("Деревья завершены ({} процессов)", n)); }
                        Cmd::Suspend(pids) => { let mut n = 0; for p in pids { if native::suspend(p) { suspended.insert(p); n += 1; } } let _ = evt_tx.send(format!("Заморожено: {} (❄)", n)); }
                        Cmd::Resume(pids) => { let mut n = 0; for p in pids { if native::resume(p) { suspended.remove(&p); n += 1; } } let _ = evt_tx.send(format!("Возобновлено: {}", n)); }
                        Cmd::Priority(p, c) => { let _ = evt_tx.send(if native::set_priority(p, c) { format!("Приоритет PID {} → {}", p, prio_name(c)) } else { "Приоритет: отказано в доступе".into() }); }
                        Cmd::Affinity(p, m) => { let _ = evt_tx.send(if native::set_affinity(p, m) { format!("Сходство PID {} обновлено", p) } else { "Сходство: отказано в доступе".into() }); }
                        Cmd::Dump(p) => {
                            let name = entries.iter().find(|e| e.pid == p).map(|e| e.name.clone()).unwrap_or_else(|| "proc".into());
                            let _ = evt_tx.send(match native::write_dump(p, &name) { Ok(path) => format!("Дамп сохранён: {}", path), Err(e) => format!("Дамп: {}", e) });
                        }
                        Cmd::Interval(ms) => interval = ms.max(250),
                        Cmd::FpsManual(t) => { fps.manual = t.clone(); match t { Some(n) => fps.start(&n), None => fps.stop() } }
                        _ => {}
                    }
                }
                Err(_) => break,
            }
        }

        let now = Instant::now();
        let entries = native::proc_snapshot();
        let alive: HashSet<u32> = entries.iter().map(|e| e.pid).collect();
        cache.retain(&alive);
        let apps = native::visible_window_pids();
        let (gpu_pid, gpu_eng, dr, dw) = pdh.sample();

        let mut rows = Vec::with_capacity(entries.len());
        let (mut threads, mut handles) = (0u32, 0u32);
        for e in &entries {
            threads += e.threads;
            let m = cache.metrics(e.pid, now);
            let (cpu, mem, disk, gpu) = match &m {
                Some(m) => { handles += m.handles; (m.cpu, m.mem, m.disk, gpu_pid.get(&e.pid).copied().unwrap_or(0.0)) }
                None => (0.0, 0, 0.0, gpu_pid.get(&e.pid).copied().unwrap_or(0.0)),
            };
            // всплески
            let p = prev.get(&e.pid).copied().unwrap_or((0.0, 0.0, 0.0));
            let spike = (cpu - p.0 > 20.0 && cpu > 30.0) || (disk - p.1 > 10.0 * 1048576.0 && p.1 < 1048576.0) || (gpu - p.2 > 25.0 && gpu > 30.0);
            if spike { spikes.insert(e.pid, now); }
            prev.insert(e.pid, (cpu, disk, gpu));
            if !seen.contains(&e.pid) { seen.insert(e.pid); if !rows.is_empty() || now.elapsed() > Duration::from_secs(2) { news.insert(e.pid, now); } }
            let is_windows = m.as_ref().map(|m| m.path.to_lowercase().starts_with("c:\\windows")).unwrap_or(false);
            rows.push(ProcRow {
                pid: e.pid, ppid: e.ppid, name: e.name.clone(),
                path: m.as_ref().map(|m| m.path.clone()).unwrap_or_default(),
                threads: e.threads, handles: m.as_ref().map(|m| m.handles).unwrap_or(0),
                prio: m.as_ref().map(|m| m.prio).unwrap_or(0),
                cpu, mem, disk, gpu,
                io_read: m.as_ref().map(|m| m.io_r).unwrap_or(0), io_write: m.as_ref().map(|m| m.io_w).unwrap_or(0),
                is_app: apps.contains(&e.pid), is_windows, suspended: suspended.contains(&e.pid),
                spike: spikes.get(&e.pid).map(|t| now.duration_since(*t) < Duration::from_secs(3)).unwrap_or(false),
                is_new: news.get(&e.pid).map(|t| now.duration_since(*t) < Duration::from_secs(2)).unwrap_or(false),
            });
        }
        prev.retain(|p, _| alive.contains(p)); spikes.retain(|p, t| alive.contains(p) && now.duration_since(*t) < Duration::from_secs(3));
        news.retain(|p, t| alive.contains(p) && now.duration_since(*t) < Duration::from_secs(2)); seen = alive;

        let (cpu, per) = syscpu.sample(cache.cores);
        let (mt, ma, ct, ca, mu) = native::memory();
        let (ns, nr, adapters) = net.sample();
        let gpu_total = gpu_eng.values().copied().fold(0.0f32, f32::max);

        s.procs = rows; s.cpu = cpu; s.mem_total = mt; s.mem_avail = ma; s.mem_used = mu;
        s.commit_total = ct; s.commit_used = ct.saturating_sub(ca);
        s.gpu = gpu_total; s.disk_read = dr; s.disk_write = dw; s.net_send = ns; s.net_recv = nr;
        s.uptime_s = native::uptime(); s.threads = threads; s.handles = handles; s.adapters = adapters;
        s.is_admin = native::is_admin();
        push_hist(&mut s.hist_cpu, cpu); push_hist(&mut s.hist_mem, if mt > 0 { mu as f32 / mt as f32 * 100.0 } else { 0.0 });
        push_hist(&mut s.hist_gpu, gpu_total); push_hist(&mut s.hist_dr, dr / 1048576.0); push_hist(&mut s.hist_dw, dw / 1048576.0);
        push_hist(&mut s.hist_ns, ns / 1048576.0); push_hist(&mut s.hist_nr, nr / 1048576.0);
        if core_hists.len() != per.len() { core_hists = vec![Hist::new(); per.len()]; }
        for (j, v) in per.iter().enumerate() { push_hist(&mut core_hists[j], *v); }
        s.per_core = per.iter().enumerate().map(|(j, v)| (*v, core_hists[j].clone())).collect();
        for (k, v) in &gpu_eng { push_hist(eng_hists.entry(k.clone()).or_default(), *v); }
        s.gpu_engines = eng_hists.iter().map(|(k, h)| (k.clone(), gpu_eng.get(k).copied().unwrap_or(0.0), h.clone())).collect();
        s.gpu_engines.sort_by(|a, b| a.0.cmp(&b.0));

        // температуры ~раз в 2 с
        if last_temp.elapsed() > Duration::from_secs(2) {
            last_temp = now;
            crate::sensors::sample_drives(&mut drives);
            if hw.is_none() { hw = crate::sensors::HwInfo::try_open(); }
            let sensors = hw.as_ref().map(|h| h.read()).unwrap_or_default();
            s.cpu_temp = crate::sensors::pick_cpu_temp(&sensors);
            s.sensors = sensors;
            s.nv = nv.lock().unwrap().clone();
            s.gpu_temp = s.nv.first().and_then(|g| g.temp).or_else(|| crate::sensors::pick_gpu_temp(&s.sensors));
        }
        s.drives = drives.iter().map(|d| d.info.clone()).collect();

        // FPS
        let st = settings.lock().unwrap().clone();
        let fg = native::foreground_pid();
        let fg_name = entries.iter().find(|e| e.pid == fg).map(|e| e.name.clone()).unwrap_or_default();
        fps.auto_tick(st.overlay && st.fps_auto, &fg_name, self_pid, fg);
        s.fps = fps.state.lock().unwrap().clone();

        let _ = snap_tx.send(s.clone());
        let sleep = Duration::from_millis(interval).saturating_sub(tick_start.elapsed());
        if !sleep.is_zero() {
            match cmd_rx.recv_timeout(sleep) {
                Ok(Cmd::Quit) => { crate::sensors::close_drives(&mut drives); return; }
                Ok(_) => {} // остальные обработаются в начале цикла
                Err(_) => {}
            }
        }
    }
}