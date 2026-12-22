//! Tint the transparent SixM header with the active theme's text colour.

use eframe::egui::{Color32, Image, TextureHandle};
use revived_launcher::brand;

pub fn header_size(logo: &TextureHandle, height: f32) -> eframe::egui::Vec2 {
    let size = logo.resolution_vec2();
    size * (height / size.y)
}

pub fn header(logo: &TextureHandle, height: f32, ink: Color32) -> Image<'static> {
    Image::new((logo.id(), header_size(logo, height))).tint(ink).alt_text(brand::NAME)
}
