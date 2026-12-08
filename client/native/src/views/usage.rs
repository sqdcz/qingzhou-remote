//! 中继用量与自愿捐赠。

use egui::{ColorImage, TextureHandle, TextureOptions, Ui, Vec2};

use crate::app::State;
use crate::views::page_head;

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    page_head(ui, &pal, "用量与捐赠", "你可以自愿扫码支持轻舟的开发与维护。");
    if st.usage.loaded {
        let used_gb = st.usage.trial_used as f64 / 1_000_000_000.0;
        ui.label(format!("已记录的中继流量：{used_gb:.2} GB"));
    } else {
        ui.label("连接服务器后同步中继用量");
    }
    ui.add_space(12.0);
    ui.heading("自愿捐赠");
    let id = egui::Id::new("donation-qr");
    let texture = ui.ctx().data_mut(|data| data.get_temp::<TextureHandle>(id));
    let texture = texture.or_else(|| {
        let qr = eframe::icon_data::from_png_bytes(include_bytes!("../../../../website/donation.png")).ok()?;
        let image = ColorImage::from_rgba_unmultiplied([qr.width as usize, qr.height as usize], &qr.rgba);
        let texture = ui.ctx().load_texture("donation-qr", image, TextureOptions::NEAREST);
        ui.ctx().data_mut(|data| data.insert_temp(id, texture.clone()));
        Some(texture)
    });
    if let Some(texture) = texture {
        ui.add(egui::Image::new(&texture).max_size(Vec2::splat(ui.available_width().min(300.0))));
    } else {
        ui.label("捐赠二维码加载失败");
    }
}
