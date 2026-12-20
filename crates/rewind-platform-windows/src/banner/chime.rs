use rewind_core::banner::BannerKind;
use rewind_core::chime;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_PURGE};
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::core::PCWSTR;

/// Plays a sound for saves while a game owns the screen in exclusive fullscreen,
/// where no other window can appear on top of it.
pub(super) struct Chimes {
    saved: Option<Vec<u8>>,
    failed: Option<Vec<u8>>,
}

impl Chimes {
    pub fn new() -> Self {
        Self {
            saved: chime::wav(BannerKind::Saved),
            failed: chime::wav(BannerKind::Failed),
        }
    }

    pub fn play_if_hidden(&self, kind: BannerKind) {
        if !exclusive_fullscreen() {
            return;
        }
        let sound = match kind {
            BannerKind::Saved => &self.saved,
            BannerKind::Failed => &self.failed,
            BannerKind::Setup => return,
        };
        if let Some(sound) = sound {
            let played = unsafe {
                PlaySoundW(
                    PCWSTR(sound.as_ptr().cast()),
                    None,
                    SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
                )
            };
            if !played.as_bool() {
                tracing::warn!("cannot play the save sound");
            }
        }
    }
}

impl Drop for Chimes {
    fn drop(&mut self) {
        let _ = unsafe { PlaySoundW(PCWSTR::null(), None, SND_PURGE) };
    }
}

fn exclusive_fullscreen() -> bool {
    matches!(
        unsafe { SHQueryUserNotificationState() },
        Ok(QUNS_RUNNING_D3D_FULL_SCREEN)
    )
}
