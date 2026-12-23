//! Color themes.
//!
//! The rest of the shell paints with the 14 standard ANSI foreground colors
//! (`RED`, `BRIGHT_CYAN`, `GRAY`, ...). A theme assigns each of those 14 slots
//! an RGB value, and every escape sequence is translated on its way out
//! (see [`apply`]), so the prompt, syntax highlighting, risk labels, explain
//! output and tables all follow the active theme without knowing about it.
//!
//! The `default` theme has no palette: it leaves the terminal's own colors
//! alone. Themes use 24-bit color when `COLORTERM` advertises it and the
//! 256-color palette otherwise.

use std::sync::atomic::{AtomicUsize, Ordering};

type Rgb = (u8, u8, u8);

/// Slot order: red, green, yellow, blue, magenta, cyan, white, gray (SGR 90),
/// then bright red, green, yellow, blue, magenta, cyan (SGR 91-96).
const SLOTS: usize = 14;

pub struct Theme {
    pub name: &'static str,
    pub description: &'static str,
    pub dark: bool,
    palette: Option<[Rgb; SLOTS]>,
}

pub const DEFAULT_THEME: &str = "default";

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    (r, g, b)
}

pub static THEMES: [Theme; 10] = [
    Theme {
        name: "default",
        description: "Your terminal's own ANSI colors",
        dark: true,
        palette: None,
    },
    Theme {
        name: "dracula",
        description: "Purple and pink on dark",
        dark: true,
        palette: Some([
            rgb(255, 85, 85),
            rgb(80, 250, 123),
            rgb(241, 250, 140),
            rgb(98, 114, 164),
            rgb(255, 121, 198),
            rgb(139, 233, 253),
            rgb(248, 248, 242),
            rgb(98, 114, 164),
            rgb(255, 110, 110),
            rgb(105, 255, 148),
            rgb(255, 255, 165),
            rgb(189, 147, 249),
            rgb(255, 146, 223),
            rgb(164, 255, 255),
        ]),
    },
    Theme {
        name: "nord",
        description: "Cool arctic blues",
        dark: true,
        palette: Some([
            rgb(191, 97, 106),
            rgb(163, 190, 140),
            rgb(235, 203, 139),
            rgb(129, 161, 193),
            rgb(180, 142, 173),
            rgb(136, 192, 208),
            rgb(229, 233, 240),
            rgb(97, 110, 136),
            rgb(208, 120, 130),
            rgb(184, 210, 160),
            rgb(240, 215, 160),
            rgb(143, 188, 187),
            rgb(200, 160, 190),
            rgb(143, 205, 220),
        ]),
    },
    Theme {
        name: "solarized-dark",
        description: "Ethan Schoonover's Solarized on dark",
        dark: true,
        palette: Some([
            rgb(220, 50, 47),
            rgb(133, 153, 0),
            rgb(181, 137, 0),
            rgb(38, 139, 210),
            rgb(211, 54, 130),
            rgb(42, 161, 152),
            rgb(238, 232, 213),
            rgb(88, 110, 117),
            rgb(203, 75, 22),
            rgb(147, 161, 161),
            rgb(204, 160, 40),
            rgb(131, 148, 150),
            rgb(108, 113, 196),
            rgb(60, 190, 180),
        ]),
    },
    Theme {
        name: "solarized-light",
        description: "Solarized for light backgrounds",
        dark: false,
        palette: Some([
            rgb(220, 50, 47),
            rgb(133, 153, 0),
            rgb(181, 137, 0),
            rgb(38, 139, 210),
            rgb(211, 54, 130),
            rgb(42, 161, 152),
            rgb(88, 110, 117),
            rgb(131, 148, 150),
            rgb(203, 75, 22),
            rgb(101, 123, 0),
            rgb(150, 110, 0),
            rgb(20, 110, 180),
            rgb(108, 113, 196),
            rgb(30, 130, 125),
        ]),
    },
    Theme {
        name: "gruvbox",
        description: "Warm retro earth tones",
        dark: true,
        palette: Some([
            rgb(204, 36, 29),
            rgb(152, 151, 26),
            rgb(215, 153, 33),
            rgb(69, 133, 136),
            rgb(177, 98, 134),
            rgb(104, 157, 106),
            rgb(235, 219, 178),
            rgb(146, 131, 116),
            rgb(251, 73, 52),
            rgb(184, 187, 38),
            rgb(250, 189, 47),
            rgb(131, 165, 152),
            rgb(211, 134, 155),
            rgb(142, 192, 124),
        ]),
    },
    Theme {
        name: "monokai",
        description: "Vivid neon on charcoal",
        dark: true,
        palette: Some([
            rgb(249, 38, 114),
            rgb(166, 226, 46),
            rgb(230, 219, 116),
            rgb(102, 217, 239),
            rgb(174, 129, 255),
            rgb(161, 239, 228),
            rgb(248, 248, 242),
            rgb(117, 113, 94),
            rgb(255, 80, 140),
            rgb(190, 240, 80),
            rgb(244, 191, 117),
            rgb(130, 230, 250),
            rgb(190, 150, 255),
            rgb(180, 250, 240),
        ]),
    },
    Theme {
        name: "tokyo-night",
        description: "Deep indigo city lights",
        dark: true,
        palette: Some([
            rgb(247, 118, 142),
            rgb(158, 206, 106),
            rgb(224, 175, 104),
            rgb(122, 162, 247),
            rgb(187, 154, 247),
            rgb(125, 207, 255),
            rgb(169, 177, 214),
            rgb(86, 95, 137),
            rgb(255, 140, 160),
            rgb(180, 226, 130),
            rgb(240, 196, 126),
            rgb(140, 180, 255),
            rgb(205, 175, 255),
            rgb(150, 225, 255),
        ]),
    },
    Theme {
        name: "catppuccin",
        description: "Catppuccin Mocha: soft pastels",
        dark: true,
        palette: Some([
            rgb(243, 139, 168),
            rgb(166, 227, 161),
            rgb(249, 226, 175),
            rgb(137, 180, 250),
            rgb(245, 194, 231),
            rgb(148, 226, 213),
            rgb(205, 214, 244),
            rgb(108, 112, 134),
            rgb(235, 160, 172),
            rgb(180, 240, 175),
            rgb(250, 179, 135),
            rgb(116, 199, 236),
            rgb(203, 166, 247),
            rgb(137, 220, 235),
        ]),
    },
    Theme {
        name: "one-dark",
        description: "Atom One Dark",
        dark: true,
        palette: Some([
            rgb(224, 108, 117),
            rgb(152, 195, 121),
            rgb(229, 192, 123),
            rgb(97, 175, 239),
            rgb(198, 120, 221),
            rgb(86, 182, 194),
            rgb(171, 178, 191),
            rgb(92, 99, 112),
            rgb(240, 130, 140),
            rgb(170, 215, 140),
            rgb(240, 205, 140),
            rgb(120, 190, 250),
            rgb(215, 140, 235),
            rgb(110, 200, 212),
        ]),
    },
];

static ACTIVE: AtomicUsize = AtomicUsize::new(0);

pub fn all() -> &'static [Theme] {
    &THEMES
}

pub fn find(name: &str) -> Option<&'static Theme> {
    let wanted = name.trim().to_ascii_lowercase().replace('_', "-");
    THEMES.iter().find(|t| t.name == wanted)
}

pub fn active() -> &'static Theme {
    &THEMES[ACTIVE.load(Ordering::Relaxed).min(THEMES.len() - 1)]
}

/// Select a theme by name. Returns false (and changes nothing) if unknown.
pub fn set_active(name: &str) -> bool {
    match THEMES
        .iter()
        .position(|t| Some(t.name) == find(name).map(|f| f.name))
    {
        Some(i) => {
            ACTIVE.store(i, Ordering::Relaxed);
            true
        }
        None => false,
    }
}

/// Read `INTENTSHELL_THEME`; an unknown or empty value keeps the default.
pub fn init_from_env() {
    if let Ok(name) = std::env::var("INTENTSHELL_THEME") {
        if !name.trim().is_empty() {
            set_active(&name);
        }
    }
}

fn slot_for_sgr(code: u32) -> Option<usize> {
    match code {
        31..=37 => Some((code - 31) as usize),
        90 => Some(7),
        91..=96 => Some((code - 91) as usize + 8),
        _ => None,
    }
}

fn truecolor_supported() -> bool {
    matches!(
        std::env::var("COLORTERM")
            .map(|v| v.to_ascii_lowercase())
            .as_deref(),
        Ok("truecolor") | Ok("24bit")
    )
}

/// Nearest xterm-256 color (6x6x6 cube or grayscale ramp).
fn to_256((r, g, b): Rgb) -> u8 {
    let cube = |v: u8| -> u8 {
        if v < 48 {
            0
        } else if v < 115 {
            1
        } else {
            ((v as u16 - 35) / 40) as u8
        }
    };
    let level = [0u8, 95, 135, 175, 215, 255];
    let (cr, cg, cb) = (cube(r), cube(g), cube(b));
    let cube_rgb = (level[cr as usize], level[cg as usize], level[cb as usize]);
    let gray = ((r as u16 + g as u16 + b as u16) / 3) as u8;
    let gi = if gray < 8 {
        0
    } else if gray > 238 {
        23
    } else {
        (gray - 8) / 10
    };
    let gv = 8 + gi * 10;
    let dist = |a: Rgb, b: Rgb| -> i32 {
        let d = |x: u8, y: u8| (x as i32 - y as i32).pow(2);
        d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
    };
    if dist((r, g, b), (gv, gv, gv)) < dist((r, g, b), cube_rgb) {
        232 + gi
    } else {
        16 + 36 * cr + 6 * cg + cb
    }
}

/// The escape sequence that selects `color` as the foreground.
pub fn fg_sequence(color: Rgb, truecolor: bool) -> String {
    if truecolor {
        format!("\x1b[38;2;{};{};{}m", color.0, color.1, color.2)
    } else {
        format!("\x1b[38;5;{}m", to_256(color))
    }
}

/// Rewrite the standard foreground color sequences in `s` for `theme`.
/// Everything else (bold, dim, resets, backgrounds, text) passes through.
pub fn apply_to(theme: &Theme, s: &str, truecolor: bool) -> String {
    let Some(palette) = theme.palette else {
        return s.to_string();
    };
    if !s.contains('\x1b') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 16);
    let mut rest = s;
    while let Some(pos) = rest.find("\x1b[") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        let end = after.find(|c: char| !(c.is_ascii_digit() || c == ';'));
        match end {
            Some(e) if after.as_bytes()[e] == b'm' => {
                let params = &after[..e];
                let slot = params.parse::<u32>().ok().and_then(slot_for_sgr);
                match slot {
                    Some(i) => out.push_str(&fg_sequence(palette[i], truecolor)),
                    None => {
                        out.push_str("\x1b[");
                        out.push_str(&after[..=e]);
                    }
                }
                rest = &after[e + 1..];
            }
            _ => {
                out.push_str("\x1b[");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Rewrite `s` for the active theme and this terminal's color depth.
pub fn apply(s: &str) -> String {
    let theme = active();
    if theme.palette.is_none() {
        return s.to_string();
    }
    apply_to(theme, s, truecolor_supported())
}

/// A row of colored blocks showing a theme's palette, for `theme list`.
pub fn swatch(theme: &Theme, truecolor: bool) -> String {
    match theme.palette {
        None => "default terminal palette".to_string(),
        Some(p) => {
            let mut s = String::new();
            for c in p.iter() {
                s.push_str(&fg_sequence(*c, truecolor));
                s.push('█');
            }
            s.push_str("\x1b[0m");
            s
        }
    }
}

pub fn truecolor() -> bool {
    truecolor_supported()
}
