use egui::{RichText, Color32};
use crate::app::TaskApp;

pub fn show(app: &mut TaskApp, ctx: &egui::Context) {
    let st = app.settings(); let pal = app.pal; let s = app.snap.clone();
    let id = egui::ViewportId::from_hash_of("rtm_overlay");
    let builder = egui::ViewportBuilder::default()
        .with_title("RTM Overlay").with_decorations(false).with_always_on_top(true)
        .with_resizable(false).with_inner_size([228.0, 148.0])
        .with_transparent(true).with_mouse_passthrough(st.overlay_click_through)
        .with_taskbar(false);
    ctx.show_viewport_immediate(id, builder, |ctx, _class| {
        if ctx.input(|i| i.viewport().close_requested()) { app.update_settings(|s| s.overlay = false); return; }
        let alpha = st.overlay_alpha;
        egui::CentralPanel::default().frame(egui::Frame::none()
            .fill(Color32::from_black_alpha(alpha)).rounding(12.0)
            .inner_margin(egui::Margin::same(12.0))
            .stroke(egui::Stroke::new(1.0, pal.accent.gamma_multiply(0.5)))).show(ctx, |ui| {
            let mem = if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 * 100.0 } else { 0.0 };
            let bar = |ui: &mut egui::Ui, name: &str, v: f32, c: Color32, text: String| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).size(12.0).color(Color32::from_gray(200)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { ui.label(RichText::new(text).size(13.0).strong().color(Color32::WHITE)); });
                });
                let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 5.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 3.0, Color32::from_white_alpha(30));
                let mut f = r; f.set_width(r.width() * (v / 100.0).clamp(0.0, 1.0));
                ui.painter().rect_filled(f, 3.0, c);
                ui.add_space(3.0);
            };
            bar(ui, "CPU", s.cpu, pal.accent, format!("{:.0}%  {}", s.cpu, s.cpu_temp.map(|t| format!("{:.0}°", t)).unwrap_or_default()));
            bar(ui, "RAM", mem, pal.good, format!("{:.0}%", mem));
            bar(ui, "GPU", s.gpu, pal.warn, format!("{:.0}%  {}", s.gpu, s.gpu_temp.map(|t| format!("{:.0}°", t)).unwrap_or_default()));
            ui.horizontal(|ui| {
                ui.label(RichText::new("FPS").size(12.0).color(Color32::from_gray(200)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let t = match s.fps.fps { Some(f) => RichText::new(format!("{:.0}", f)).size(15.0).strong().color(pal.good), None => RichText::new("н/д").size(12.0).color(Color32::from_gray(140)) };
                    ui.label(t).on_hover_text(format!("{} — {}", s.fps.target, s.fps.status));
                });
            });
            if !st.overlay_click_through {
                let r = ui.interact(ui.max_rect(), egui::Id::new("ovl_drag"), egui::Sense::drag());
                if r.dragged() { ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag); }
                r.context_menu(|ui| {
                    if ui.button("✖ Закрыть оверлей").clicked() { app.update_settings(|s| s.overlay = false); ui.close_menu(); }
                    if ui.button("🖱 Клики сквозь окна").clicked() { app.update_settings(|s| s.overlay_click_through = true); ui.close_menu(); }
                    if ui.button("🎯 FPS: авто").clicked() { app.cmd(crate::sampler::Cmd::FpsManual(None)); ui.close_menu(); }
                });
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    });
}