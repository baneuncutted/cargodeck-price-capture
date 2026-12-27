pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod config;
pub mod deck;
pub mod flightnav;
pub mod gamelog;
pub mod i18n;
pub mod pending;
pub mod sound;
pub mod sync;
pub mod telemetry;
pub mod updater;

pub use config::{Config, ShipLocEntry};
pub use i18n::{detect_os_lang, Lang};
pub use pending::PendingQueue;
pub use sound::SoundKind;
pub use telemetry::{ServerHealthTracker, StopVisitTracker, TelemetryContract, TelemetryState, TelemetryStatus};
