use std::sync::mpsc::Sender;

use rewind_core::config::Fps;
use rewind_core::monitor::{MonitorChoice, choose_monitor};
use rewind_core::platform::{
    Capture, CaptureEvent, CaptureOptions, CaptureTarget, MonitorId, MonitorInfo,
};
use rewind_platform_windows::{CaptureError, GpuFrame, WgcCapture};

use crate::pipeline::Input;

pub const FALLBACK_FPS: u32 = 60;

pub struct Screen {
    capture: WgcCapture,
    choice: MonitorChoice,
    fps: Fps,
    inputs: Sender<Input>,
    session: u64,
    current: Option<MonitorInfo>,
    rate: Rate,
    running: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rate {
    fps: u32,
    /// None when the monitor itself is not faster.
    limit: Option<u32>,
}

impl Screen {
    pub fn new(choice: MonitorChoice, fps: Fps, inputs: Sender<Input>) -> Self {
        Self {
            capture: WgcCapture::default(),
            choice,
            fps,
            inputs,
            session: 0,
            current: None,
            rate: Rate::of(fps, 0),
            running: false,
        }
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn start(&mut self) -> Result<u32, String> {
        self.follow(None)?
            .ok_or_else(|| "no monitor found to capture".to_owned())
    }

    pub fn follow(&mut self, game: Option<&MonitorId>) -> Result<Option<u32>, String> {
        let monitors = self.capture.monitors().map_err(|e| e.to_string())?;
        let current = self.current.as_ref().map(|m| &m.id);
        let Some(target) = choose_monitor(&self.choice, &monitors, game) else {
            return Ok(None);
        };
        let rate = Rate::of(self.fps, target.refresh_rate);
        if self.running && Some(&target.id) == current && rate == self.rate {
            return Ok(None);
        }
        if let Err(error) = self.restart(target, rate) {
            self.current = None;
            return Err(error.to_string());
        }
        tracing::info!(
            monitor = %target.name,
            width = target.width,
            height = target.height,
            fps = rate.fps,
            "capturing monitor"
        );
        self.current = Some(target.clone());
        self.rate = rate;
        Ok(Some(rate.fps))
    }

    pub fn ended(&mut self, session: u64, reason: &str) {
        if session == self.session && self.running {
            tracing::warn!("{reason}, looking for a monitor to capture again");
            self.running = false;
        }
    }

    /// The monitor that is being recorded now.
    pub fn recorded(&self) -> Option<&MonitorId> {
        self.current
            .as_ref()
            .filter(|_| self.running)
            .map(|m| &m.id)
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn needs_check(&self) -> bool {
        !self.running || self.waiting_for_fixed_monitor()
    }

    pub fn stop(&mut self) {
        self.capture.stop();
        self.running = false;
    }

    fn waiting_for_fixed_monitor(&self) -> bool {
        matches!(self.choice, MonitorChoice::Fixed(_))
            && self
                .current
                .as_ref()
                .is_none_or(|m| !self.choice.is_fixed_to(m))
    }

    fn restart(&mut self, target: &MonitorInfo, rate: Rate) -> Result<(), CaptureError> {
        self.stop();
        self.session += 1;
        let session = self.session;
        let inputs = self.inputs.clone();
        self.capture.start(
            &CaptureTarget::Monitor(target.id.clone()),
            CaptureOptions {
                max_fps: rate.limit,
                cursor: true,
            },
            Box::new(move |event| {
                let _ = inputs.send(input(event, session));
            }),
        )?;
        self.running = true;
        Ok(())
    }
}

impl Rate {
    fn of(wanted: Fps, refresh_rate: u32) -> Self {
        let fps = match wanted {
            Fps::Fixed(fps) => fps,
            Fps::Monitor if refresh_rate > 0 => refresh_rate,
            Fps::Monitor => FALLBACK_FPS,
        };
        // A monitor is never exactly as fast as it says, so a limit at its own speed drops frames.
        let limit = Some(fps).filter(|&fps| refresh_rate == 0 || fps < refresh_rate);
        Self { fps, limit }
    }
}

fn input(event: CaptureEvent<GpuFrame>, session: u64) -> Input {
    match event {
        CaptureEvent::Frame { frame, timestamp } => Input::Frame(frame, timestamp, session),
        CaptureEvent::Resized { .. } => Input::Resized(session),
        CaptureEvent::Closed => {
            Input::CaptureEnded(session, "the captured monitor closed".to_owned())
        }
        CaptureEvent::Lost(reason) => {
            Input::CaptureEnded(session, format!("screen capture lost: {reason}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_refresh_rate_only_matters_when_it_changes_the_recording() {
        let at = |refresh_rate| Rate::of(Fps::Monitor, refresh_rate);
        assert_ne!(at(144), at(60));
        assert_eq!(at(0).fps, FALLBACK_FPS);

        let fixed = |refresh_rate| Rate::of(Fps::Fixed(60), refresh_rate);
        assert_eq!(fixed(144), fixed(120));
        assert_ne!(fixed(144), fixed(60));
        assert_eq!(fixed(60).limit, None);
    }
}
