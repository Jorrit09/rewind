use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::pipeline::Input;

/// Reaches the recording that runs now, also after it started again with new settings.
/// What is asked in between waits for the next one.
#[derive(Clone, Default)]
pub struct Control(Arc<Mutex<Current>>);

#[derive(Default)]
struct Current {
    inputs: Option<Sender<Input>>,
    waiting: Vec<Input>,
    clips: PathBuf,
}

impl Control {
    pub fn send(&self, input: Input) {
        let mut current = self.current();
        let missed = match &current.inputs {
            Some(inputs) => inputs.send(input).err().map(|error| error.0),
            None => Some(input),
        };
        current.waiting.extend(missed);
    }

    pub fn clips_folder(&self) -> PathBuf {
        self.current().clips.clone()
    }

    pub fn connect(&self, inputs: &Sender<Input>, clips: &Path) {
        let mut current = self.current();
        for input in current.waiting.drain(..) {
            let _ = inputs.send(input);
        }
        current.inputs = Some(inputs.clone());
        clips.clone_into(&mut current.clips);
    }

    /// Keeps the requests that came in too late for the recording that ended, also a save:
    /// the next recording goes on with the same clip.
    pub fn disconnect(&self, queue: &Receiver<Input>) {
        let mut current = self.current();
        current.inputs = None;
        current.waiting.extend(
            queue.try_iter().filter(|input| {
                matches!(input, Input::Save | Input::SetPaused(_) | Input::Stop(_))
            }),
        );
    }

    fn current(&self) -> MutexGuard<'_, Current> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn requests_between_two_recordings_reach_the_next_one() {
        let control = Control::default();
        let (inputs, queue) = channel();
        control.connect(&inputs, Path::new("a"));
        control.send(Input::SetPaused(true));
        inputs.send(Input::Save).unwrap();
        control.disconnect(&queue);
        control.send(Input::Stop(None));

        let (inputs, queue) = channel();
        control.connect(&inputs, Path::new("b"));
        control.send(Input::SetPaused(false));
        assert_eq!(control.clips_folder(), Path::new("b"));
        let mut received = queue.try_iter();
        assert!(matches!(received.next(), Some(Input::SetPaused(true))));
        assert!(matches!(received.next(), Some(Input::Save)));
        assert!(matches!(received.next(), Some(Input::Stop(None))));
        assert!(matches!(received.next(), Some(Input::SetPaused(false))));
        assert!(received.next().is_none());
    }
}
