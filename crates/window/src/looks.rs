//! The colors that the person can choose.

use crate::canvas::Color;
use crate::paint::LIGHT;
use crate::words;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shade {
    /// Whatever Windows uses.
    #[default]
    Windows,
    Light,
    Dark,
    /// Solid black, for screens where black is a pixel that is off.
    Oled,
}

impl Shade {
    pub const ALL: [Self; 4] = [Self::Windows, Self::Light, Self::Dark, Self::Oled];

    pub fn name(self) -> &'static str {
        match self {
            Self::Windows => words::as_windows(),
            Self::Light => words::light(),
            Self::Dark => words::dark(),
            Self::Oled => "OLED",
        }
    }
}

/// The place in the list is what is saved, so new ones go at the end.
pub const ACCENTS: [Color; 8] = [
    Color(0xFF_4F2E),
    Color(0xFC_6121),
    Color(0xD9_D900),
    Color(0x3B_FF8E),
    Color(0x21_BCFB),
    Color(0x8F_6BFF),
    Color(0xFF_5FA8),
    Color(0xE4_ECFF),
];

pub fn accent_name(accent: usize) -> &'static str {
    let names: [fn() -> &'static str; ACCENTS.len()] = [
        words::ember,
        words::tangerine,
        words::lightning,
        words::mint,
        words::sky,
        words::grape,
        words::bubblegum,
        words::frost,
    ];
    names.get(accent).map_or("", |name| name())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Looks {
    pub shade: Shade,
    pub accent: usize,
    /// Without the line around the window.
    pub bare: bool,
}

impl Looks {
    /// What was saved, if it still makes sense.
    pub fn saved(shade: u32, accent: u32, edge: bool) -> Self {
        let accent = accent as usize;
        Self {
            shade: Shade::ALL.get(shade as usize).copied().unwrap_or_default(),
            accent: if accent < ACCENTS.len() { accent } else { 0 },
            bare: !edge,
        }
    }
}

/// How bright a color is seen, from 0 to 1.
fn light(color: Color) -> f32 {
    let [_, r, g, b] = color.0.to_be_bytes().map(|part| {
        let part = f32::from(part) / 255.0;
        if part <= 0.040_45 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The same color, as dark or as light as it takes for a thin line to be seen over that background.
pub fn readable(color: Color, over: Color) -> Color {
    let end = if light(over) > 0.4 { Color(0) } else { Color(0xFF_FFFF) };
    let step = |i| color.towards(end, i as f32 / 40.0);
    (0..40).map(step).find(|&it| contrast(it, over) >= 3.0).unwrap_or(end)
}

/// For small words over that color.
pub fn ink_over(color: Color) -> Color {
    let inks = [LIGHT.ink, LIGHT.background];
    if contrast(inks[0], color) >= contrast(inks[1], color) { inks[0] } else { inks[1] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::{DARK, OLED};
    use crate::view::FADED;

    #[test]
    fn every_color_is_seen_in_every_theme() {
        assert_eq!(OLED.background, Color(0));
        for theme in [&LIGHT, &DARK, &OLED] {
            for back in [theme.background, theme.panel, theme.hover] {
                assert!(contrast(theme.ink, back) >= 7.0, "{back:?}");
                assert!(contrast(theme.soft, back) >= 4.5, "{back:?}");
                for accent in ACCENTS {
                    assert!(contrast(readable(accent, back), back) >= 3.0, "{accent:?} {back:?}");
                    let tag = readable(accent, theme.background);
                    for tag in [tag, theme.background.towards(tag, FADED)] {
                        assert!(contrast(ink_over(tag), tag) >= 4.0, "{accent:?} {tag:?}");
                    }
                }
            }
            assert!(contrast(theme.alert, theme.alert_back) >= 4.5);
            assert!(contrast(theme.good, theme.background) >= 4.5);
        }
        // Where it can be seen as it is, it is not touched.
        assert_eq!(readable(ACCENTS[2], OLED.background), ACCENTS[2]);
        assert_ne!(readable(ACCENTS[2], LIGHT.background), ACCENTS[2]);
    }

    #[test]
    fn what_was_saved_by_another_version_does_not_break_it() {
        assert_eq!(Looks::saved(9, 99, true), Looks::default());
        let looks = Looks { shade: Shade::Oled, accent: 2, bare: true };
        assert_eq!(Looks::saved(3, 2, false), looks);
    }
}
