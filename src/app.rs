use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use egui::{Align2, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use crate::model::*;
use crate::native::{self, HotkeyEvent};
use crate::sampler::{self, Cmd, Handles};

#[derive(PartialEq, Clone, Copy)] pub enum Tab { Procs, Perf, Startup, Options }
#[derive(Clone, Copy, PartialEq)] pub enum SortCol { Name, Pid, Cpu, Mem, Disk, Gpu, Threads, Prio }
pub enum Dialog { None, Run, ConfirmKill(Vec<u32>, bool), Affinity(u32, usize, usize), Details(u32), About }
pub enum Row { Group(&'static str, usize), Proc(usize) }

pub struct TaskApp {
    pub st: Arc<Mutex<Settings>>, pub pal: Palette, pub snap: Snapshot,
    pub h: Handles, hk_rx: std::sync::mpsc::Receiver<HotkeyEvent>, hk_tx: std::sync::mpsc::Sender<HotkeyCfg>,
    pub tab: Tab, pub perf_page: usize,
    pub search: String, pub filter: usize, pub sort: SortCol, pub sort_desc: bool,
    pub sel: HashSet<u32>, pub anchor: Option<u32>, pub order: Vec<u32>,
    pub paused: bool, pub dialog: Dialog, pub run_cmd: String, pub run_admin: bool,
    pub toasts: Vec<(String, Instant)>, pub startup: Vec<native::StartupItem>,
    pub applied_theme: String, pub dirty_since: Option<Instant>, pub visible: bool,
}

impl TaskApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let st = Arc::new(Mutex::new(Settings::load()));
        let (hk_tx_ui, hk_rx) = std::sync::mpsc::channel();
        let hk_tx = native::spawn_hotkey(st.lock().unwrap().hotkey.clone(), hk_tx_ui);
        let h = sampler::spawn(st.clone());
        let pal = palette(&st.lock().unwrap());
        Self { st, pal, snap: Snapshot::default(), h, hk_rx, hk_tx, tab: Tab::Procs, perf_page: 0,
            search: String::new(), filter: 0, sort: SortCol::Cpu, sort_desc: true,
            sel: HashSet::new(), anchor: None, order: Vec::new(), paused: false, dialog: Dialog::None,
            run_cmd: String::new(), run_admin: false, toasts: Vec::new(), startup: native::startup_list(),
            applied_theme: String::new(), dirty_since: None, visible: true }
    }
    pub fn cmd(&self, c: Cmd) { let _ = self.h.cmd_tx.send(c); }
    pub fn toast(&mut self, s: String) { crate::model::log_line(&s); self.toasts.push((s, Instant::now())); }
    pub fn mark_dirty(&mut self) { self.dirty_since = Some(Instant::now()); }
    pub fn settings(&self) -> Settings { self.st.lock().unwrap().clone() }
    pub fn update_settings(&mut self, f: impl FnOnce(&mut Settings)) { { let mut s = self.st.lock().unwrap(); f(&mut s); } self.mark_dirty(); }

    fn selected_rows(&self) -> Vec<&ProcRow> { self.snap.procs.iter().filter(|p| self.sel.contains(&p.pid)).collect() }

    fn click_select(&mut self, pid: u32, mods: egui::Modifiers) {
        if mods.shift {
            if let Some(a) = self.anchor {
                let (i, j) = (self.order.iter().position(|p| *p == a), self.order.iter().position(|p| *p == pid));
                if let (Some(i), Some(j)) = (i, j) {
                    let (lo, hi) = (i.min(j), i.max(j));
                    if !mods.ctrl { self.sel.clear(); }
                    for k in lo..=hi { self.sel.insert(self.order[k]); }
                    return;
                }
            }
        }
        if mods.ctrl { if !self.sel.remove(&pid) { self.sel.insert(pid); } self.anchor = Some(pid); }
        else { self.sel.clear(); self.sel.insert(pid); self.anchor = Some(pid); }
    }

    fn end_selected(&mut self, tree: bool) {
        let pids: Vec<u32> = self.sel.iter().copied().collect();
        if pids.is_empty() { return; }
        let critical = self.selected_rows().iter().any(|p| p.is_windows &&
            ["csrss.exe", "wininit.exe", "services.exe", "lsass.exe", "smss.exe", "winlogon.exe"].contains(&p.name.to_lowercase().as_str()));
        if tree || critical { self.dialog = Dialog::ConfirmKill(pids, tree); }
        else { self.cmd(Cmd::Kill(pids)); }
    }

    fn restart_elevated(&mut self, ctx: &egui::Context) {
        if native::restart_as_admin() {
            self.cmd(Cmd::Quit);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            self.toast("Не удалось запустить повышенный экземпляр. Возможно, запрос UAC был отменён.".into());
        }
    }

    fn freeze_selected(&mut self) {
        let (resume, suspend) = {
            let rows = self.selected_rows();
            if rows.is_empty() { return; }
            rows.iter().fold((Vec::new(), Vec::new()), |mut acc, p| {
                if p.suspended { acc.0.push(p.pid); } else { acc.1.push(p.pid); }
                acc
            })
        };
        if !resume.is_empty() { self.cmd(Cmd::Resume(resume)); }
        if !suspend.is_empty() { self.cmd(Cmd::Suspend(suspend)); }
    }
}

impl eframe::App for TaskApp {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] { [0.0, 0.0, 0.0, 0.0] }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // тема
        let sig = format!("{:?}|{:?}|{}", self.settings().theme, self.settings().accent, self.settings().scale);
        if sig != self.applied_theme { apply_theme(ctx, &self.settings()); self.pal = palette(&self.settings()); self.applied_theme = sig; }
        // события
        while let Ok(e) = self.hk_rx.try_recv() {
            match e {
                HotkeyEvent::ToggleMain => {
                    self.visible = !self.visible;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(self.visible));
                    if self.visible { ctx.send_viewport_cmd(egui::ViewportCommand::Focus); ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false)); }
                }
                HotkeyEvent::ToggleOverlay => { self.update_settings(|s| s.overlay = !s.overlay); }
            }
        }
        while let Ok(t) = self.h.evt_rx.try_recv() { self.toast(t); }
        let ctrl_held = ctx.input(|i| i.modifiers.ctrl);
        let frozen = self.paused || (self.settings().pause_on_ctrl && ctrl_held && matches!(self.dialog, Dialog::None));
        if !frozen { while let Ok(s) = self.h.snap_rx.try_recv() { self.snap = s; } }
        else { while let Ok(s) = self.h.snap_rx.try_recv() { self.snap.fps = s.fps; } }
        self.toasts.retain(|(_, t)| t.elapsed() < Duration::from_secs(4));
        if let Some(t) = self.dirty_since { if t.elapsed() > Duration::from_millis(400) { self.st.lock().unwrap().save(); self.dirty_since = None; } }
        // закрытие → в фон
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.settings().close_to_bg { ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose); ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false)); self.visible = false; }
            else { self.cmd(Cmd::Quit); }
        }
        // клавиши
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) { /* данные и так живые; сброс паузы */ self.paused = false; }
        if ctx.input(|i| i.key_pressed(egui::Key::Delete)) && matches!(self.dialog, Dialog::None) { self.end_selected(false); }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) { self.dialog = Dialog::None; }
        let ctrl_f = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::F));

        self.menu_bar(ctx, frozen);
        self.status_bar(ctx, frozen);
        egui::CentralPanel::default().frame(egui::Frame::none().fill(self.pal.bg)).show(ctx, |ui| match self.tab {
            Tab::Procs => self.procs_tab(ctx, ui, ctrl_f, frozen),
            Tab::Perf => crate::perf::ui(self, ui),
            Tab::Startup => self.startup_tab(ui),
            Tab::Options => self.options_tab(ctx, ui),
        });
        self.dialogs(ctx);
        self.toasts_ui(ctx);
        if self.settings().overlay { crate::overlay::show(self, ctx); }
        ctx.request_repaint_after(if self.visible { Duration::from_millis(33) } else { Duration::from_millis(250) });
    }
}

impl TaskApp {
    fn menu_bar(&mut self, ctx: &egui::Context, frozen: bool) {
        egui::TopBottomPanel::top("menu").frame(egui::Frame::none().fill(self.pal.panel).inner_margin(egui::Margin::symmetric(8.0, 4.0))).show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("Файл", |ui| {
                    if ui.button("▶  Выполнить новую задачу…").clicked() { self.dialog = Dialog::Run; ui.close_menu(); }
                    if ui.add_enabled(!self.snap.is_admin, egui::Button::new("🛡  Перезапустить от администратора")).clicked() { self.restart_elevated(ctx); ui.close_menu(); }
                    ui.separator();
                    if ui.button("⬇  Свернуть в фон (хоткей вернёт)").clicked() { ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false)); self.visible = false; ui.close_menu(); }
                    if ui.button("✖  Выход").clicked() { self.cmd(Cmd::Quit); ctx.send_viewport_cmd(egui::ViewportCommand::Close); ui.close_menu(); }
                });
                ui.menu_button("Параметры", |ui| {
                    if ui.button("⚙  Открыть параметры").clicked() { self.tab = Tab::Options; ui.close_menu(); }
                    ui.menu_button("🎨  Тема", |ui| {
                        for t in THEMES { if ui.radio(self.settings().theme == *t, *t).clicked() { let t = t.to_string(); self.update_settings(|s| s.theme = t); ui.close_menu(); } }
                    });
                    ui.menu_button("⏱  Интервал обновления", |ui| {
                        for ms in [500u64, 1000, 2000] {
                            if ui.radio(self.settings().interval_ms == ms, format!("{} с", ms as f32 / 1000.0)).clicked() {
                                self.update_settings(|s| s.interval_ms = ms); self.cmd(Cmd::Interval(ms)); ui.close_menu();
                            }
                        }
                    });
                    let mut ov = self.settings().overlay;
                    if ui.checkbox(&mut ov, "📌  Мини-оверлей (Ctrl+Alt+O)").clicked() { self.update_settings(|s| s.overlay = ov); }
                    let mut top = self.settings().always_on_top;
                    if ui.checkbox(&mut top, "⬆  Поверх всех окон").clicked() {
                        self.update_settings(|s| s.always_on_top = top);
                        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal }));
                    }
                });
                ui.menu_button("Вид", |ui| {
                    for (t, n) in [(Tab::Procs, "Процессы"), (Tab::Perf, "Производительность"), (Tab::Startup, "Автозагрузка"), (Tab::Options, "Параметры")] {
                        if ui.radio(self.tab == t, n).clicked() { self.tab = t; ui.close_menu(); }
                    }
                    ui.separator();
                    if ui.checkbox(&mut self.paused, "⏸  Пауза обновления (удерж. Ctrl)").clicked() {}
                    ui.menu_button("Столбцы", |ui| {
                        let mut s = self.settings();
                        ui.checkbox(&mut s.col_pid, "PID"); ui.checkbox(&mut s.col_threads, "Потоки"); ui.checkbox(&mut s.col_prio, "Приоритет");
                        *self.st.lock().unwrap() = s; self.mark_dirty();
                    });
                });
                ui.menu_button("Справка", |ui| {
                    if ui.button("ℹ  О программе").clicked() { self.dialog = Dialog::About; ui.close_menu(); }
                    if ui.button("⬇  PresentMon (для FPS)").clicked() { native::open_url("https://github.com/GameTechDev/PresentMon/releases"); ui.close_menu(); }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.snap.is_admin { ui.colored_label(self.pal.warn, "🛡 не админ — ограничены действия с защищёнными процессами"); }
                    if frozen { ui.colored_label(self.pal.warn, "⏸ обновление приостановлено"); }
                    let tabs = [("Процессы", Tab::Procs), ("Производительность", Tab::Perf), ("Автозагрузка", Tab::Startup), ("Параметры", Tab::Options)];
                    for (n, t) in tabs.into_iter().rev() {
                        if ui.add(egui::Button::new(RichText::new(n).color(if self.tab == t { self.pal.accent } else { self.pal.fg })).frame(false)).clicked() { self.tab = t; }
                    }
                });
            });
        });
    }

    fn status_bar(&mut self, ctx: &egui::Context, frozen: bool) {
        egui::TopBottomPanel::bottom("status").frame(egui::Frame::none().fill(self.pal.panel).inner_margin(egui::Margin::symmetric(10.0, 6.0))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Процессов: {}   Потоков: {}   Дескрипторов: {}", self.snap.procs.len(), self.snap.threads, self.snap.handles)).color(self.pal.muted).size(12.0));
                ui.label(RichText::new(format!("ЦП {:.0}%  ОЗУ {:.0}%  GPU {:.0}%", self.snap.cpu,
                    if self.snap.mem_total > 0 { self.snap.mem_used as f32 / self.snap.mem_total as f32 * 100.0 } else { 0.0 }, self.snap.gpu)).color(self.pal.muted).size(12.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("Снять задачу")).clicked() { self.end_selected(false); }
                    if ui.add_enabled(!self.sel.is_empty(), egui::Button::new("🌳 Завершить дерево")).clicked() { self.end_selected(true); }
                    let all_susp = !self.sel.is_empty() && self.selected_rows().iter().all(|p| p.suspended);
                    if ui.add_enabled(!self.sel.is_empty(), egui::Button::new(if all_susp { "▶ Разморозить" } else { "❄ Заморозить" })).clicked() { self.freeze_selected(); }
                    if ui.button(if self.paused { "▶ Продолжить" } else { "⏸ Пауза (Ctrl)" }).clicked() { self.paused = !self.paused; }
                    if frozen && !self.paused { ui.colored_label(self.pal.muted, "Ctrl…"); }
                });
            });
        });
    }

    fn procs_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, ctrl_f: bool, frozen: bool) {
        let pal = self.pal;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.heading(RichText::new("Процессы").color(pal.fg));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                let re = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("🔍 Поиск… (Ctrl+F)").desired_width(240.0));
                if ctrl_f { re.request_focus(); }
                if !self.search.is_empty() && ui.button("✕").clicked() { self.search.clear(); }
                egui::ComboBox::from_id_salt("filter").selected_text(["Все процессы", "Приложения", "Фоновые", "Windows", "Замороженные ❄"][self.filter]).show_ui(ui, |ui| {
                    for (i, n) in ["Все процессы", "Приложения", "Фоновые", "Windows", "Замороженные ❄"].iter().enumerate() { ui.selectable_value(&mut self.filter, i, *n); }
                });
            });
        });
        ui.add_space(4.0);
        // фильтрация + сортировка
        let q = self.search.to_lowercase();
        let mut idx: Vec<usize> = self.snap.procs.iter().enumerate().filter(|(_, p)| {
            let m = q.is_empty() || p.name.to_lowercase().contains(&q) || p.pid.to_string().contains(&q) || p.path.to_lowercase().contains(&q);
            let f = match self.filter { 1 => p.is_app, 2 => !p.is_app && !p.is_windows, 3 => p.is_windows, 4 => p.suspended, _ => true };
            m && f
        }).map(|(i, _)| i).collect();
        let (col, desc) = (self.sort, self.sort_desc);
        let procs = self.snap.procs.clone();
        idx.sort_by(|&a, &b| {
            let (a, b) = (&procs[a], &procs[b]);
            let o = match col {
                SortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortCol::Pid => a.pid.cmp(&b.pid),
                SortCol::Cpu => a.cpu.partial_cmp(&b.cpu).unwrap(),
                SortCol::Mem => a.mem.cmp(&b.mem),
                SortCol::Disk => a.disk.partial_cmp(&b.disk).unwrap(),
                SortCol::Gpu => a.gpu.partial_cmp(&b.gpu).unwrap(),
                SortCol::Threads => a.threads.cmp(&b.threads),
                SortCol::Prio => a.prio.cmp(&b.prio),
            };
            if desc { o.reverse() } else { o }
        });
        let mut rows: Vec<Row> = Vec::new(); self.order.clear();
        for (title, pred) in [("Приложения", 0), ("Фоновые процессы", 1), ("Процессы Windows", 2)] {
            let group: Vec<usize> = idx.iter().copied().filter(|&i| { let p = &procs[i]; match pred { 0 => p.is_app, 1 => !p.is_app && !p.is_windows, _ => p.is_windows } }).collect();
            if !group.is_empty() {
                rows.push(Row::Group(title, group.len()));
                for i in group { self.order.push(procs[i].pid); rows.push(Row::Proc(i)); }
            }
        }
        let st = self.settings();
        let mut click: Option<(u32, egui::Modifiers, bool)> = None;
        let mut ctx_pid: Option<u32> = None;
        let mut new_sort: Option<SortCol> = None;
        let highlight = st.highlight_spikes;
        let sel = self.sel.clone(); let search = self.search.clone();
        egui::ScrollArea::horizontal()
            .min_scrolled_width(960.0)
            .show(ui, |ui| {
        TableBuilder::new(ui).striped(false).sense(egui::Sense::click()).vscroll(true)
            .column(Column::remainder().at_least(230.0).resizable(true))
            .column(Column::initial(64.0).resizable(true)).column(Column::initial(70.0).resizable(true))
            .column(Column::initial(96.0).resizable(true)).column(Column::initial(96.0).resizable(true))
            .column(Column::initial(64.0).resizable(true))
            .column(Column::initial(if st.col_threads { 64.0 } else { 0.0 }))
            .column(Column::initial(if st.col_prio { 110.0 } else { 0.0 }))
            .column(Column::initial(120.0))
            .header(24.0, |mut h| {
                let mut hdr = |ui: &mut egui::Ui, c: SortCol, name: &str| {
                    let arrow = if col == c { if desc { " ▼" } else { " ▲" } } else { "" };
                    if ui.add(egui::Button::new(RichText::new(format!("{}{}", name, arrow)).size(12.0).color(pal.muted)).frame(false)).clicked() { new_sort = Some(c); }
                };
                h.col(|ui| hdr(ui, SortCol::Name, "Имя"));
                h.col(|ui| if st.col_pid { hdr(ui, SortCol::Pid, "PID") });
                h.col(|ui| hdr(ui, SortCol::Cpu, "ЦП"));
                h.col(|ui| hdr(ui, SortCol::Mem, "Память"));
                h.col(|ui| hdr(ui, SortCol::Disk, "Диск"));
                h.col(|ui| hdr(ui, SortCol::Gpu, "GPU"));
                h.col(|ui| if st.col_threads { hdr(ui, SortCol::Threads, "Потоки") });
                h.col(|ui| if st.col_prio { hdr(ui, SortCol::Prio, "Приоритет") });
                h.col(|ui| { ui.label(RichText::new("Статус").size(12.0).color(pal.muted)); });
            })
            .body(|body| {
                body.rows(24.0, rows.len(), |mut row| {
                    let r = &rows[row.index()];
                    match r {
                        Row::Group(t, n) => {
                            row.col(|ui| { ui.add_space(3.0); ui.label(RichText::new(format!("{} ({})", t, n)).strong().color(pal.accent)); });
                            for _ in 0..8 { row.col(|_| {}); }
                        }
                        Row::Proc(i) => {
                            let p = &procs[*i];
                            let is_sel = sel.contains(&p.pid);
                            let bg = if is_sel { Some(pal.sel) }
                                else if highlight && p.spike { Some(pal.bad.gamma_multiply(0.28)) }
                                else if highlight && p.is_new { Some(pal.good.gamma_multiply(0.22)) }
                                else { None };
                            let cellbg = |ui: &mut egui::Ui| { if let Some(c) = bg { ui.painter().rect_filled(ui.max_rect(), 0.0, c); } };
                            let heat = |ui: &mut egui::Ui, v: f32, max: f32, text: String| {
                                cellbg(ui);
                                if !is_sel && v > 0.0 {
                                    let t = (v / max.max(1.0)).clamp(0.0, 1.0);
                                    let (from, to, k) = if t < 0.5 { (pal.good, pal.warn, t * 2.0) } else { (pal.warn, pal.bad, (t - 0.5) * 2.0) };
                                    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * k).round() as u8;
                                    let tint = Color32::from_rgb(mix(from.r(), to.r()), mix(from.g(), to.g()), mix(from.b(), to.b()));
                                    ui.painter().rect_filled(ui.max_rect(), 0.0, tint.gamma_multiply(0.28 + t * 0.22));
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { ui.add_space(6.0); ui.label(RichText::new(text).size(12.5)); });
                            };
                            row.col(|ui| {
                                cellbg(ui);
                                let icon = if p.suspended { "❄" } else if p.is_app { "🟦" } else if p.is_windows { "🪟" } else { "⚙" };
                                let name = format!("{}  {}", icon, p.name);
                                if !search.is_empty() {
                                    if let Some(pos) = name.to_lowercase().find(&search.to_lowercase()) {
                                        let mut job = egui::text::LayoutJob::default();
                                        let f = egui::TextFormat { font_id: egui::FontId::proportional(13.0), color: pal.fg, ..Default::default() };
                                        job.append(&name[..pos], 0.0, f.clone());
                                        job.append(&name[pos..pos + search.len()], 0.0, egui::TextFormat { color: pal.accent, ..f.clone() });
                                        job.append(&name[pos + search.len()..], 0.0, f);
                                        ui.label(job); return;
                                    }
                                }
                                ui.label(RichText::new(name).size(13.0));
                            });
                            row.col(|ui| { cellbg(ui); if st.col_pid { ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { ui.add_space(6.0); ui.label(RichText::new(p.pid.to_string()).size(12.0).color(pal.muted)); }); } });
                            row.col(|ui| heat(ui, p.cpu, 100.0, format!("{:.1}%", p.cpu)));
                            row.col(|ui| heat(ui, p.mem as f32, (self.snap.mem_total as f32 * 0.25).max(1.0), format!("{:.1} МБ", p.mem as f32 / 1048576.0)));
                            row.col(|ui| heat(ui, p.disk, 50.0 * 1048576.0, fmt_rate(p.disk)));
                            row.col(|ui| heat(ui, p.gpu, 100.0, format!("{:.0}%", p.gpu)));
                            row.col(|ui| { cellbg(ui); if st.col_threads { ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { ui.add_space(6.0); ui.label(RichText::new(p.threads.to_string()).size(12.0)); }); } });
                            row.col(|ui| { cellbg(ui); if st.col_prio { ui.label(RichText::new(prio_name(p.prio)).size(12.0).color(pal.muted)); } });
                            row.col(|ui| {
                                cellbg(ui);
                                if p.suspended { ui.colored_label(pal.accent, "Приостановлен"); }
                                else if highlight && p.spike { ui.colored_label(pal.bad, "⚠ всплеск"); }
                                else if highlight && p.is_new { ui.colored_label(pal.good, "новый"); }
                            });
                            let resp = row.response();
                            if resp.clicked() { click = Some((p.pid, ctx.input(|i| i.modifiers), resp.double_clicked())); }
                            resp.context_menu(|ui| { ctx_pid = Some(p.pid); self.context_menu(ui, p.pid); });
                        }
                    }
                });
            });
            });
        if let Some(c) = new_sort { if self.sort == c { self.sort_desc = !self.sort_desc; } else { self.sort = c; self.sort_desc = c != SortCol::Name; } }
        if let Some((pid, mods, dbl)) = click {
            self.click_select(pid, mods);
            if dbl {
                let p = self.snap.procs.iter().find(|p| p.pid == pid);
                if let Some(p) = p { if p.is_app { native::switch_to(pid); } else { self.dialog = Dialog::Details(pid); } }
            }
        }
        let _ = ctx_pid; let _ = frozen;
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, pid: u32) {
        if !self.sel.contains(&pid) { self.sel.clear(); self.sel.insert(pid); self.anchor = Some(pid); }
        let multi = self.sel.len() > 1;
        let p = self.snap.procs.iter().find(|p| p.pid == pid).cloned();
        let Some(p) = p else { return };
        ui.set_min_width(250.0);
        if multi {
            let n = self.sel.len();
            if ui.button(format!("⏹  Снять задачу ({})", n)).clicked() { self.end_selected(false); ui.close_menu(); }
            if ui.button(format!("🌳  Завершить деревья ({})", n)).clicked() { self.end_selected(true); ui.close_menu(); }
            ui.separator();
            if ui.button(format!("❄ / ▶  Переключить состояние ({})", n)).clicked() { self.freeze_selected(); ui.close_menu(); }
            if ui.button("📋  Копировать список").clicked() {
                let t: Vec<String> = self.selected_rows().iter().map(|p| format!("{}\t{}\t{:.1}%\t{:.1} МБ", p.name, p.pid, p.cpu, p.mem as f32 / 1048576.0)).collect();
                ui.ctx().copy_text(t.join("\n")); ui.close_menu();
            }
            return;
        }
        if ui.add_enabled(p.is_app, egui::Button::new("🔝  Переключиться")).clicked() { native::switch_to(pid); ui.close_menu(); }
        if ui.button("⏹  Снять задачу").clicked() { self.end_selected(false); ui.close_menu(); }
        if ui.button("🌳  Завершить дерево процессов").clicked() { self.end_selected(true); ui.close_menu(); }
        ui.separator();
        if ui.button(if p.suspended { "▶  Возобновить (разморозить)" } else { "❄  Приостановить (заморозить)" }).clicked() {
            self.cmd(if p.suspended { Cmd::Resume(vec![pid]) } else { Cmd::Suspend(vec![pid]) }); ui.close_menu();
        }
        ui.menu_button("⚡  Приоритет", |ui| {
            for (c, n) in [(0x40u32, "Низкий"), (0x4000, "Ниже среднего"), (0x20, "Обычный"), (0x8000, "Выше среднего"), (0x80, "Высокий"), (0x100, "Реального времени ⚠")] {
                if ui.radio(p.prio == c, n).clicked() { self.cmd(Cmd::Priority(pid, c)); ui.close_menu(); }
            }
        });
        if ui.button("🧮  Задать сходство (ядра)…").clicked() {
            if let Some((pm, sm)) = native::get_affinity(pid) { self.dialog = Dialog::Affinity(pid, pm, sm); }
            ui.close_menu();
        }
        ui.separator();
        if ui.button("🎯  Мониторить FPS (PresentMon)").clicked() { self.cmd(Cmd::FpsManual(Some(p.name.clone()))); self.toast(format!("FPS-мониторинг: {}", p.name)); ui.close_menu(); }
        if ui.button("💾  Создать файл дампа").clicked() { self.cmd(Cmd::Dump(pid)); ui.close_menu(); }
        if ui.button("ℹ  Подробно").clicked() { self.dialog = Dialog::Details(pid); ui.close_menu(); }
        ui.separator();
        if ui.add_enabled(!p.path.is_empty(), egui::Button::new("📂  Открыть расположение файла")).clicked() { native::open_location(&p.path); ui.close_menu(); }
        if ui.button("🌐  Поиск в Интернете").clicked() { native::search_online(&p.name); ui.close_menu(); }
        if ui.button("📋  Копировать сведения").clicked() {
            ui.ctx().copy_text(format!("{}\nPID: {}\nПуть: {}\nЦП: {:.1}%  ОЗУ: {}  Диск: {}", p.name, p.pid, p.path, p.cpu, fmt_bytes(p.mem), fmt_rate(p.disk)));
            ui.close_menu();
        }
        if ui.add_enabled(!p.path.is_empty(), egui::Button::new("⚙  Свойства")).clicked() { native::properties(&p.path); ui.close_menu(); }
    }

    fn startup_tab(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal;
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0); ui.heading("Автозагрузка");
            if ui.button("🔄 Обновить").clicked() { self.startup = native::startup_list(); }
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            let items = self.startup.clone();
            let mut action: Option<(usize, bool)> = None; let mut del: Option<usize> = None;
            for (i, it) in items.iter().enumerate() {
                egui::Frame::none().fill(pal.panel).rounding(8.0).inner_margin(egui::Margin::same(10.0)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&it.name).strong());
                        ui.colored_label(if it.enabled { pal.good } else { pal.muted }, if it.enabled { "Включено" } else { "Отключено" });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Удалить").clicked() { del = Some(i); }
                            if ui.button(if it.enabled { "Отключить" } else { "Включить" }).clicked() { action = Some((i, !it.enabled)); }
                        });
                    });
                    ui.label(RichText::new(&it.cmd).size(12.0).color(pal.muted));
                    ui.label(RichText::new(&it.loc).size(11.0).color(pal.muted));
                });
                ui.add_space(4.0);
            }
            if let Some((i, en)) = action { if native::startup_toggle(&items[i], en) { self.startup = native::startup_list(); } else { self.toast("Автозагрузка: отказано в доступе (HKLM нужен админ)".into()); } }
            if let Some(i) = del { if native::startup_delete(&items[i]) { self.startup = native::startup_list(); } else { self.toast("Удаление: отказано в доступе".into()); } }
        });
    }

    fn options_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let pal = self.pal; let mut s = self.settings(); let mut changed = false;
        ui.add_space(8.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0); ui.horizontal(|ui| { ui.add_space(8.0); ui.heading("Параметры"); });
            let section = |ui: &mut egui::Ui, title: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
                ui.add_space(8.0);
                egui::Frame::none().fill(pal.panel).rounding(10.0).inner_margin(egui::Margin::same(14.0)).show(ui, |ui| {
                    ui.label(RichText::new(title).strong().color(pal.accent)); ui.add_space(6.0); add(ui);
                });
            };
            section(ui, "🎨 Тема", &mut |ui| {
                ui.horizontal_wrapped(|ui| {
                    for t in THEMES {
                        let tp = palette(&Settings { theme: t.to_string(), accent: [80, 160, 255, 255], ..Default::default() });
                        let sel = s.theme == *t;
                        let b = egui::Button::new(RichText::new(*t).color(tp.fg)).fill(tp.bg).stroke(egui::Stroke::new(if sel { 2.0_f32 } else { 1.0_f32 }, if sel { tp.accent } else { tp.grid })).min_size(egui::vec2(130.0, 40.0));
                        if ui.add(b).clicked() { s.theme = t.to_string(); changed = true; }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Акцент:");
                    let mut c = Color32::from_rgba_unmultiplied(s.accent[0], s.accent[1], s.accent[2], s.accent[3]);
                    if ui.color_edit_button_srgba(&mut c).changed() { s.accent = c.to_array(); changed = true; }
                    ui.label("Масштаб:");
                    if ui.add(egui::Slider::new(&mut s.scale, 0.8..=1.5)).changed() { changed = true; }
                });
                if s.theme == "Своя" {
                    ui.separator();
                    ui.label(RichText::new("Редактор собственной темы").strong().color(pal.accent));
                    for (label, value) in [
                        ("Фон окна", &mut s.custom_bg), ("Панели", &mut s.custom_panel),
                        ("Текст", &mut s.custom_fg), ("Вторичный текст", &mut s.custom_muted),
                        ("Хорошая нагрузка", &mut s.custom_good), ("Средняя нагрузка", &mut s.custom_warn),
                        ("Высокая нагрузка", &mut s.custom_bad), ("Сетка", &mut s.custom_grid),
                    ] {
                        let mut color = Color32::from_rgba_unmultiplied(value[0], value[1], value[2], value[3]);
                        ui.horizontal(|ui| {
                            ui.label(label);
                            if ui.color_edit_button_srgba(&mut color).changed() { *value = color.to_array(); changed = true; }
                        });
                    }
                }
            });
            section(ui, "⌨ Горячая клавиша вызова (оверлей: Ctrl+Alt+O)", &mut |ui| {
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut s.hotkey.ctrl, "Ctrl").changed();
                    changed |= ui.checkbox(&mut s.hotkey.alt, "Alt").changed();
                    changed |= ui.checkbox(&mut s.hotkey.shift, "Shift").changed();
                    changed |= ui.checkbox(&mut s.hotkey.win, "Win").changed();
                    let keys: Vec<String> = ('A'..='Z').map(|c| c.to_string()).chain((1..=12).map(|n| format!("F{}", n))).collect();
                    egui::ComboBox::from_id_salt("hk").selected_text(&s.hotkey.key).show_ui(ui, |ui| {
                        for k in keys { if ui.selectable_label(s.hotkey.key == k, &k).clicked() { s.hotkey.key = k; changed = true; } }
                    });
                });
                ui.label(RichText::new("Работает даже когда приложение в фоне.").size(12.0).color(pal.muted));
            });
            section(ui, "📌 Мини-оверлей", &mut |ui| {
                changed |= ui.checkbox(&mut s.overlay, "Показывать поверх всех окон").changed();
                ui.horizontal(|ui| { ui.label("Прозрачность:"); changed |= ui.add(egui::Slider::new(&mut s.overlay_alpha, 60..=255)).changed(); });
                changed |= ui.checkbox(&mut s.overlay_click_through, "Клики сквозь оверлей (нельзя перетащить)").changed();
                changed |= ui.checkbox(&mut s.fps_auto, "FPS: авто-attach к игре на переднем плане (PresentMon)").changed();
            });
            section(ui, "⚙ Поведение", &mut |ui| {
                changed |= ui.checkbox(&mut s.start_hidden, "Запускать свёрнутым в фон").changed();
                changed |= ui.checkbox(&mut s.close_to_bg, "Крестик сворачивает в фон (выход — Файл → Выход)").changed();
                changed |= ui.checkbox(&mut s.pause_on_ctrl, "Удержание Ctrl приостанавливает обновление (как в оригинале)").changed();
                changed |= ui.checkbox(&mut s.highlight_spikes, "Подсвечивать всплески CPU/Диск/GPU и новые процессы").changed();
                ui.horizontal(|ui| {
                    ui.label("Интервал обновления:");
                    if ui.add(egui::Slider::new(&mut s.interval_ms, 500..=2000).suffix(" мс")).changed() { changed = true; self.cmd(Cmd::Interval(s.interval_ms)); }
                });
                if ui.button("🛡 Перезапустить от администратора").clicked() { self.restart_elevated(ctx); }
            });
            ui.add_space(12.0);
        });
        if changed { let hk_changed = s.hotkey != self.settings().hotkey; *self.st.lock().unwrap() = s; self.mark_dirty(); if hk_changed { let _ = self.hk_tx.send(self.settings().hotkey); } }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let pal = self.pal;
        match std::mem::replace(&mut self.dialog, Dialog::None) {
            Dialog::None => {}
            Dialog::Run => {
                let mut open = true;
                egui::Window::new("Выполнить новую задачу").open(&mut open).anchor(Align2::CENTER_CENTER, [0.0, -60.0]).collapsible(false).resizable(false).show(ctx, |ui| {
                    ui.label("Введите имя программы, папки, документа или ресурса:");
                    let re = ui.add(egui::TextEdit::singleline(&mut self.run_cmd).desired_width(380.0));
                    re.request_focus();
                    ui.checkbox(&mut self.run_admin, "С правами администратора");
                    ui.horizontal(|ui| {
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("ОК").clicked() || enter {
                            if native::run_task(&self.run_cmd, self.run_admin) { self.dialog = Dialog::None; self.run_cmd.clear(); return; }
                            self.toast("Не удалось запустить. Проверьте команду.".into());
                        }
                        if ui.button("Отмена").clicked() { self.dialog = Dialog::None; return; }
                    });
                    self.dialog = Dialog::Run;
                });
                if !open { self.dialog = Dialog::None; }
            }
            Dialog::ConfirmKill(pids, tree) => {
                let mut open = true;
                egui::Window::new("Подтверждение").open(&mut open).anchor(Align2::CENTER_CENTER, [0.0, -60.0]).collapsible(false).show(ctx, |ui| {
                    let names: Vec<String> = self.snap.procs.iter().filter(|p| pids.contains(&p.pid)).map(|p| p.name.clone()).collect();
                    let critical = self.snap.procs.iter().any(|p| pids.contains(&p.pid) && p.is_windows &&
                        ["csrss.exe", "wininit.exe", "services.exe", "lsass.exe", "smss.exe", "winlogon.exe"].contains(&p.name.to_lowercase().as_str()));
                    ui.label(if tree { format!("Завершить дерево процессов ({} корней)? Дочерние процессы тоже будут убиты.", pids.len()) } else { format!("Завершить {} процессов?", pids.len()) });
                    ui.label(RichText::new(names.join(", ")).color(pal.muted).size(12.0));
                    if critical { ui.colored_label(pal.bad, "⚠ Это критический системный процесс — Windows может упасть (BSOD)!"); }
                    ui.label(RichText::new("Несохранённые данные будут потеряны.").size(12.0).color(pal.warn));
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new("Завершить").color(Color32::WHITE)).fill(pal.bad)).clicked() {
                            self.cmd(if tree { Cmd::KillTree(pids.clone()) } else { Cmd::Kill(pids.clone()) });
                            self.dialog = Dialog::None; return;
                        }
                        if ui.button("Отмена").clicked() { self.dialog = Dialog::None; return; }
                    });
                    self.dialog = Dialog::ConfirmKill(pids, tree);
                });
                if !open { self.dialog = Dialog::None; }
            }
            Dialog::Affinity(pid, mut mask, sys) => {
                let mut open = true;
                egui::Window::new(format!("Сходство — PID {}", pid)).open(&mut open).collapsible(false).show(ctx, |ui| {
                    ui.label("Разрешённые логические процессоры:");
                    egui::Grid::new("aff").num_columns(8).show(ui, |ui| {
                        let n = (sys as u128).count_ones().min(64);
                        let ncores = (0..64).filter(|i| sys & (1usize << i) != 0).count();
                        let mut c = 0;
                        for i in 0..64 {
                            if sys & (1usize << i) == 0 { continue; }
                            let mut on = mask & (1usize << i) != 0;
                            if ui.checkbox(&mut on, format!("CPU {}", i)).changed() { if on { mask |= 1 << i; } else { mask &= !(1 << i); } }
                            c += 1; if c % 8 == 0 { ui.end_row(); }
                            if c >= ncores { break; }
                        }
                        let _ = n;
                    });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(mask != 0, egui::Button::new("Применить")).clicked() { self.cmd(Cmd::Affinity(pid, mask)); self.dialog = Dialog::None; return; }
                        if ui.button("Отмена").clicked() { self.dialog = Dialog::None; return; }
                    });
                    self.dialog = Dialog::Affinity(pid, mask, sys);
                });
                if !open { self.dialog = Dialog::None; }
            }
            Dialog::Details(pid) => {
                let mut open = true;
                if let Some(p) = self.snap.procs.iter().find(|p| p.pid == pid).cloned() {
                    let parent = self.snap.procs.iter().find(|x| x.pid == p.ppid).map(|x| format!("{} ({})", x.name, x.pid)).unwrap_or_else(|| p.ppid.to_string());
                    egui::Window::new(format!("Подробно — {}", p.name)).open(&mut open).collapsible(false).resizable(true).default_width(460.0).show(ctx, |ui| {
                        egui::Grid::new("det").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                            let mut kv = |k: &str, v: String| { ui.label(RichText::new(k).color(pal.muted)); ui.label(v); ui.end_row(); };
                            kv("PID", p.pid.to_string()); kv("Родитель", parent);
                            kv("Путь", if p.path.is_empty() { "н/д (защищённый процесс)".into() } else { p.path.clone() });
                            kv("Приоритет", prio_name(p.prio).into());
                            kv("Потоки / дескрипторы", format!("{} / {}", p.threads, p.handles));
                            kv("Память (рабочий набор)", fmt_bytes(p.mem));
                            kv("Диск I/O всего", format!("чтение {} · запись {}", fmt_bytes(p.io_read), fmt_bytes(p.io_write)));
                            kv("Статус", if p.suspended { "Приостановлен ❄".into() } else { "Работает".into() });
                        });
                        ui.horizontal(|ui| {
                            if ui.button("📂 Расположение").clicked() { native::open_location(&p.path); }
                            if ui.button("🌐 В интернете").clicked() { native::search_online(&p.name); }
                        });
                    });
                }
                if open { self.dialog = Dialog::Details(pid); }
            }
            Dialog::About => {
                let mut open = true;
                egui::Window::new("О программе").open(&mut open).collapsible(false).show(ctx, |ui| {
                    ui.heading("Rust Task Manager 1.0");
                    ui.label("Rust + egui + Win32. Данные: Toolhelp/PDH/NVML и встроенный NVMe SMART.");
                    ui.label(RichText::new("Хоткеи: Ctrl+Alt+M — показать/скрыть · Ctrl+Alt+O — оверлей\nCtrl (удерж.) — пауза · Del — снять задачу · Ctrl+F — поиск\nShift/Ctrl+клик — множественное выделение").size(12.0).color(pal.muted));
                    ui.label(RichText::new(r"Настройки и журналы: %APPDATA%\RtaskManazer. Датчики: Windows Storage API / NVMe SMART, Windows WMI/ACPI и NVML. Наличие отдельных температур зависит от того, что публикуют драйверы и прошивка.").size(12.0).color(pal.muted));
                });
                if open { self.dialog = Dialog::About; }
            }
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() { return; }
        let pal = self.pal;
        egui::Area::new(egui::Id::new("toasts")).anchor(Align2::RIGHT_BOTTOM, [-14.0, -48.0]).interactable(false).show(ctx, |ui| {
            for (t, when) in self.toasts.iter().rev().take(4) {
                let a = (1.0 - when.elapsed().as_secs_f32() / 4.0).clamp(0.0, 1.0);
                egui::Frame::none().fill(pal.panel.gamma_multiply(a)).rounding(8.0).inner_margin(egui::Margin::same(10.0))
                    .stroke(egui::Stroke::new(1.0_f32, pal.accent.gamma_multiply(a))).show(ui, |ui| {
                        ui.label(RichText::new(t).color(pal.fg.gamma_multiply(a)).size(12.5));
                    });
                ui.add_space(4.0);
            }
        });
    }
}
