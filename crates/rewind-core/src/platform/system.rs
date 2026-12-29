#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemEvent {
    Resumed,
    /// A monitor came, went or changed its resolution or refresh rate.
    ScreensChanged,
    Ending,
}
