use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::Color,
};
use texo::theme;

const HOVER_BACKGROUND: Color = Color::Rgb(54, 61, 83);
const HOVER_ACTIVE_BACKGROUND: Color = Color::Rgb(221, 232, 255);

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
            // Keep existing foreground colors and focus markers. Filled buttons with
            // dark text need a light hover background to retain contrast.
            cell.bg = if cell.fg == theme::BACKGROUND || cell.bg == theme::ACCENT {
                HOVER_ACTIVE_BACKGROUND
            } else {
                HOVER_BACKGROUND
            };
            if cell.fg == theme::MUTED {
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
