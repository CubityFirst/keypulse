//! The keyboard heatmap's colours and scale, the same choices the website offers: Grayscale or
//! one of five colour ramps, and a square root, linear or log curve from a count to how shaded
//! its key is. Saved in `config.json`; display only, never uploaded.

use rune::Color;
use serde::{Deserialize, Serialize};

/// How the keyboard heatmap is coloured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Palette {
    Viridis,
    Magma,
    Inferno,
    Plasma,
    Cividis,
    /// A grey shade over each key, the app's own look. Also what a palette this version doesn't
    /// know reads as.
    #[default]
    #[serde(other)]
    Grayscale,
}

impl Palette {
    pub const EVERY: [Palette; 6] = [Palette::Grayscale, Palette::Viridis, Palette::Magma, Palette::Inferno, Palette::Plasma, Palette::Cividis];

    pub fn label(self) -> &'static str {
        match self {
            Palette::Grayscale => "Grayscale",
            Palette::Viridis => "Viridis",
            Palette::Magma => "Magma",
            Palette::Inferno => "Inferno",
            Palette::Plasma => "Plasma",
            Palette::Cividis => "Cividis",
        }
    }

    /// The ramp's stops, coolest first, as `0xRRGGBB` (the website's, from matplotlib), or
    /// `None` for Grayscale.
    fn stops(self) -> Option<&'static [u32; 11]> {
        match self {
            Palette::Grayscale => None,
            Palette::Viridis => Some(&[0x440154, 0x482475, 0x414487, 0x355f8d, 0x2a788e, 0x21918c, 0x22a884, 0x44bf70, 0x7ad151, 0xbddf26, 0xfde725]),
            Palette::Magma => Some(&[0x000004, 0x140e36, 0x3b0f70, 0x641a80, 0x8c2981, 0xb73779, 0xde4968, 0xf7705c, 0xfe9f6d, 0xfecf92, 0xfcfdbf]),
            Palette::Inferno => Some(&[0x000004, 0x160b39, 0x420a68, 0x6a176e, 0x932667, 0xbc3754, 0xdd513a, 0xf37819, 0xfca50a, 0xf6d746, 0xfcffa4]),
            Palette::Plasma => Some(&[0x0d0887, 0x41049d, 0x6a00a8, 0x8f0da4, 0xb12a90, 0xcc4778, 0xe16462, 0xf2844b, 0xfca636, 0xfcce25, 0xf0f921]),
            Palette::Cividis => Some(&[0x00224e, 0x123570, 0x35456c, 0x4f576c, 0x666970, 0x7d7c78, 0x948f78, 0xaea371, 0xc8b866, 0xe5cf52, 0xfee838]),
        }
    }

    /// The opaque fill for a key used `level` (0–1, above 0) as much as the busiest, or `None`
    /// for Grayscale, which shades instead. Used keys start a little way up the ramp, off its
    /// darkest stop, as on the website.
    pub fn fill(self, level: f32) -> Option<Color> {
        let [r, g, b] = lerp(self.stops()?, 0.08 + 0.92 * level.clamp(0.0, 1.0));
        Some(Color::srgb_u8(r, g, b))
    }
}

/// Where `t` (0–1) falls along `stops`, mixed in sRGB like the website's.
fn lerp(stops: &[u32], t: f32) -> [u8; 3] {
    let x = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
    let i = (x.floor() as usize).min(stops.len() - 2);
    let f = x - i as f32;
    let channel = |rgb: u32, shift: u32| ((rgb >> shift) & 0xff) as f32;
    let mix = |shift: u32| (channel(stops[i], shift) + (channel(stops[i + 1], shift) - channel(stops[i], shift)) * f).round() as u8;
    [mix(16), mix(8), mix(0)]
}

/// Label ink for a key filled with `fill`: near-black or white, whichever contrasts more.
pub fn ink_on(fill: Color) -> Color {
    let y = fill.luminance();
    if 1.05 / (y + 0.05) > (y + 0.05) / 0.05 { Color::srgb(0xffffff) } else { Color::srgb(0x0b0b0b) }
}

/// The curve from a key's count to its shade, next to the busiest key's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scale {
    /// Shade in proportion to the count: only the busiest keys stand out.
    Linear,
    /// Almost every key used at all shows.
    Log,
    /// Quieter keys still show. Also what a scale this version doesn't know reads as.
    #[default]
    #[serde(other)]
    Sqrt,
}

impl Scale {
    pub const EVERY: [Scale; 3] = [Scale::Sqrt, Scale::Linear, Scale::Log];

    pub fn label(self) -> &'static str {
        match self {
            Scale::Sqrt => "Square root",
            Scale::Linear => "Linear",
            Scale::Log => "Log",
        }
    }

    /// How busy `n` is next to `most`, from 0 to 1. Unused keys are always 0.
    pub fn level(self, n: u64, most: u64) -> f32 {
        if n == 0 || most == 0 {
            return 0.0;
        }
        let (n, most) = (n as f64, most as f64);
        let level = match self {
            Scale::Sqrt => (n / most).sqrt(),
            Scale::Linear => n / most,
            Scale::Log => n.ln_1p() / most.ln_1p(),
        };
        level.clamp(0.0, 1.0) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramps_run_from_their_first_stop_to_their_last() {
        assert_eq!(lerp(&[0x000000, 0xffffff], 0.0), [0, 0, 0]);
        assert_eq!(lerp(&[0x000000, 0xffffff], 0.5), [128, 128, 128]);
        assert_eq!(lerp(&[0x000000, 0xffffff], 1.0), [255, 255, 255]);
        let viridis = Palette::Viridis.stops().unwrap();
        assert_eq!(lerp(viridis, 1.0), [0xfd, 0xe7, 0x25]);
        assert_eq!(lerp(viridis, 0.1), [0x48, 0x24, 0x75], "exactly on the second stop");
        assert!(Palette::Grayscale.fill(0.5).is_none(), "Grayscale shades rather than fills");
    }

    #[test]
    fn ink_contrasts_with_the_fill() {
        let dark = Palette::Viridis.fill(0.0).unwrap();
        let light = Palette::Viridis.fill(1.0).unwrap();
        assert_eq!(ink_on(dark), Color::srgb(0xffffff));
        assert_eq!(ink_on(light), Color::srgb(0x0b0b0b));
    }

    #[test]
    fn scales_match_the_website() {
        assert_eq!(Scale::Sqrt.level(25, 100), 0.5);
        assert_eq!(Scale::Linear.level(25, 100), 0.25);
        assert!((Scale::Log.level(9, 99) - 0.5).abs() < 1e-6, "log1p(9) is half of log1p(99)");
        for scale in Scale::EVERY {
            assert_eq!(scale.level(0, 100), 0.0, "{scale:?}: unused keys stay blank");
            assert_eq!(scale.level(100, 100), 1.0, "{scale:?}: the busiest key is full");
            assert_eq!(scale.level(0, 0), 0.0, "{scale:?}: nothing pressed yet");
        }
    }

    #[test]
    fn unknown_choices_read_as_the_defaults() {
        assert_eq!(serde_json::from_str::<Palette>(r#""turbo""#).unwrap(), Palette::Grayscale);
        assert_eq!(serde_json::from_str::<Scale>(r#""cubic""#).unwrap(), Scale::Sqrt);
        assert_eq!(serde_json::to_string(&Palette::Cividis).unwrap(), r#""cividis""#);
        assert_eq!(serde_json::to_string(&Scale::Sqrt).unwrap(), r#""sqrt""#);
    }
}
