//! CargoDeck Capture v2.0 Flight-Deck Overlay Renderer (`cd-overlay`).
//! Pure Rust CPU vector renderer (`tiny-skia` + `cosmic-text` + `wuff`) delivering
//! 1:1 visual and mathematical parity with Overlay.cs on both Windows (`UpdateLayeredWindow`)
//! and Linux Wayland (`wl_shm` `Argb8888`).

pub mod cargo3d;
pub mod palette;
pub mod renderer;
pub mod state;

pub use cargo3d::render_iso_stage;
pub use palette::{
    parse_hex_rgb, rgba_color, zone_position, OverlayPal, OverlayTheme, DARK_PAL, LIGHT_PAL,
    STOP_COLS,
};
pub use renderer::{OverlayRenderer, RenderedOverlay};
pub use state::{sample_test_data, HitZone, OverlaySnapshot};
