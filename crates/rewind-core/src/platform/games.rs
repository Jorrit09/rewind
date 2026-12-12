use crate::games::Game;

pub trait GameDetector {
    type Error: std::error::Error + Send + Sync + 'static;

    /// `on_change` runs on the detector's thread whenever the game in focus changes.
    fn start(&mut self, on_change: Box<dyn FnMut(Option<Game>) + Send>) -> Result<(), Self::Error>;

    fn current(&self) -> Option<Game>;

    fn stop(&mut self);
}
