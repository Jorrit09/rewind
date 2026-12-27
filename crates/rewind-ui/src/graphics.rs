use rewind_media::{EncoderSettings, open_encoder};
use rewind_platform_windows::{GpuFrame, graphics_card};
use slint::ComponentHandle;

use crate::ui::{App, GraphicsCard};

const TEST_SIZE: (u32, u32) = (1920, 1080);

/// The graphics card of a PC that cannot record.
#[derive(Debug, Clone, PartialEq)]
pub struct Unsupported {
    /// Empty without a graphics card.
    name: String,
    /// The right make, so an old driver may be the cause too.
    outdated: bool,
}

/// Tries the encoder of the graphics card, as the vendor alone does not say whether it works.
pub fn unsupported() -> Option<Unsupported> {
    let Some(card) = graphics_card() else {
        return Some(Unsupported {
            name: String::new(),
            outdated: false,
        });
    };
    let outdated = card.vendor.has_hardware_encoder();
    if outdated {
        let frame = GpuFrame::blank(TEST_SIZE.0, TEST_SIZE.1)
            .inspect_err(|error| tracing::warn!("cannot try the graphics card: {error}"))
            .ok()?;
        match open_encoder(card.vendor, &frame, EncoderSettings::default()) {
            Ok(_) => return None,
            Err(error) => tracing::warn!("the graphics card cannot record: {error}"),
        }
    }
    tracing::info!(card = %card.name, "this PC cannot record");
    Some(Unsupported {
        name: plain_name(&card.name),
        outdated,
    })
}

pub fn show(app: &App, unsupported: Option<&Unsupported>) {
    let card = app.global::<GraphicsCard>();
    card.set_unsupported(unsupported.is_some());
    if let Some(unsupported) = unsupported {
        card.set_name(unsupported.name.as_str().into());
        card.set_outdated(unsupported.outdated);
    }
}

fn plain_name(name: &str) -> String {
    name.replace("(R)", "").replace("(TM)", "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_their_trademark_signs() {
        assert_eq!(
            plain_name("Intel(R) UHD Graphics 770"),
            "Intel UHD Graphics 770"
        );
        assert_eq!(plain_name("AMD Radeon(TM) Graphics"), "AMD Radeon Graphics");
    }
}
