//! The logo: big on the welcome screen, in the help and for `--version`; small where the big one does not fit.
//! `clou` and `deck` get different colours (the `d` belongs to both words, so to the one that names the tool), the
//! shadow of the big one a third.

/// Six lines, 66 columns.
pub const BIG: [&str; 6] = [
    " ██████╗██╗      ██████╗ ██╗   ██╗██████╗ ███████╗ ██████╗██╗  ██╗",
    "██╔════╝██║     ██╔═══██╗██║   ██║██╔══██╗██╔════╝██╔════╝██║ ██╔╝",
    "██║     ██║     ██║   ██║██║   ██║██║  ██║█████╗  ██║     █████╔╝ ",
    "██║     ██║     ██║   ██║██║   ██║██║  ██║██╔══╝  ██║     ██╔═██╗ ",
    "╚██████╗███████╗╚██████╔╝╚██████╔╝██████╔╝███████╗╚██████╗██║  ██╗",
    " ╚═════╝╚══════╝ ╚═════╝  ╚═════╝ ╚═════╝ ╚══════╝ ╚═════╝╚═╝  ╚═╝",
];
/// The column where `deck` starts in [`BIG`].
const BIG_DECK: usize = 34;

/// Two lines, 31 columns.
pub const SMALL: [&str; 2] = [
    "█▀▀ █   █▀█ █ █ █▀▄ █▀▀ █▀▀ █▄▀",
    "█▄▄ █▄▄ █▄█ █▄█ █▄▀ ██▄ █▄▄ █ █",
];
const SMALL_DECK: usize = 16;

/// Which part of the logo a character belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Cloud,
    Deck,
    Shadow,
    Space,
}

/// The logo that fits into `width`, each line in runs of characters of the same part.
pub fn fitting(width: usize) -> Vec<Vec<(Part, String)>> {
    let (lines, deck): (&[&str], usize) = if width >= width_of(&BIG) {
        (&BIG, BIG_DECK)
    } else {
        (&SMALL, SMALL_DECK)
    };
    lines.iter().map(|line| runs(line, deck)).collect()
}

pub fn width_of(lines: &[&str]) -> usize {
    lines
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0)
}

fn runs(line: &str, deck: usize) -> Vec<(Part, String)> {
    let mut runs: Vec<(Part, String)> = Vec::new();
    for (column, c) in line.chars().enumerate() {
        let part = match c {
            ' ' => Part::Space,
            '█' | '▀' | '▄' if column >= deck => Part::Deck,
            '█' | '▀' | '▄' => Part::Cloud,
            _ => Part::Shadow,
        };
        match runs.last_mut() {
            Some((last, text)) if *last == part => text.push(c),
            _ => runs.push((part, c.to_string())),
        }
    }
    runs
}

/// The big logo in ANSI colours for a terminal, with the version below.
pub fn ansi(version: &str) -> String {
    let mut out = String::new();
    for line in fitting(usize::MAX) {
        for (part, text) in line {
            let code = match part {
                Part::Cloud => "1",
                Part::Deck => "1;36",
                Part::Shadow => "90",
                Part::Space => "0",
            };
            out.push_str(&format!("\x1b[{code}m{text}\x1b[0m"));
        }
        out.push('\n');
    }
    out.push_str(&format!("\ncloudeck {version}\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_a_logo_are_equally_wide() {
        for logo in [&BIG[..], &SMALL[..]] {
            let width = width_of(logo);
            assert!(logo.iter().all(|line| line.chars().count() == width));
        }
        assert_eq!(width_of(&BIG), 66);
    }

    #[test]
    fn deck_starts_with_the_d() {
        let first = &fitting(66)[0];
        let deck: String = first
            .iter()
            .skip_while(|(part, _)| *part != Part::Deck)
            .map(|(_, text)| text.as_str())
            .collect();
        assert!(BIG[0].ends_with(&deck));
        assert!(deck.starts_with("██████╗ ███████╗"), "the D and the E");
        assert_eq!(fitting(40).len(), SMALL.len(), "too narrow for the big one");
    }
}
