//! ANSI color codes.

use crate::tk::fmt::{out, tr};
use crate::tk::strutil::{NPOS, find_first_of, is_numeric};
use crate::{f, say};
use std::sync::atomic::{AtomicUsize, Ordering};

pub static COLORSCHEME: AtomicUsize = AtomicUsize::new(0);
pub const RESET: &str = "\x1B[0m";

const NONE: u32 = 50;
const BOLD: u32 = 1;
const FG: u32 = 30;

fn lookup(name: &str) -> Option<u32> {
    Some(match name {
        "" | "default" => 0,
        "none" => NONE,
        "bold" => BOLD,
        "italic" => 3,
        "underline" | "underlined" => 4,
        "blink" => 5,
        "inverse" | "invert" => 7,
        "black" => FG,
        "red" => FG + 1,
        "green" => FG + 2,
        "brown" | "yellow" => FG + 3,
        "blue" => FG + 4,
        "purple" => FG + 5,
        "cyan" => FG + 6,
        "gray" | "white" => FG + 7,
        _ => return None,
    })
}

/// Translate a specification like "yellow,1;blue;underline|red" to an escape sequence.
pub fn parse_color(s: &str) -> Result<String, String> {
    if s.is_empty() {
        return Ok(RESET.to_string());
    }
    let mut currpos = 0;
    let mut first_endpos = NPOS;
    let mut endpos;
    let mut i = COLORSCHEME.load(Ordering::Relaxed);
    loop {
        endpos = find_first_of(s, "|", currpos);
        if i == 0 {
            break;
        }
        if endpos == NPOS {
            // colorscheme is too high
            currpos = 0;
            endpos = first_endpos;
            break;
        }
        if first_endpos == NPOS {
            first_endpos = endpos;
        }
        currpos = endpos + 1;
        i -= 1;
    }
    if currpos == endpos || currpos >= s.len() {
        return Ok(RESET.to_string());
    }
    let (mut fg, mut bg, mut markers) = (String::new(), String::new(), String::new());
    let (mut bold, mut havecol, mut noreset) = (false, false, false);
    loop {
        let nextpos = find_first_of(s, ",;|", currpos);
        let curr = &s[currpos..nextpos.min(s.len())];
        let mut iscol = 0;
        let mut col = match lookup(curr) {
            Some(NONE) => {
                if !havecol {
                    noreset = true;
                    havecol = true;
                }
                NONE
            }
            Some(0) => {
                havecol = true;
                NONE
            }
            Some(BOLD) => {
                bold = true;
                NONE
            }
            Some(c) => {
                iscol = (c >= FG) as i32;
                c
            }
            None if curr.len() <= 3 && is_numeric(curr) => {
                iscol = -1;
                FG + 8
            }
            None => return Err(f!(tr("illegal color name \"%s\" in \"%s\""), curr, s)),
        };
        if col != NONE {
            if iscol != 0 && havecol {
                col += 10;
            }
            let code = if iscol < 0 { format!(";{col};5;{curr}") } else { format!(";{col}") };
            if iscol == 0 {
                markers.push_str(&code);
            } else if !havecol {
                fg = code;
                havecol = true;
            } else if bg.is_empty() {
                bg = code;
            } else {
                return Err(f!(tr("more than two colors specified in \"%s\""), s));
            }
        }
        if nextpos == endpos {
            break;
        }
        currpos = nextpos + 1;
        if s.as_bytes()[nextpos] == b',' {
            let nextpos = find_first_of(s, ";|", currpos);
            match &s[currpos..nextpos.min(s.len())] {
                "1" => bold = true,
                "0" => bold = false,
                "" => return Err(f!(tr("invalid brightness value \"%s\""), "")),
                _ => {}
            }
            if nextpos == endpos {
                break;
            }
            currpos = nextpos + 1;
        }
    }
    let mut code = String::new();
    if havecol && !noreset {
        code.push_str(";0");
    }
    if bold {
        code.push_str(";1");
    }
    code += &markers;
    code += &fg;
    code += &bg;
    Ok(match code.strip_prefix(';') {
        Some(c) => format!("\x1B[{c}m"),
        None => String::new(),
    })
}

/// Output the sequences setting the standard 256 color palette.
pub fn ansi_palette() {
    let trans = |c: u32| if c != 0 { c * 40 + 55 } else { 0 };
    for c in 0..216 {
        let (r, g, b) = (trans(c / 36), trans(c / 6 % 6), trans(c % 6));
        out(&format!("\x1B]4;{};rgb:{r:02x}/{g:02x}/{b:02x}\x1B\\", 16 + c));
    }
    for gray in 0..24 {
        let t = gray * 10 + 8;
        out(&format!("\x1B]4;{};rgb:{t:02x}/{t:02x}/{t:02x}\x1B\\", 232 + gray));
    }
}

pub const PALETTE_D0: u8 = 1;
pub const PALETTE_D1: u8 = 2;
pub const PALETTE_L0: u8 = 4;
pub const PALETTE_L1: u8 = 8;
pub const PALETTE_B: u8 = 16;

/// foreground > 0: colored text on dark, < 0: on light, 0: colored background
fn palette(foreground: i32, bold: bool, title: &str) {
    let output = |color: u32, fg: u32, dark: u32, light: u32| {
        let (f, b) = match foreground {
            0 => (fg, color),
            1.. => (color, dark),
            _ => (color, light),
        };
        out(&format!("\x1B[{}38;5;{f};48;5;{b}m{color:3} ", if bold { "1;" } else { "" }));
    };
    let resetnl = || out(&format!("{RESET}\n"));
    say!(tr("System Colors (%s):"), title);
    for color in 0..16 {
        if color == 8 {
            resetnl();
        }
        let (fg, dark) = if color == 0 { (7, 238) } else { (0, 0) };
        output(color, fg, dark, if color % 4 == 3 { 248 } else { 7 });
    }
    resetnl();
    out("\n");
    say!(tr("6x6x6 Color Cube (%s):"), title);
    for red_s in [0, 3] {
        for green in 0..6 {
            for red in red_s..red_s + 3 {
                if red != red_s {
                    out(" ");
                }
                for blue in 0..6 {
                    let bright = green * 4 + red * 3 + blue;
                    output(
                        16 + red * 36 + green * 6 + blue,
                        if bright < 12 { 7 } else { 0 },
                        if green != 0 || red != 0 || blue > 2 { 0 } else { 238 },
                        if bright > 26 { 244 } else { 7 },
                    );
                }
                out(RESET);
            }
            out("\n");
        }
        out("\n");
    }
    say!(tr("Grayscale Ramp (%s):"), title);
    for color in 232..256 {
        output(
            color,
            if color <= 243 { 7 } else { 0 },
            if color <= 234 { 238 } else { 0 },
            if color <= 247 { 7 } else { 244 },
        );
        if color == 243 {
            resetnl();
        }
    }
    resetnl();
}

pub fn print_palette(which: u8) {
    let mut first = true;
    for (flag, foreground, bold, title) in [
        (PALETTE_L0, -1, false, "light, normal"),
        (PALETTE_L1, -1, true, "light, bright"),
        (PALETTE_D0, 1, false, "dark, normal"),
        (PALETTE_D1, 1, true, "dark, bright"),
        (PALETTE_B, 0, false, "background"),
    ] {
        if which & flag != 0 {
            if !first {
                out("\n");
            }
            first = false;
            palette(foreground, bold, &tr(title));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(parse_color("yellow,1;blue;underline").unwrap(), "\x1B[0;1;4;33;44m");
        assert_eq!(parse_color("none").unwrap(), "");
        assert_eq!(parse_color("202").unwrap(), "\x1B[0;38;5;202m");
        assert!(parse_color("foo").is_err());
    }
}
