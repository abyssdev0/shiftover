//! Colour themes. Each has a light and a dark version.
use super::*;

pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub accent: Color32,
    pub light: Look,
    pub dark: Look,
}

/// Page, side, card, raised, line, ink, soft.
const fn colours(c: [u32; 7]) -> Look {
    Look {
        page: rgb(c[0]),
        side: rgb(c[1]),
        card: rgb(c[2]),
        raised: rgb(c[3]),
        line: rgb(c[4]),
        ink: rgb(c[5]),
        soft: rgb(c[6]),
    }
}

pub const THEMES: [Theme; 9] = [
    Theme {
        id: "classic",
        name: "Classic",
        accent: rgb(0x5B8DEF),
        light: colours([0xF3F4F7, 0xFAFBFC, 0xFFFFFF, 0xEDEFF3, 0xE3E6EB, 0x1A1D23, 0x656D7B]),
        dark: colours([0x121418, 0x171A1F, 0x1D2127, 0x2A2F38, 0x2A2F37, 0xE9ECF1, 0x98A1B0]),
    },
    Theme {
        id: "midnight",
        name: "Midnight",
        accent: rgb(0x7C9BFF),
        light: colours([0xEEEFF7, 0xF8F9FC, 0xFDFDFE, 0xE3E5EF, 0xD7D9E5, 0x181A25, 0x53586E]),
        dark: colours([0x000000, 0x060709, 0x0D0F13, 0x1D2028, 0x20242D, 0xECEEF3, 0x9BA3B2]),
    },
    Theme {
        id: "ocean",
        name: "Ocean",
        accent: rgb(0x2FA8C9),
        light: colours([0xECF5F8, 0xF7FBFC, 0xFDFEFE, 0xE1EDF2, 0xD4E2E7, 0x182125, 0x53666E]),
        dark: colours([0x0B1519, 0x0E1A20, 0x14252C, 0x223A44, 0x233943, 0xEAEEF0, 0xA2B2B9]),
    },
    Theme {
        id: "forest",
        name: "Forest",
        accent: rgb(0x4FAE72),
        light: colours([0xEFF6F1, 0xF8FBF9, 0xFDFEFE, 0xE4EEE8, 0xD8E3DC, 0x18251C, 0x536E5C]),
        dark: colours([0x0E1511, 0x121C15, 0x1A261E, 0x2A3C30, 0x2B3B30, 0xEAF0EC, 0xA2B9AA]),
    },
    Theme {
        id: "sunset",
        name: "Sunset",
        accent: rgb(0xF0885A),
        light: colours([0xFAEFEA, 0xFDF9F7, 0xFFFDFD, 0xF4E5DF, 0xEAD9D2, 0x251C18, 0x6E5B53]),
        dark: colours([0x16100E, 0x1C1511, 0x281D18, 0x3E2F28, 0x3D2F29, 0xF0ECEA, 0xB9A9A2]),
    },
    Theme {
        id: "rose",
        name: "Rose",
        accent: rgb(0xE8799C),
        light: colours([0xF9EBF0, 0xFDF7F9, 0xFEFDFD, 0xF3E0E6, 0xE9D3DA, 0x25181C, 0x6E535C]),
        dark: colours([0x150E11, 0x1C1215, 0x261A1E, 0x3C2A30, 0x3B2B30, 0xF0EAEC, 0xB9A2AA]),
    },
    Theme {
        id: "lavender",
        name: "Lavender",
        accent: rgb(0xA58BF0),
        light: colours([0xF0EBF9, 0xF9F7FD, 0xFEFDFE, 0xE7E0F3, 0xDBD3E9, 0x1D1825, 0x5D536E]),
        dark: colours([0x110E16, 0x15111C, 0x1E1828, 0x30283E, 0x30293D, 0xECEAF0, 0xAAA2B9]),
    },
    Theme {
        id: "sand",
        name: "Sand",
        accent: rgb(0xC99A4B),
        light: colours([0xF8F5ED, 0xFCFBF8, 0xFEFEFD, 0xF1ECE2, 0xE7E1D5, 0x252118, 0x6E6653]),
        dark: colours([0x15130F, 0x1B1813, 0x25221B, 0x3A362C, 0x3A362C, 0xF0EEEA, 0xB9B2A2]),
    },
    Theme {
        id: "contrast",
        name: "High contrast",
        accent: rgb(0x4C97FF),
        light: colours([0xFFFFFF, 0xFFFFFF, 0xFFFFFF, 0xE4E6EA, 0x6B7280, 0x000000, 0x3A3F47]),
        dark: colours([0x000000, 0x000000, 0x000000, 0x24272D, 0x8A93A3, 0xFFFFFF, 0xD0D5DD]),
    },
];

#[test]
fn every_theme_is_readable() {
    let light = |c: Color32| {
        let part = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b())
    };
    let contrast = |a, b| {
        let (a, b): (f64, f64) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    };
    for (i, t) in THEMES.iter().enumerate() {
        assert!(THEMES[..i].iter().all(|other| other.id != t.id), "{} is there twice", t.id);
        assert!(contrast(rgb(0x0E1116), t.accent) >= 4.5, "{}: words on buttons", t.name);
        for l in [t.light, t.dark] {
            for back in [l.page, l.side, l.card, l.raised] {
                assert!(contrast(l.ink, back) >= 7.0, "{}: main words on {back:?}", t.name);
                assert!(contrast(l.soft, back) >= 4.0, "{}: soft words on {back:?}", t.name);
            }
            assert!(contrast(t.accent, l.card) >= 2.2, "{}: accent on card", t.name);
            assert!(contrast(l.raised, l.card) >= 1.1, "{}: buttons on card", t.name);
        }
    }
}
