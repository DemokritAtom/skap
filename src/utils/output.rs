//! Consistent, colored terminal output helpers used by every command.
//!
//! Also owns the global "emoji or ASCII" mode, which is initialised once
//! from CLI flags + config + environment heuristics and then read freely
//! from anywhere without further argument plumbing.

use std::sync::atomic::{AtomicU8, Ordering};

use colored::Colorize;

// ---------------------------------------------------------------------------
// Emoji mode (process-global)
// ---------------------------------------------------------------------------

const EMOJI_AUTO: u8 = 0;
const EMOJI_ON: u8 = 1;
const EMOJI_OFF: u8 = 2;

static EMOJI_MODE: AtomicU8 = AtomicU8::new(EMOJI_AUTO);

/// Initialise emoji mode for the running process.
///
/// `cli_no_emoji` is the `--no-emoji` flag, `config_emoji` is the
/// `defaults.emoji` config value (defaults to `true`).
pub fn init_emoji(cli_no_emoji: bool, config_emoji: bool) {
    let mode = if cli_no_emoji || !config_emoji {
        EMOJI_OFF
    } else if emoji_terminal_supported() {
        EMOJI_ON
    } else {
        EMOJI_OFF
    };
    EMOJI_MODE.store(mode, Ordering::Relaxed);
}

/// True if the current process should print emoji.
pub fn emoji_enabled() -> bool {
    match EMOJI_MODE.load(Ordering::Relaxed) {
        EMOJI_ON => true,
        EMOJI_OFF => false,
        _ => emoji_terminal_supported(),
    }
}

/// Heuristic: assume emoji works only if we have a real UTF-8 terminal
/// and aren't running inside a CI environment.
fn emoji_terminal_supported() -> bool {
    if std::env::var("CI").is_ok() {
        return false;
    }
    let term_ok = std::env::var("TERM").map(|t| t != "dumb").unwrap_or(false);
    term_ok && is_utf8_locale(|name| std::env::var(name).ok())
}

/// POSIX precedence: LC_ALL, then LC_CTYPE, then LANG; empty means unset.
fn is_utf8_locale(var: impl Fn(&str) -> Option<String>) -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(var)
        .find(|value| !value.is_empty())
        .is_some_and(|value| value.to_uppercase().contains("UTF"))
}

/// Symbols for the docker compose status of a project. Returned as a
/// colored, fixed-width string so columns line up in `skap list`.
pub fn status_symbol(s: crate::core::docker::Status) -> String {
    use crate::core::docker::Status::*;
    if emoji_enabled() {
        match s {
            Up => "🟢 UP".to_string(),
            Down => "⚪ OFF".to_string(),
            Error => "🔴 ERR".to_string(),
            Unknown => dash().to_string(),
        }
    } else {
        match s {
            Up => "UP".green().to_string(),
            Down => "OFF".to_string(),
            Error => "ERR".red().to_string(),
            Unknown => dash().to_string(),
        }
    }
}

/// Symbol for a port's "is currently bound by some process" state.
pub fn port_status_symbol(in_use: bool) -> String {
    if emoji_enabled() {
        if in_use {
            "🟢 aktiv".to_string()
        } else {
            "⚪ frei".to_string()
        }
    } else if in_use {
        "USED".green().to_string()
    } else {
        "FREE".to_string()
    }
}

/// Terminal columns taken by `s`, ignoring ANSI escape sequences (`\x1b[...m`).
/// Table layout code needs this instead of `s.chars().count()` for any
/// string that may have already been colored via the `colored` crate –
/// counting the escape bytes as visible characters throws off column
/// alignment as soon as colors are enabled.
pub fn visible_width(s: &str) -> usize {
    let mut width = 0;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // Skip `ESC [ ... <final byte>` (CSI sequence).
            if chars.next() == Some('[') {
                for c2 in chars.by_ref() {
                    if c2.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            width += if is_wide(c) { 2 } else { 1 };
        }
    }
    width
}

/// Emoji drawn two columns wide – those skap uses itself (🟢 ⚪ 🔴) and
/// the common pictograph blocks. ✓ ✗ ⚠ are narrow.
fn is_wide(c: char) -> bool {
    matches!(c, '\u{26AA}' | '\u{26AB}' | '\u{1F300}'..='\u{1FAFF}')
}

// ---------------------------------------------------------------------------
// Symbols. Commands must use these instead of literal characters, so that
// `--no-emoji` really yields ASCII.
// ---------------------------------------------------------------------------

fn sym(emoji: &'static str, plain: &'static str) -> &'static str {
    if emoji_enabled() {
        emoji
    } else {
        plain
    }
}

/// Success.
pub fn check() -> &'static str {
    sym("✓", "[ok]")
}

/// Failure.
pub fn cross() -> &'static str {
    sym("✗", "[!!]")
}

/// Warning.
pub fn caution() -> &'static str {
    sym("⚠", "[??]")
}

/// Subordinate or neutral item.
pub fn dot() -> &'static str {
    sym("·", "..")
}

/// Hint, or "becomes".
pub fn arrow() -> &'static str {
    sym("→", "->")
}

/// Empty table cell.
pub fn dash() -> &'static str {
    sym("─", "-")
}

/// Horizontal line, `width` columns wide.
pub fn rule(width: usize) -> String {
    dash().repeat(width)
}

// ---------------------------------------------------------------------------
// Print helpers
// ---------------------------------------------------------------------------

/// Green checkmark – successful operation.
pub fn success(msg: &str) {
    println!("{} {}", check().green().bold(), msg);
}

/// Red cross – fatal/expected error written to stderr.
pub fn error(msg: &str) {
    eprintln!("{} {}", cross().red().bold(), msg);
}

/// Yellow warning sign – non-fatal issue written to stderr.
pub fn warn(msg: &str) {
    eprintln!("{} {}", caution().yellow().bold(), msg);
}

/// Cyan arrow – hint, suggested next action, or generic info.
pub fn info(msg: &str) {
    println!("{} {}", arrow().cyan(), msg);
}

/// Dimmed dot – subordinate progress step.
pub fn step(msg: &str) {
    println!("{} {}", dot().dimmed(), msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_width_ignores_ansi_codes() {
        // Built by hand rather than via `colored`, whose output depends
        // on TTY/env detection and would make this test flaky under
        // `cargo test` (no real terminal attached, colors may be
        // suppressed automatically).
        let colored = "\x1b[32mUP\x1b[0m";
        assert_eq!(visible_width(colored), 2);
    }

    #[test]
    fn visible_width_matches_plain_char_count_without_colors() {
        assert_eq!(visible_width("hello"), 5);
        assert_eq!(visible_width(""), 0);
    }

    #[test]
    fn visible_width_counts_emoji_as_two_columns() {
        assert_eq!(visible_width("🟢 UP"), 5);
        assert_eq!(visible_width("⚪ OFF"), 6);
        assert_eq!(visible_width("🔴 ERR"), 6);
        assert_eq!(visible_width("✓ ─ ⚠"), 5);
    }

    #[test]
    fn locale_precedence() {
        let utf8 = |vars: &[(&str, &str)]| {
            is_utf8_locale(|name| {
                let var = vars.iter().find(|(n, _)| *n == name)?;
                Some(var.1.to_string())
            })
        };
        assert!(utf8(&[("LANG", "de_DE.UTF-8")]));
        assert!(utf8(&[("LANG", "C"), ("LC_CTYPE", "C.utf8")]));
        assert!(!utf8(&[("LANG", "de_DE.UTF-8"), ("LC_ALL", "C")]));
        assert!(utf8(&[("LANG", "de_DE.UTF-8"), ("LC_ALL", "")]));
        assert!(!utf8(&[]));
    }

    #[test]
    fn visible_width_handles_multiple_sequences() {
        let s = "\x1b[31ma\x1b[0m\x1b[1mbc\x1b[0m";
        assert_eq!(visible_width(s), 3);
    }
}
