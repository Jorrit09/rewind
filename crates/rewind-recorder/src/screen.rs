use std::sync::mpsc::Sender;

use rewind_core::config::Fps;
use rewind_core::monitor::{MonitorChoice, choose_monitor};
use rewind_core::platform::{
    Capture, CaptureEvent, CaptureOptions, CaptureTarget, MonitorId, MonitorInfo,
};
use rewind_platform_windows::{CaptureError, GpuFrame, WgcCapture};

use crate::pipeline::Input;

const FALLBACK_FPS: u32 = 60;

pub struct Screen {
    capture: WgcCapture,
    choice: MonitorChoice,
    fps: Fps,
    inputs: Sender<Input>,
    session: u64,
    current: Option<MonitorInfo>,
    running: bool,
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
        if self.running && Some(&target.id) == current {
            return Ok(None);
        }
        let fps = self.frame_rate(target);
        if let Err(error) = self.restart(target, fps) {
            self.current = None;
            return Err(error.to_string());
        }
        tracing::info!(
            monitor = %target.name,
            width = target.width,
            height = target.height,
            fps,
            "capturing monitor"
        );
        self.current = Some(target.clone());
        Ok(Some(fps))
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

    fn frame_rate(&self, monitor: &MonitorInfo) -> u32 {
        match self.fps {
            Fps::Fixed(fps) => fps,
            Fps::Monitor if monitor.refresh_rate > 0 => monitor.refresh_rate,
            Fps::Monitor => FALLBACK_FPS,
        }
    }

    fn restart(&mut self, target: &MonitorInfo, fps: u32) -> Result<(), CaptureError> {
        self.stop();
        self.session += 1;
        let session = self.session;
        let inputs = self.inputs.clone();
        self.capture.start(
            &CaptureTarget::Monitor(target.id.clone()),
            CaptureOptions {
                max_fps: Some(fps),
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
