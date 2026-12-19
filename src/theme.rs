use lumen::core::settings::CanvasColor;

pub const PAGE_BG: u32 = 0x1B1B1B;
pub const SURFACE: u32 = 0x202020;
pub const SURFACE_ELEVATED: u32 = 0x2B2B2B;
pub const SURFACE_HOVER: u32 = 0x2E2E2E;
pub const SURFACE_ACTIVE: u32 = 0x3A3A3A;
pub const BORDER: u32 = 0x2E2E2E;
pub const BORDER_STRONG: u32 = 0x3D3D3D;
pub const TEXT: u32 = 0xFFFFFF;
pub const TEXT_SECONDARY: u32 = 0xD2D2D2;
pub const TEXT_MUTED: u32 = 0x9A9A9A;
pub const ACCENT: u32 = 0x60CDFF;
pub const ACCENT_HOVER: u32 = 0x81D8FF;
pub const ACCENT_TEXT: u32 = 0x071B26;
pub const DANGER: u32 = 0xFF9AA4;
pub const SUCCESS: u32 = 0x8BD48B;
pub const SWITCH_OFF: u32 = 0x3A3A3A;
pub const CLOSE_HOVER: u32 = 0xC42B1C;
pub const FILMSTRIP_BG: u32 = 0x1C1C1C;
pub const TOAST_SUCCESS_BG: u32 = 0x2F3D2C;
pub const TOAST_SUCCESS_BORDER: u32 = 0x44583F;
pub const TOAST_ERROR_BG: u32 = 0x3D2528;
pub const TOAST_ERROR_BORDER: u32 = 0x6B343B;

pub fn canvas_color(color: CanvasColor) -> u32 {
    match color {
        CanvasColor::Dark => 0x181818,
        CanvasColor::Black => 0x000000,
        CanvasColor::Gray => 0x2B2D31,
    }
}
