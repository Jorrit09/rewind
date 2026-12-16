use crate::games::FocusedGame;

pub trait GameDetector {
    type Error: std::error::Error + Send + Sync + 'static;

    /// `on_change` runs on the detector's thread whenever the game in focus changes.
    fn start(
        &mut self,
        on_change: Box<dyn FnMut(Option<FocusedGame>) + Send>,
    ) -> Result<(), Self::Error>;

    fn current(&self) -> Option<FocusedGame>;

    fn stop(&mut self);
}
