use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub name: &'static str,
    pub accent: Color,
    /// Text on a background of `accent`, `danger` or `warning`.
    pub on_accent: Color,
    pub text: Color,
    pub muted: Color,
    pub border: Color,
    /// The header bar.
    pub surface: Color,
    /// Text on `surface`.
    pub on_surface: Color,
    pub selection: Style,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
}

impl Theme {
    pub fn badge(&self, background: Color) -> Style {
        Style::new()
            .fg(self.on_accent)
            .bg(background)
            .add_modifier(Modifier::BOLD)
    }
}

const fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// The terminal's own colours.
pub const TERMINAL: Theme = Theme {
    name: "terminal",
    accent: Color::Cyan,
    on_accent: Color::Black,
    text: Color::Reset,
    muted: Color::DarkGray,
    border: Color::DarkGray,
    surface: Color::DarkGray,
    on_surface: Color::White,
    selection: Style::new().add_modifier(Modifier::REVERSED),
    success: Color::Green,
    warning: Color::Yellow,
    danger: Color::Red,
};

pub const THEMES: [Theme; 5] = [
    TERMINAL,
    Theme {
        name: "catppuccin",
        accent: rgb(0x89b4fa),
        on_accent: rgb(0x11111b),
        text: rgb(0xcdd6f4),
        muted: rgb(0x7f849c),
        border: rgb(0x585b70),
        surface: rgb(0x313244),
        on_surface: rgb(0xcdd6f4),
        selection: Style::new().fg(rgb(0xcdd6f4)).bg(rgb(0x45475a)),
        success: rgb(0xa6e3a1),
        warning: rgb(0xf9e2af),
        danger: rgb(0xf38ba8),
    },
    Theme {
        name: "nord",
        accent: rgb(0x88c0d0),
        on_accent: rgb(0x2e3440),
        text: rgb(0xeceff4),
        muted: rgb(0x7b88a1),
        border: rgb(0x4c566a),
        surface: rgb(0x3b4252),
        on_surface: rgb(0xeceff4),
        selection: Style::new().fg(rgb(0xeceff4)).bg(rgb(0x434c5e)),
        success: rgb(0xa3be8c),
        warning: rgb(0xebcb8b),
        danger: rgb(0xbf616a),
    },
    Theme {
        name: "gruvbox",
        accent: rgb(0x83a598),
        on_accent: rgb(0x282828),
        text: rgb(0xebdbb2),
        muted: rgb(0x928374),
        border: rgb(0x665c54),
        surface: rgb(0x3c3836),
        on_surface: rgb(0xebdbb2),
        selection: Style::new().fg(rgb(0xebdbb2)).bg(rgb(0x504945)),
        success: rgb(0xb8bb26),
        warning: rgb(0xfabd2f),
        danger: rgb(0xfb4934),
    },
    Theme {
        name: "dracula",
        accent: rgb(0xbd93f9),
        on_accent: rgb(0x282a36),
        text: rgb(0xf8f8f2),
        muted: rgb(0x6272a4),
        border: rgb(0x44475a),
        surface: rgb(0x343746),
        on_surface: rgb(0xf8f8f2),
        selection: Style::new().fg(rgb(0xf8f8f2)).bg(rgb(0x44475a)),
        success: rgb(0x50fa7b),
        warning: rgb(0xf1fa8c),
        danger: rgb(0xff5555),
    },
];

pub fn by_name(name: &str) -> Option<Theme> {
    THEMES.into_iter().find(|theme| theme.name == name)
}

pub fn names() -> String {
    THEMES.map(|theme| theme.name).join(", ")
}

pub fn next(current: &Theme) -> Theme {
    let index = THEMES
        .iter()
        .position(|theme| theme.name == current.name)
        .unwrap_or(0);
    THEMES[(index + 1) % THEMES.len()]
}
