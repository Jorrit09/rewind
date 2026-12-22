#![cfg(windows)]

mod activity;
mod audio;
mod autostart;
mod banner;
mod capture;
mod child;
mod cleanup;
mod clock;
mod com;
mod disk;
mod elevation;
mod event;
mod fatal;
mod frame;
mod games;
mod gpu;
mod hotkeys;
mod icon;
mod instance;
mod region;
mod registry;
mod remote;
mod replace;
mod shell;
mod shutdown;
mod system_events;
mod thread;
mod trash;
mod tray;
mod usage;
mod watch;
mod win;

pub use activity::{CpuMeter, fullscreen_app, on_battery, own_window_in_front};
pub use audio::{AudioError, WasapiAudio};
pub use autostart::{AutostartError, StartupListAutostart, TaskSchedulerAutostart};
pub use banner::{Banner, BannerPoster};
pub use capture::{CaptureError, GpuFrame, WgcCapture};
pub use child::ChildProcess;
pub use cleanup::remove_later;
pub use clock::{local_time, local_time_at, now};
pub use disk::{DiskSpace, disk_space};
pub use elevation::running_as_admin;
pub use fatal::on_fatal_exception;
pub use frame::{WindowFrame, apply_backdrop};
pub use games::{GameDetectorError, WinGameDetector};
pub use gpu::encoder_gpu;
pub use hotkeys::WinHotkeys;
pub use icon::{IconImage, exe_icon};
pub use instance::{InstanceLock, instance_running, single_instance};
pub use region::date_order;
pub use remote::{
    AppListener, AppMessage, ask_app_to_quit, ask_running_to_quit, install_recorder_update,
    recorder_status, recorder_update, set_recorder_paused, show_running_app,
};
pub use replace::{ReplaceError, replace_file};
pub use shell::{open_app, open_file, open_folder, open_link, open_settings, show_in_folder};
pub use shutdown::{on_console_stop, stop_finished};
pub use system_events::SystemEvents;
pub use thread::{enter_background_mode, enter_idle_process_mode};
pub use trash::{Trashed, move_to_trash};
pub use tray::{InfoLines, Tray, TrayHandler, TrayPoster, TrayUpdates};
pub use usage::{ProcessUsage, process_usage};
pub use watch::{ChangeHandler, FileWatch};
