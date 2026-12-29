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
mod picker;
mod player;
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
pub use audio::{AudioError, WasapiAudio, WasapiPlayback};
pub use autostart::{AutostartError, StartupListAutostart, TaskSchedulerAutostart};
pub use banner::{Banner, BannerPoster};
pub use capture::{CaptureError, GpuFrame, WgcCapture};
pub use child::ChildProcess;
pub use cleanup::remove_later;
pub use clock::{local_time, local_time_at, now};
pub use disk::{DiskSpace, disk_space, same_drive};
pub use elevation::running_as_admin;
pub use fatal::{calls, on_fatal_exception};
pub use frame::{WindowFrame, apply_backdrop};
pub use games::{GameDetectorError, Program, WinGameDetector, open_programs, window_exists};
pub use gpu::{encoder_gpu, graphics_card};
pub use hotkeys::{KeyListener, WinHotkeys};
pub use icon::{IconImage, exe_icon};
pub use instance::{InstanceLock, instance_running, single_instance};
pub use picker::{pick_folder, pick_program};
pub use player::{VideoDevice, VideoScreen, keep_screen_on};
pub use region::date_order;
pub use remote::{
    AppListener, AppMessage, announce_status, app_in_front, ask_app_to_quit, ask_running_to_quit,
    install_recorder_update, recorder_monitor, recorder_status, recorder_update,
    set_recorder_paused, show_running_app,
};
pub use replace::{ReplaceError, finish_replacing, is_in_use, replace_file};
pub use shell::{
    open_app, open_app_settings, open_folder, open_link, open_settings_file, show_in_folder,
};
pub use shutdown::{on_console_stop, stop_finished};
pub use system_events::SystemEvents;
pub use thread::{enter_background_mode, enter_idle_process_mode, stay_on_time};
pub use trash::{Trashed, move_to_trash};
pub use tray::{InfoLines, Tray, TrayHandler, TrayPoster, TrayUpdates};
pub use usage::{ProcessUsage, process_usage};
pub use watch::{ChangeHandler, FileWatch};
