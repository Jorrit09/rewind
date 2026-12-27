use std::path::Path;

use rewind_core::config::{self, Config, Fps};
use rewind_core::monitor::{MonitorChoice, choose_monitor};
use rewind_core::platform::{
    AudioDeviceInfo, AudioSource, AudioSourceKind, Capture, MonitorId, MonitorInfo,
};
use rewind_platform_windows::{WasapiAudio, WgcCapture, recorder_monitor};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel, Weak};

use super::{programs, signed};
use crate::ui::{App, MonitorEntry, Preferences, Theme};

const DEFAULT_MICROPHONE: i32 = -1;
const MISSING_MICROPHONE: i32 = -2;

/// Everything the settings window shows.
#[derive(Clone, PartialEq)]
pub struct State {
    pub config: Config,
    pub monitors: Vec<MonitorInfo>,
    pub microphones: Vec<AudioDeviceInfo>,
    recorded: Option<MonitorId>,
    problem: String,
}

impl State {
    pub fn read(file: &Path) -> Self {
        let (config, error) = config::load_or_default(file);
        let mut monitors = WgcCapture::default()
            .monitors()
            .inspect_err(|error| tracing::warn!("cannot list monitors: {error}"))
            .unwrap_or_default();
        monitors.sort_by_key(|monitor| monitor.left);
        let microphones = WasapiAudio::default()
            .devices(AudioSourceKind::Microphone)
            .inspect_err(|error| tracing::warn!("cannot list microphones: {error}"))
            .unwrap_or_default();
        let recorded = recorded(&config.monitor, &monitors, recorder_monitor());
        Self {
            config,
            monitors,
            microphones,
            recorded,
            problem: error.map(|error| error.summary()).unwrap_or_default(),
        }
    }

    pub fn show(&self, app: &Weak<App>) {
        let state = self.clone();
        let _ = app.upgrade_in_event_loop(move |app| state.fill(&app));
    }

    fn fill(self, app: &App) {
        let theme = app.global::<Theme>();
        let area = Area {
            width: theme.get_screen_area_width(),
            height: theme.get_screen_area_height(),
            gap: theme.get_screen_gap(),
        };
        let settings = app.global::<Preferences>();
        let config = &self.config;
        let keys = config.hotkey.map(|hotkey| hotkey.names());
        settings.set_hotkey(texts(keys.unwrap_or_default()));
        settings.set_clip_seconds(signed(config.buffer_seconds));

        settings.set_monitors(ModelRc::new(VecModel::from(self.monitor_entries(area))));
        settings.set_automatic_monitor(config.monitor == MonitorChoice::Automatic);
        let chosen = self
            .monitors
            .iter()
            .position(|monitor| config.monitor.is_fixed_to(monitor));
        settings.set_chosen_monitor(chosen.map_or(-1, |index| index as i32));
        let name = match (&config.monitor, chosen) {
            (_, Some(index)) => self.monitors[index].name.clone(),
            (MonitorChoice::Fixed(name), None) => name.clone(),
            (MonitorChoice::Automatic, None) => String::new(),
        };
        settings.set_monitor_missing(
            chosen.is_none() && matches!(config.monitor, MonitorChoice::Fixed(_)),
        );
        settings.set_monitor_name(name.into());

        settings.set_fps(match config.fps {
            Fps::Monitor => 0,
            Fps::Fixed(fps) => signed(fps),
        });
        let refresh_rate = self
            .monitors
            .iter()
            .find(|monitor| Some(&monitor.id) == self.recorded.as_ref())
            .map_or(0, |monitor| monitor.refresh_rate);
        settings.set_monitor_fps(signed(refresh_rate));

        settings.set_microphone(config.microphone);
        settings.set_microphone_index(microphone_index(
            config.microphone_device.as_deref(),
            &self.microphones,
        ));
        settings.set_microphones(texts(self.microphones.iter().map(|m| m.name.clone())));

        settings.set_shrink_clips(config.shrink_clips);
        settings.set_added_games(programs::games(config));
        settings.set_ignored_programs(programs::ignored(config));

        settings.set_autostart(config.autostart);
        settings.set_run_as_admin(config.run_as_admin);
        settings.set_automatic_updates(config.check_for_updates);
        settings.set_file_problem(self.problem.into());
    }

    fn monitor_entries(&self, area: Area) -> Vec<MonitorEntry> {
        self.monitors
            .iter()
            .zip(picture_sizes(&self.monitors, area))
            .map(|(monitor, (width, height))| MonitorEntry {
                name: monitor.name.as_str().into(),
                pixels_wide: signed(monitor.width),
                pixels_high: signed(monitor.height),
                main: monitor.primary,
                chosen: self.config.monitor.is_fixed_to(monitor),
                recorded: Some(&monitor.id) == self.recorded.as_ref(),
                width,
                height,
            })
            .collect()
    }
}

fn texts(texts: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    let model: VecModel<SharedString> = texts.into_iter().map(SharedString::from).collect();
    ModelRc::new(model)
}

/// What to write for the monitor at `index`: its name, or its id when others share the name.
pub fn choice_for(monitors: &[MonitorInfo], index: usize) -> Option<MonitorChoice> {
    let monitor = monitors.get(index)?;
    let by_name = MonitorChoice::from(monitor.name.clone());
    let unique = by_name != MonitorChoice::Automatic
        && monitors.iter().filter(|m| by_name.is_fixed_to(m)).count() == 1;
    Some(if unique {
        by_name
    } else {
        MonitorChoice::Fixed(monitor.id.0.clone())
    })
}

/// The monitor that is recorded. A chosen monitor counts at once, as the recorder needs a
/// moment to switch, and without a recorder it is the one it would start with.
fn recorded(
    choice: &MonitorChoice,
    monitors: &[MonitorInfo],
    recorder: Option<u32>,
) -> Option<MonitorId> {
    let said = monitors
        .iter()
        .find(|monitor| Some(monitor.id.code()) == recorder);
    choose_monitor(choice, monitors, said.map(|monitor| &monitor.id))
        .map(|monitor| monitor.id.clone())
}

fn microphone_index(chosen: Option<&str>, microphones: &[AudioDeviceInfo]) -> i32 {
    let Some(id) = chosen else {
        return DEFAULT_MICROPHONE;
    };
    microphones
        .iter()
        .position(|microphone| microphone.id == id)
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(MISSING_MICROPHONE)
}

#[derive(Clone, Copy)]
struct Area {
    width: f32,
    height: f32,
    gap: f32,
}

/// The monitors at their relative sizes, as large as fits next to each other.
fn picture_sizes(monitors: &[MonitorInfo], area: Area) -> Vec<(f32, f32)> {
    let gaps = area.gap * monitors.len().saturating_sub(1) as f32;
    let width: f32 = monitors.iter().map(|m| m.width as f32).sum();
    let height = monitors.iter().map(|m| m.height).max().unwrap_or(0) as f32;
    let scale = ((area.width - gaps) / width.max(1.0)).min(area.height / height.max(1.0));
    monitors
        .iter()
        .map(|m| (m.width as f32 * scale, m.height as f32 * scale))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Area = Area {
        width: 200.0,
        height: 62.0,
        gap: 10.0,
    };

    fn monitor(id: &str, name: &str, width: u32, height: u32) -> MonitorInfo {
        MonitorInfo {
            id: MonitorId(id.to_owned()),
            name: name.to_owned(),
            width,
            height,
            refresh_rate: 60,
            primary: id == "main",
            left: 0,
        }
    }

    fn two() -> Vec<MonitorInfo> {
        vec![
            monitor("side", "Dell", 2560, 1440),
            monitor("main", "LG", 3440, 1440),
        ]
    }

    #[test]
    fn pictures_fit_and_keep_their_shape() {
        for monitors in [
            vec![],
            vec![monitor("main", "LG", 3440, 1440)],
            vec![monitor("main", "Tall", 1440, 3440)],
            two(),
            vec![monitor("main", "4K", 3840, 2160); 6],
        ] {
            let sizes = picture_sizes(&monitors, AREA);
            let total: f32 = sizes.iter().map(|(width, _)| width).sum();
            let gaps = AREA.gap * monitors.len().saturating_sub(1) as f32;
            assert!(total + gaps <= AREA.width + 0.01, "{sizes:?}");
            for (monitor, (width, height)) in monitors.iter().zip(&sizes) {
                assert!(*height <= AREA.height + 0.01 && *width > 0.0, "{sizes:?}");
                let shape = monitor.width as f32 / monitor.height as f32;
                assert!((width / height - shape).abs() < 0.01, "{sizes:?}");
            }
        }
    }

    #[test]
    fn a_monitor_is_chosen_by_name_unless_others_share_it() {
        assert_eq!(
            choice_for(&two(), 0),
            Some(MonitorChoice::Fixed("Dell".to_owned()))
        );
        let same = [
            monitor("a", "Dell", 2560, 1440),
            monitor("b", "DELL", 2560, 1440),
        ];
        assert_eq!(
            choice_for(&same, 1),
            Some(MonitorChoice::Fixed("b".to_owned()))
        );
        let odd = [monitor("c", "Automatic", 2560, 1440)];
        assert_eq!(
            choice_for(&odd, 0),
            Some(MonitorChoice::Fixed("c".to_owned()))
        );
        assert_eq!(choice_for(&two(), 2), None);
    }

    #[test]
    fn the_recorded_monitor_is_what_the_recorder_says_until_one_is_chosen() {
        let side = MonitorId("side".to_owned());
        let main = MonitorId("main".to_owned());
        let auto = MonitorChoice::Automatic;
        assert_eq!(recorded(&auto, &two(), None), Some(main.clone()));
        assert_eq!(
            recorded(&auto, &two(), Some(side.code())),
            Some(side.clone())
        );
        let fixed = MonitorChoice::Fixed("Dell".to_owned());
        assert_eq!(recorded(&fixed, &two(), Some(main.code())), Some(side));
        assert_eq!(recorded(&fixed, &[], Some(main.code())), None);
    }

    #[test]
    fn a_microphone_is_the_default_one_of_the_list_or_missing() {
        let list = [AudioDeviceInfo {
            id: "a".to_owned(),
            name: "Headset".to_owned(),
            is_default: true,
        }];
        assert_eq!(microphone_index(None, &list), DEFAULT_MICROPHONE);
        assert_eq!(microphone_index(Some("a"), &list), 0);
        assert_eq!(microphone_index(Some("b"), &list), MISSING_MICROPHONE);
    }
}
