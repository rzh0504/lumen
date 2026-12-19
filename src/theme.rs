use lumen::core::settings::CanvasColor;

pub struct Palette {
    pub surface: u32,
    pub surface_elevated: u32,
    pub surface_hover: u32,
    pub item_hover: u32,
    pub surface_active: u32,
    pub control_bg: u32,
    pub border: u32,
    pub border_strong: u32,
    pub text: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_text: u32,
    pub danger: u32,
    pub success: u32,
    pub close_hover: u32,
    pub filmstrip_bg: u32,
    pub toast_success_bg: u32,
    pub toast_success_border: u32,
    pub toast_error_bg: u32,
    pub toast_error_border: u32,
    pub title_action_bg: u32,
    pub title_action_hover: u32,
    pub slider_track: u32,
    pub slider_knob: u32,
}

const DARK: Palette = Palette {
    surface: 0x202020,
    surface_elevated: 0x2B2B2B,
    surface_hover: 0x2E2E2E,
    item_hover: 0x363636,
    surface_active: 0x3A3A3A,
    control_bg: 0x1C1C1C,
    border: 0x2E2E2E,
    border_strong: 0x3D3D3D,
    text: 0xD4D4D4,
    text_secondary: 0xA6A6A6,
    text_muted: 0x808080,
    accent: 0x60CDFF,
    accent_hover: 0x81D8FF,
    accent_text: 0x071B26,
    danger: 0xFF9AA4,
    success: 0x8BD48B,
    close_hover: 0xC42B1C,
    filmstrip_bg: 0x1C1C1C,
    toast_success_bg: 0x2F3D2C,
    toast_success_border: 0x44583F,
    toast_error_bg: 0x3D2528,
    toast_error_border: 0x6B343B,
    title_action_bg: 0x2C2C2C,
    title_action_hover: 0x383838,
    slider_track: 0x4A4A4A,
    slider_knob: 0xD4D4D4,
};

pub fn palette() -> &'static Palette {
    &DARK
}

pub fn canvas_color(color: CanvasColor) -> u32 {
    match color {
        CanvasColor::Dark => 0x181818,
        CanvasColor::Black => 0x000000,
        CanvasColor::Gray => 0x2B2D31,
        CanvasColor::Light => 0xF5F5F5,
    }
}
