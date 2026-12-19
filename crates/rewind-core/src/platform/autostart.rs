use std::path::{Path, PathBuf};

/// Starts Rewind when the user signs in. Registering may ask the user for admin rights.
pub trait Autostart {
    type Error: std::error::Error + Send + Sync + 'static;

    /// The program that starts at sign-in, or `None` when nothing is registered.
    fn registered(&self) -> Result<Option<PathBuf>, Self::Error>;

    fn register(&self, program: &Path) -> Result<(), Self::Error>;

    fn unregister(&self) -> Result<(), Self::Error>;
}
