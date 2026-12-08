use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::Color,
};
use texo::theme;

const HOVER_BACKGROUND: Color = Color::Rgb(54, 61, 83);
const HOVER_KEYCAP: Color = Color::Rgb(51, 54, 64);
const HOVER_ACCENT: Color = Color::Rgb(154, 192, 252);
const HOVER_GREEN: Color = Color::Rgb(180, 235, 175);
const HOVER_LAVENDER: Color = Color::Rgb(215, 183, 251);
const HOVER_ERROR: Color = Color::Rgb(248, 157, 181);

#[derive(Clone, Copy, Default)]
pub(crate) struct Hover(Option<Position>);

impl Hover {
    pub(crate) fn at(position: Position) -> Self {
        Self(Some(position))
    }

    pub(crate) fn position(self) -> Option<Position> {
        self.0
    }

    pub(crate) fn when(self, enabled: bool) -> Self {
        if enabled { self } else { Self::default() }
    }

    pub(crate) fn contains(self, area: Rect) -> bool {
        self.position()
            .is_some_and(|position| area.contains(position))
    }

    pub(crate) fn paint(self, frame: &mut Frame, area: Rect) {
        if !self.contains(area) {
            return;
        }

        let buffer = frame.buffer_mut();
        for position in area.intersection(buffer.area).positions() {
            let cell = &mut buffer[position];
            // Keep the fill hue that identifies buttons and selected controls.
            cell.bg = match cell.bg {
                theme::ACCENT => HOVER_ACCENT,
                theme::GREEN => HOVER_GREEN,
                theme::LAVENDER => HOVER_LAVENDER,
                theme::ERROR => HOVER_ERROR,
                _ => HOVER_BACKGROUND,
            };
            if cell.fg == theme::MUTED {
                cell.fg = theme::TEXT;
            }
        }
    }

    pub(crate) fn paint_shortcut(self, frame: &mut Frame, area: Rect) {
        if !self.contains(area) {
            return;
        }

        let buffer = frame.buffer_mut();
        for position in area.intersection(buffer.area).positions() {
            let cell = &mut buffer[position];
            if cell.bg == theme::KEYCAP {
                cell.bg = HOVER_KEYCAP;
            } else if cell.fg == theme::MUTED {
                cell.fg = theme::TEXT;
            }
        }
    }

    pub(crate) fn paint_each(self, frame: &mut Frame, areas: impl IntoIterator<Item = Rect>) {
        for area in areas {
            self.paint(frame, area);
        }
    }

    pub(crate) fn rows(self, frame: &mut Frame, area: Rect, offset: usize, count: usize) {
        let visible = count.saturating_sub(offset).min(usize::from(area.height));
        self.row(
            frame,
            Rect {
                height: visible as u16,
                ..area
            },
        );
    }

    pub(crate) fn row(self, frame: &mut Frame, area: Rect) {
        if let Some(position) = self.position().filter(|&position| area.contains(position)) {
            self.paint(frame, Rect::new(area.x, position.y, area.width, 1));
        }
    }
}
