use color_eyre::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout},
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

#[derive(Debug, Default)]
pub struct App {
    should_quit: bool,
}

impl App {
    pub fn run(mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        while !self.should_quit {
            terminal.draw(|frame| self.render(frame))?;
            if let Event::Key(key) = event::read()? {
                // Windows and the kitty protocol also report key releases
                if key.kind == KeyEventKind::Press {
                    self.on_key(key);
                }
            }
        }
        Ok(())
    }

    fn on_key(&mut self, key: KeyEvent) {
        match (key.modifiers, key.code) {
            (_, KeyCode::Char('q')) | (KeyModifiers::CONTROL, KeyCode::Char('c')) => {
                self.should_quit = true;
            }
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame) {
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());

        frame.render_widget(
            Line::from(vec![
                Span::styled(" awsdeck ", Style::new().add_modifier(Modifier::REVERSED)),
                Span::raw(" no profile"),
            ]),
            header,
        );

        let [middle] = Layout::vertical([Constraint::Length(2)])
            .flex(ratatui::layout::Flex::Center)
            .areas(body);
        frame.render_widget(Block::bordered(), body);
        frame.render_widget(
            Paragraph::new(vec![
                Line::from("No project loaded".bold()),
                Line::from("Nothing to show yet.".dim()),
            ])
            .centered(),
            middle,
        );

        frame.render_widget(Line::from(vec![" q".bold(), " quit".dim()]), footer);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn q_and_ctrl_c_quit() {
        for event in [
            key(KeyCode::Char('q'), KeyModifiers::NONE),
            key(KeyCode::Char('c'), KeyModifiers::CONTROL),
        ] {
            let mut app = App::default();
            app.on_key(event);
            assert!(app.should_quit);
        }
    }

    #[test]
    fn other_keys_do_not_quit() {
        let mut app = App::default();
        app.on_key(key(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(!app.should_quit);
    }

    #[test]
    fn renders_empty_screen() {
        let mut terminal = Terminal::new(TestBackend::new(50, 9)).unwrap();
        let app = App::default();
        terminal.draw(|frame| app.render(frame)).unwrap();
        insta::assert_snapshot!(terminal.backend());
    }
}
