use egui::RichText;
use crate::app::TaskApp;
use crate::model::*;

/// Рисует историю на всю ширину доступной области. Раньше X масштабировался
/// через HIST даже для короткой очереди, поэтому новые графики были прижаты
/// к левому краю и выглядели сломанными до заполнения всех 120 точек.
pub fn graph(ui: &mut egui::Ui, w: f32, h: f32, data: &Hist, max: f32, color: egui::Color32, pal: &Palette) {
    graph_range(ui, w, h, data, 0.0, max.max(0.001), color, pal);
}

/// Температуры удобнее смотреть в локальном диапазоне: шкала от нуля
/// визуально сплющивает колебания на 3–8 градусов.
pub fn graph_auto(ui: &mut egui::Ui, w: f32, h: f32, data: &Hist, color: egui::Color32, pal: &Palette) {
    let mut min_value = f32::INFINITY;
    let mut max_value = f32::NEG_INFINITY;
    for value in data.iter().copied().filter(|v| v.is_finite()) {
        min_value = min_value.min(value);
        max_value = max_value.max(value);
    }
    if !min_value.is_finite() || !max_value.is_finite() {
        graph_range(ui, w, h, data, 0.0, 1.0, color, pal);
        return;
    }
    let spread = (max_value - min_value).max(2.0);
    let padding = (spread * 0.18).max(1.0);
    graph_range(ui, w, h, data, min_value - padding, max_value + padding, color, pal);
}

fn graph_range(
    ui: &mut egui::Ui,
    w: f32,
    h: f32,
    data: &Hist,
    min: f32,
    max: f32,
    color: egui::Color32,
    pal: &Palette,
) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w.max(1.0), h.max(1.0)), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 7.0, pal.panel);

    for i in 1..4 {
        let y = rect.top() + rect.height() * i as f32 / 4.0;
        p.line_segment(
            [egui::pos2(rect.left() + 1.0, y), egui::pos2(rect.right() - 1.0, y)],
            egui::Stroke::new(1.0_f32, pal.grid),
        );
    }

    let values: Vec<f32> = data.iter().copied().filter(|v| v.is_finite()).collect();
    let range = (max - min).max(0.001);
    if values.len() > 1 {
        let last = (values.len() - 1) as f32;
        let pts: Vec<egui::Pos2> = values.iter().enumerate().map(|(i, v)| {
            let x = rect.left() + rect.width() * i as f32 / last;
            let y = rect.bottom() - rect.height() * ((*v - min) / range).clamp(0.0, 1.0);
            egui::pos2(x, y)
        }).collect();

        let mut fill = pts.clone();
        fill.push(egui::pos2(rect.right(), rect.bottom()));
        fill.push(egui::pos2(rect.left(), rect.bottom()));
        p.add(egui::epaint::PathShape {
            points: fill,
            closed: true,
            fill: color.gamma_multiply(0.16),
            stroke: egui::epaint::PathStroke::NONE,
        });
        p.add(egui::Shape::line(pts.clone(), egui::Stroke::new(1.8_f32, color)));
        if let Some(last) = pts.last() {
            p.circle_filled(*last, 2.8, color);
        }
    } else if values.len() == 1 {
        let y = rect.bottom() - rect.height() * ((values[0] - min) / range).clamp(0.0, 1.0);
        p.circle_filled(egui::pos2(rect.right() - 4.0, y), 2.8, color);
    } else {
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Ожидание данных…",
            egui::FontId::proportional(11.0),
            pal.muted,
        );
    }
    // Масштаб под графиком/в шапке не нужен: значение диапазона явно видно
    // в автоматическом масштабировании, а сетка остаётся визуально чистой.
    p.rect_stroke(rect, 7.0, egui::Stroke::new(1.0_f32, pal.grid));
}

fn stat(ui: &mut egui::Ui, pal: &Palette, k: &str, v: String) {
    ui.vertical(|ui| {
        ui.label(RichText::new(k).size(11.0).color(pal.muted));
        ui.label(RichText::new(v).size(17.0).strong());
    });
}

fn temp_text(value: Option<f32>, status: &str) -> String {
    value.map(|t| format!("{:.1} °C", t)).unwrap_or_else(|| {
        if status.is_empty() { "нет данных датчика".into() } else { status.to_string() }
    })
}

pub fn ui(app: &mut TaskApp, ui: &mut egui::Ui) {
    let pal = app.pal;
    let s = &app.snap;
    let mem_pct = if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 * 100.0 } else { 0.0 };

    // Компактная горизонтальная навигация вместо постоянно занимающего место
    // левого сайдбара. На узком окне вкладки прокручиваются по горизонтали.
    let mut pages: Vec<(String, String)> = vec![
        ("ЦП".into(), format!("{:.0}%", s.cpu)),
        ("Память".into(), format!("{:.0}%", mem_pct)),
        ("GPU".into(), format!("{:.0}%", s.gpu)),
    ];
    for d in &s.drives {
        pages.push((format!("Диск {}", d.index), d.bus.clone()));
    }
    pages.push(("Сеть".into(), String::new()));
    pages.push(("Температуры".into(), String::new()));
    if app.perf_page >= pages.len() { app.perf_page = pages.len().saturating_sub(1); }

    egui::ScrollArea::horizontal().id_salt("perfnav").show(ui, |ui| {
        ui.horizontal(|ui| {
            for (i, (name, value)) in pages.iter().enumerate() {
                let selected = app.perf_page == i;
                let text = if value.is_empty() { name.clone() } else { format!("{}  ·  {}", name, value) };
                let button = egui::Button::new(RichText::new(text).color(if selected { pal.accent } else { pal.fg }))
                    .fill(if selected { pal.sel } else { pal.panel })
                    .stroke(egui::Stroke::new(1.0_f32, if selected { pal.accent } else { pal.grid }));
                if ui.add(button).clicked() { app.perf_page = i; }
            }
        });
    });
    ui.separator();

    let page = app.perf_page;
    egui::ScrollArea::vertical().id_salt("perfbody").show(ui, |ui| {
        ui.add_space(8.0);
        let w = ui.available_width().max(120.0);
        if page == 0 {
            ui.heading(format!("ЦП  ·  {:.0}%  ·  {}", s.cpu, temp_text(s.cpu_temp, "Температура CPU недоступна через системный датчик")));
            graph(ui, w, 190.0, &s.hist_cpu, 100.0, pal.accent, &pal);
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                stat(ui, &pal, "Использование", format!("{:.1}%", s.cpu)); ui.add_space(24.0);
                stat(ui, &pal, "Частота", format!("{:.2} ГГц", s.cpu_mhz as f32 / 1000.0)); ui.add_space(24.0);
                stat(ui, &pal, "Логических ядер", s.cores.to_string()); ui.add_space(24.0);
                stat(ui, &pal, "Процессы", s.procs.len().to_string()); ui.add_space(24.0);
                stat(ui, &pal, "Потоки", s.threads.to_string()); ui.add_space(24.0);
                stat(ui, &pal, "Дескрипторы", s.handles.to_string()); ui.add_space(24.0);
                stat(ui, &pal, "Время работы", fmt_uptime(s.uptime_s));
            });
            ui.add_space(12.0);
            ui.label(RichText::new("По логическим ядрам").color(pal.muted).strong());
            ui.horizontal_wrapped(|ui| {
                for (i, (v, h)) in s.per_core.iter().enumerate() {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("{} · {:.0}%", i, v)).size(10.0).color(pal.muted));
                        graph(ui, 100.0, 52.0, h, 100.0, pal.accent, &pal);
                    });
                }
            });
        } else if page == 1 {
            ui.heading(format!("Память  ·  {} / {}  ({:.0}%)", fmt_bytes(s.mem_used), fmt_bytes(s.mem_total), mem_pct));
            graph(ui, w, 190.0, &s.hist_mem, 100.0, pal.good, &pal);
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                stat(ui, &pal, "Используется", fmt_bytes(s.mem_used)); ui.add_space(24.0);
                stat(ui, &pal, "Доступно", fmt_bytes(s.mem_avail)); ui.add_space(24.0);
                stat(ui, &pal, "Выделено (commit)", format!("{} / {}", fmt_bytes(s.commit_used), fmt_bytes(s.commit_total)));
            });
        } else if page == 2 {
            let name = s.nv.first().map(|g| g.name.clone()).unwrap_or_else(|| "GPU (PDH GPU Engine)".into());
            ui.heading(format!("{}  ·  {:.0}%  ·  {}", name, s.gpu, temp_text(s.gpu_temp, "Температурный датчик не предоставлен драйвером")));
            graph(ui, w, 180.0, &s.hist_gpu, 100.0, pal.warn, &pal);
            ui.add_space(10.0);
            if let Some(g) = s.nv.first() {
                ui.horizontal_wrapped(|ui| {
                    stat(ui, &pal, "Температура (NVML)", g.temp.map(|t| format!("{:.1} °C", t)).unwrap_or_else(|| "нет данных".into())); ui.add_space(24.0);
                    stat(ui, &pal, "VRAM", format!("{} / {}", fmt_bytes(g.vram_used), fmt_bytes(g.vram_total))); ui.add_space(24.0);
                    stat(ui, &pal, "Драйвер", g.driver.clone());
                });
                ui.add_space(8.0);
            } else if s.gpu_temp.is_none() {
                ui.colored_label(pal.muted, "Температура GPU не доступна через установленный драйвер. Для NVIDIA используется NVML; поддержка AMD/Intel зависит от драйвера.");
            }
            ui.label(RichText::new("Загрузка по движкам GPU").color(pal.muted));
            ui.horizontal_wrapped(|ui| {
                for (name, v, h) in &s.gpu_engines {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("{} · {:.0}%", name, v)).size(11.0).color(pal.muted));
                        graph(ui, 160.0, 60.0, h, 100.0, pal.warn, &pal);
                    });
                }
            });
        } else if page >= 3 && page - 3 < s.drives.len() {
            let d = &s.drives[page - 3];
            ui.heading(format!("{}  ·  {}  ·  {}", d.model, d.bus, fmt_bytes(d.size)));
            ui.horizontal_wrapped(|ui| {
                stat(ui, &pal, "Температура", temp_text(d.temp, &d.temp_status)); ui.add_space(24.0);
                stat(ui, &pal, "Активное время", format!("{:.0}%", d.active));
            });
            if d.temp.is_some() {
                ui.add_space(8.0);
                ui.label(RichText::new("История температуры · °C").color(pal.muted));
                graph_auto(ui, w, 100.0, &d.hist_temp, pal.warn, &pal);
            }
            ui.add_space(8.0);
            ui.label(RichText::new(format!("Чтение: {}", fmt_rate(d.read))).color(pal.muted));
            graph(ui, w, 125.0, &d.hist_r, (d.hist_r.iter().cloned().fold(0.05f32, f32::max) * 1.25).max(0.05), pal.accent, &pal);
            ui.label(RichText::new(format!("Запись: {}", fmt_rate(d.write))).color(pal.muted));
            graph(ui, w, 125.0, &d.hist_w, (d.hist_w.iter().cloned().fold(0.05f32, f32::max) * 1.25).max(0.05), pal.bad, &pal);
        } else if page == 3 + s.drives.len() {
            ui.heading("Сеть");
            ui.label(RichText::new(format!("Отправка: {}   ·   Приём: {}", fmt_rate(s.net_send), fmt_rate(s.net_recv))).color(pal.muted));
            ui.label(RichText::new("Отправка · МБ/с").color(pal.muted));
            graph(ui, w, 145.0, &s.hist_ns, (s.hist_ns.iter().cloned().fold(0.05f32, f32::max) * 1.25).max(0.05), pal.accent, &pal);
            ui.add_space(8.0);
            ui.label(RichText::new("Приём · МБ/с").color(pal.muted));
            graph(ui, w, 145.0, &s.hist_nr, (s.hist_nr.iter().cloned().fold(0.05f32, f32::max) * 1.25).max(0.05), pal.good, &pal);
            ui.add_space(8.0);
            for a in &s.adapters {
                ui.label(format!("{}  ·  {} Мбит/с  ·  {}", a.name, a.speed / 1_000_000, if a.up { "подключено" } else { "—" }));
            }
        } else {
            ui.heading("Температуры компонентов");
            ui.label(RichText::new("Данные обновляются автоматически примерно раз в 2 секунды.").size(12.0).color(pal.muted));
            ui.add_space(10.0);

            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Процессор").color(pal.muted));
                        ui.heading(temp_text(s.cpu_temp, "нет системного датчика"));
                    });
                });
                if s.cpu_temp.is_some() { graph_auto(ui, w - 24.0, 82.0, &s.cpu_temp_hist, pal.accent, &pal); }
            });
            ui.add_space(6.0);

            ui.group(|ui| {
                ui.label(RichText::new("Видеокарта").color(pal.muted));
                ui.heading(temp_text(s.gpu_temp, "нет данных от драйвера"));
                if s.gpu_temp.is_some() { graph_auto(ui, w - 24.0, 82.0, &s.gpu_temp_hist, pal.warn, &pal); }
            });
            ui.add_space(6.0);

            if !s.drives.is_empty() {
                ui.label(RichText::new("Накопители").color(pal.accent).strong());
                for d in &s.drives {
                    ui.group(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&d.model).strong());
                            ui.label(RichText::new(format!("{}  ·  {}", d.bus, temp_text(d.temp, &d.temp_status))).color(pal.muted));
                        });
                        if d.temp.is_some() { graph_auto(ui, w - 24.0, 76.0, &d.hist_temp, pal.good, &pal); }
                    });
                    ui.add_space(4.0);
                }
            }

            if !s.sensors.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("Дополнительные датчики").color(pal.accent).strong());
                for grp in ["CPU", "GPU", "Диски", "Система"] {
                    let sensors: Vec<&Sensor> = s.sensors.iter().filter(|x| x.group == grp).collect();
                    if sensors.is_empty() { continue; }
                    ui.label(RichText::new(grp).strong().color(pal.muted));
                    for sensor in sensors {
                        ui.group(|ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(&sensor.label);
                                ui.label(RichText::new(format!("{:.1} °C", sensor.value)).strong().color(if sensor.value >= 85.0 { pal.bad } else if sensor.value >= 70.0 { pal.warn } else { pal.fg }));
                                ui.label(RichText::new(&sensor.source).size(10.0).color(pal.muted));
                            });
                            graph_auto(ui, w - 24.0, 60.0, &sensor.hist, pal.accent, &pal);
                        });
                    }
                }
            }

            if s.cpu_temp.is_none() && s.gpu_temp.is_none() && s.drives.iter().all(|d| d.temp.is_none()) && s.sensors.is_empty() {
                ui.add_space(8.0);
                ui.colored_label(pal.muted, "Пока нет доступных датчиков температуры. Для SSD используются Windows Storage API и NVMe SMART, для NVIDIA — NVML. Для CPU, AMD/Intel GPU и датчиков платы доступность зависит от поддержки со стороны драйвера/прошивки; отдельная утилита для этого не требуется.");
            }
        }
    });
}
