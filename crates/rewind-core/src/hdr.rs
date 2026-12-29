/// How an HDR video stores brightness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrCurve {
    Pq,
    Hlg,
}

/// The brightness of plain white in HDR video, in nits.
const WHITE: f32 = 203.0;
const PEAK: f32 = 1_000.0;
/// Brightness is kept up to here, and what lies above it is squeezed in below the peak.
const KNEE: f32 = 0.6;
const SDR_GAMMA: f32 = 2.2;

/// Turns the stored red, green and blue of an HDR video, from 0 to 1, into those for a normal
/// screen.
pub fn to_sdr(curve: HdrCurve, stored: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = light(curve, stored.map(|part| part.clamp(0.0, 1.0)));
    let narrow = [
        1.6605 * r - 0.5876 * g - 0.0728 * b,
        -0.1246 * r + 1.1329 * g - 0.0083 * b,
        -0.0182 * r - 0.1006 * g + 1.1187 * b,
    ]
    .map(|part| part.max(0.0));
    let brightest = narrow.into_iter().fold(0.0, f32::max);
    let scale = if brightest > 0.0 {
        squeeze(brightest) / brightest
    } else {
        0.0
    };
    narrow.map(|part| (part * scale).min(1.0).powf(1.0 / SDR_GAMMA))
}

/// The light a screen would give, where 1 is plain white.
fn light(curve: HdrCurve, stored: [f32; 3]) -> [f32; 3] {
    match curve {
        HdrCurve::Pq => stored.map(|part| {
            let part = part.powf(1.0 / 78.843_75);
            let above = (part - 0.835_937_5).max(0.0);
            let nits = 10_000.0 * (above / (18.851_563 - 18.6875 * part)).powf(1.0 / 0.159_301_76);
            nits / WHITE
        }),
        HdrCurve::Hlg => {
            let scene = stored.map(|part| {
                if part <= 0.5 {
                    part * part / 3.0
                } else {
                    (((part - 0.559_910_7) / 0.178_832_77).exp() + 0.284_668_92) / 12.0
                }
            });
            let [r, g, b] = scene;
            let brightness = 0.2627 * r + 0.678 * g + 0.0593 * b;
            scene.map(|part| part * brightness.powf(0.2) * PEAK / WHITE)
        }
    }
}

fn squeeze(value: f32) -> f32 {
    if value <= KNEE {
        return value;
    }
    let room = 1.0 - KNEE;
    let above = (value - KNEE) / room;
    let peak = (PEAK / WHITE - KNEE) / room;
    (KNEE + room * above * (1.0 + above / (peak * peak)) / (1.0 + above)).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PQ_100: f32 = 0.508_078_4;
    const PQ_WHITE: f32 = 0.580_688_9;
    const PQ_PEAK: f32 = 0.751_827_1;

    fn grey(curve: HdrCurve, stored: f32) -> f32 {
        let [r, g, b] = to_sdr(curve, [stored; 3]);
        assert!(
            (r - g).abs() < 0.005 && (g - b).abs() < 0.005,
            "{r} {g} {b}"
        );
        g
    }

    #[test]
    fn dark_and_middle_tones_stay_as_they_are() {
        assert_eq!(grey(HdrCurve::Pq, 0.0), 0.0);
        let expected = (100.0 / WHITE).powf(1.0 / SDR_GAMMA);
        assert!((grey(HdrCurve::Pq, PQ_100) - expected).abs() < 0.005);
    }

    #[test]
    fn white_is_bright_and_leaves_room_for_highlights() {
        for (curve, white) in [(HdrCurve::Pq, PQ_WHITE), (HdrCurve::Hlg, 0.75)] {
            let white = grey(curve, white);
            assert!((0.88..0.95).contains(&white), "{curve:?} {white}");
        }
        assert!(grey(HdrCurve::Pq, PQ_PEAK) > 0.99);
        assert!(grey(HdrCurve::Hlg, 1.0) > 0.99);
    }

    #[test]
    fn brighter_never_becomes_darker() {
        for curve in [HdrCurve::Pq, HdrCurve::Hlg] {
            let steps: Vec<f32> = (0..=1_000)
                .map(|step| grey(curve, step as f32 / 1_000.0))
                .collect();
            assert!(steps.windows(2).all(|two| two[1] > two[0] - 0.0001));
        }
    }

    #[test]
    fn strong_colors_keep_their_color() {
        let [r, g, b] = to_sdr(HdrCurve::Pq, [0.5327, 0.3447, 0.2261]);
        assert!(r > 0.6 && g < 0.15 && b < 0.15, "{r} {g} {b}");
    }
}
