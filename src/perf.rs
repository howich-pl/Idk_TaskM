use egui::RichText;
use crate::app::TaskApp;
use crate::model::*;

pub fn graph(ui: &mut egui::Ui, w: f32, h: f32, data: &Hist, max: f32, color: egui::Color32, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 6.0, pal.panel);
    for i in 1..4 { let y = rect.top() + rect.height() * i as f32 / 4.0; p.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], egui::Stroke::new(1.0, pal.grid)); }
    if data.len() > 1 {
        let max = max.max(0.001);
        let pts: Vec<egui::Pos2> = data.iter().enumerate().map(|(i, v)| {
            egui::pos2(rect.left() + rect.width() * i as f32 / (HIST - 1) as f32,
                rect.bottom() - rect.height() * (v / max).clamp(0.0, 1.0))
        }).collect();
        let mut fill = pts.clone();
        fill.push(egui::pos2(rect.right(), rect.bottom())); fill.push(egui::pos2(pts[0].x, rect.bottom()));
        p.add(egui::epaint::PathShape { points: fill, closed: true, fill: color.gamma_multiply(0.18), stroke: egui::epaint::PathStroke::NONE });
        p.add(egui::Shape::line(pts, egui::Stroke::new(1.6, color)));
    }
    p.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, pal.grid));
}

fn stat(ui: &mut egui::Ui, pal: &Palette, k: &str, v: String) {
    ui.vertical(|ui| { ui.label(RichText::new(k).size(11.0).color(pal.muted)); ui.label(RichText::new(v).size(17.0).strong()); });
}

pub fn ui(app: &mut TaskApp, ui: &mut egui::Ui) {
    let pal = app.pal; let s = &app.snap;
    let mut pages: Vec<String> = vec!["ЦП".into(), "Память".into(), "GPU".into()];
    for d in &s.drives { pages.push(format!("Диск {} ({})", d.index, d.bus)); }
    pages.push("Сеть".into()); pages.push("🌡 Температуры".into());
    ui.columns(2, |cols| {
        cols[0].set_max_width(230.0);
        egui::ScrollArea::vertical().id_salt("perfnav").show(&mut cols[0], |ui| {
            ui.add_space(6.0);
            for (i, name) in pages.iter().enumerate() {
                let val = match i { 0 => format!("{:.0}%", s.cpu), 1 => format!("{:.0}%", if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 * 100.0 } else { 0.0 }), 2 => format!("{:.0}%", s.gpu), _ => String::new() };
                let sel = app.perf_page == i;
                let r = egui::Frame::none().fill(if sel { pal.sel } else { pal.panel }).rounding(8.0).inner_margin(egui::Margin::same(8.0)).show(ui, |ui| {
                    ui.horizontal(|ui| { ui.label(RichText::new(name).color(if sel { pal.accent } else { pal.fg })); ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { ui.label(RichText::new(val).size(12.0).color(pal.muted)); }); });
                    let h = match i { 0 => Some((&s.hist_cpu, 100.0)), 1 => Some((&s.hist_mem, 100.0)), 2 => Some((&s.hist_gpu, 100.0)), _ => None };
                    if let Some((hist, m)) = h { graph(ui, ui.available_width(), 34.0, hist, m, pal.accent, &pal); }
                }).response.interact(egui::Sense::click());
                if r.clicked() { app.perf_page = i; }
                ui.add_space(4.0);
            }
        });
        let ui = &mut cols[1];
        egui::ScrollArea::vertical().id_salt("perfbody").show(ui, |ui| {
            ui.add_space(6.0);
            let page = app.perf_page;
            let w = ui.available_width().max(300.0);
            if page == 0 {
                ui.heading(format!("ЦП  ·  {:.0}%  ·  {}°C", s.cpu, s.cpu_temp.map(|t| format!("{:.0}", t)).unwrap_or_else(|| "н/д".into())));
                graph(ui, w, 180.0, &s.hist_cpu, 100.0, pal.accent, &pal);
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    stat(ui, &pal, "Использование", format!("{:.1}%", s.cpu)); ui.add_space(24.0);
                    stat(ui, &pal, "Частота (базовая)", format!("{:.2} ГГц", s.cpu_mhz as f32 / 1000.0)); ui.add_space(24.0);
                    stat(ui, &pal, "Логических ядер", s.cores.to_string()); ui.add_space(24.0);
                    stat(ui, &pal, "Процессы", s.procs.len().to_string()); ui.add_space(24.0);
                    stat(ui, &pal, "Потоки", s.threads.to_string()); ui.add_space(24.0);
                    stat(ui, &pal, "Дескрипторы", s.handles.to_string()); ui.add_space(24.0);
                    stat(ui, &pal, "Время работы", fmt_uptime(s.uptime_s));
                });
                ui.add_space(10.0); ui.label(RichText::new("По ядрам:").color(pal.muted));
                ui.horizontal_wrapped(|ui| {
                    for (i, (v, h)) in s.per_core.iter().enumerate() {
                        ui.vertical(|ui| { ui.label(RichText::new(format!("{} · {:.0}%", i, v)).size(10.0).color(pal.muted)); graph(ui, 84.0, 48.0, h, 100.0, pal.accent, &pal); });
                    }
                });
            } else if page == 1 {
                let pct = if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 * 100.0 } else { 0.0 };
                ui.heading(format!("Память  ·  {} / {}  ({:.0}%)", fmt_bytes(s.mem_used), fmt_bytes(s.mem_total), pct));
                graph(ui, w, 180.0, &s.hist_mem, 100.0, pal.good, &pal);
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    stat(ui, &pal, "Используется", fmt_bytes(s.mem_used)); ui.add_space(24.0);
                    stat(ui, &pal, "Доступно", fmt_bytes(s.mem_avail)); ui.add_space(24.0);
                    stat(ui, &pal, "Выделено (commit)", format!("{} / {}", fmt_bytes(s.commit_used), fmt_bytes(s.commit_total)));
                });
            } else if page == 2 {
                let name = s.nv.first().map(|g| g.name.clone()).unwrap_or_else(|| "GPU (PDH GPU Engine)".into());
                ui.heading(format!("{}  ·  {:.0}%  ·  {}", name, s.gpu, s.gpu_temp.map(|t| format!("{:.0}°C", t)).unwrap_or_else(|| "н/д".into())));
                graph(ui, w, 170.0, &s.hist_gpu, 100.0, pal.warn, &pal);
                ui.add_space(8.0);
                if let Some(g) = s.nv.first() {
                    ui.horizontal_wrapped(|ui| {
                        stat(ui, &pal, "Температура (NVML)", g.temp.map(|t| format!("{:.0}°C", t)).unwrap_or_else(|| "н/д".into())); ui.add_space(24.0);
                        stat(ui, &pal, "VRAM", format!("{} / {}", fmt_bytes(g.vram_used), fmt_bytes(g.vram_total))); ui.add_space(24.0);
                        stat(ui, &pal, "Драйвер", g.driver.clone());
                    });
                    ui.add_space(8.0);
                } else if s.gpu_temp.is_none() {
                    ui.colored_label(pal.muted, "Температура AMD/Intel: запустите HWiNFO64 с Shared Memory — датчик подхватится автоматически.");
                }
                ui.label(RichText::new("По движкам:").color(pal.muted));
                ui.horizontal_wrapped(|ui| {
                    for (name, v, h) in &s.gpu_engines {
                        ui.vertical(|ui| { ui.label(RichText::new(format!("{} · {:.0}%", name, v)).size(11.0).color(pal.muted)); graph(ui, 150.0, 60.0, h, 100.0, pal.warn, &pal); });
                    }
                });
            } else if page - 3 < s.drives.len() {
                let d = &s.drives[page - 3];
                ui.heading(format!("{}  ·  {}  ·  {}", d.model, d.bus, fmt_bytes(d.size)));
                ui.horizontal(|ui| {
                    stat(ui, &pal, "Температура (NVMe SMART)", d.temp.map(|t| format!("{:.0}°C", t)).unwrap_or_else(|| if d.bus == "NVMe" { "н/д (нужен админ)".into() } else { "см. вкладку 🌡 (HWiNFO)".into() }));
                    ui.add_space(30.0); stat(ui, &pal, "Активное время", format!("{:.0}%", d.active));
                });
                ui.add_space(6.0);
                ui.label(RichText::new(format!("Чтение: {}", fmt_rate(d.read))).color(pal.muted));
                graph(ui, w, 110.0, &d.hist_r, (d.hist_r.iter().cloned().fold(1.0f32, f32::max) * 1.2).max(1.0), pal.accent, &pal);
                ui.label(RichText::new(format!("Запись: {}", fmt_rate(d.write))).color(pal.muted));
                graph(ui, w, 110.0, &d.hist_w, (d.hist_w.iter().cloned().fold(1.0f32, f32::max) * 1.2).max(1.0), pal.bad, &pal);
            } else if page == 3 + s.drives.len() {
                ui.heading("Сеть");
                ui.label(RichText::new(format!("Отправка: {}   Приём: {}", fmt_rate(s.net_send), fmt_rate(s.net_recv))).color(pal.muted));
                graph(ui, w, 150.0, &s.hist_ns, (s.hist_ns.iter().cloned().fold(0.5f32, f32::max) * 1.2), pal.accent, &pal);
                ui.add_space(4.0);
                graph(ui, w, 150.0, &s.hist_nr, (s.hist_nr.iter().cloned().fold(0.5f32, f32::max) * 1.2), pal.good, &pal);
                ui.add_space(8.0);
                for a in &s.adapters { ui.label(format!("{}  ·  {} Мбит/с  ·  {}", a.name, a.speed / 1_000_000, if a.up { "подключено" } else { "—" })); }
            } else {
                ui.heading("🌡 Температуры компонентов");
                let mut any = false;
                if let Some(t) = s.cpu_temp { any = true; ui.label(RichText::new(format!("ЦП: {:.1}°C  (HWiNFO)", t)).size(16.0)); }
                for g in &s.nv { any = true; ui.label(RichText::new(format!("{}: {}  (NVML)", g.name, g.temp.map(|t| format!("{:.1}°C", t)).unwrap_or_else(|| "н/д".into()))).size(16.0)); }
                for d in &s.drives { if let Some(t) = d.temp { any = true; ui.label(RichText::new(format!("{}: {:.0}°C  (NVMe SMART)", d.model, t)).size(16.0)); } }
                ui.add_space(8.0);
                for grp in ["CPU", "GPU", "Диски", "Система"] {
                    let ss: Vec<&Sensor> = s.sensors.iter().filter(|x| x.group == grp).collect();
                    if ss.is_empty() { continue; }
                    any = true;
                    ui.label(RichText::new(format!("— {} (HWiNFO) —", grp)).strong().color(pal.accent));
                    egui::Grid::new(format!("t{}", grp)).num_columns(2).spacing([20.0, 3.0]).show(ui, |ui| {
                        for x in ss { ui.label(RichText::new(&x.label).size(12.0)); ui.label(RichText::new(format!("{:.1}°C", x.value)).size(12.0).color(if x.value > 85.0 { pal.bad } else if x.value > 70.0 { pal.warn } else { pal.fg })); ui.end_row(); }
                    });
                    ui.add_space(6.0);
                }
                if !any {
                    ui.colored_label(pal.warn, "Датчики недоступны.");
                    ui.label("• NVMe (990 PRO): нажмите «Перезапустить от администратора» в Параметрах.\n• ЦП/плата/AMD GPU: установите HWiNFO64 → Settings → включите «Shared Memory Support» → запустите Sensors. Приложение подхватит всё само (без драйверов с нашей стороны).\n• NVIDIA GPU: работает нативно через NVML.");
                }
            }
        });
    });
}