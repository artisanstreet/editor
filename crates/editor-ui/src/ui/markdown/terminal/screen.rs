use std::cell::OnceCell;
use std::sync::Arc;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::parser::{Params, Parser, Perform};
use super::style::{TerminalLine, TerminalRun, TerminalStyle};

#[derive(Clone, Debug)]
struct Cell {
    ch: char,
    combining: Vec<char>,
    style: Option<Arc<TerminalStyle>>,
}

const BLANK: Cell = Cell {
    ch: ' ',
    combining: Vec::new(),
    style: None,
};

#[derive(Debug, Default)]
struct Editing {
    cells: Vec<Cell>,
    rendered: OnceCell<TerminalLine>,
}

impl Editing {
    fn cells_mut(&mut self) -> &mut Vec<Cell> {
        self.rendered.take();
        &mut self.cells
    }

    fn from_line(line: &TerminalLine, columns: usize) -> Self {
        let mut editing = Self {
            cells: Vec::with_capacity(columns),
            rendered: OnceCell::new(),
        };
        let mut runs = line.runs.iter().peekable();
        let mut pen = None;
        let mut col = 0;
        for (byte, ch) in line.text.char_indices() {
            if runs.peek().is_some_and(|run| byte >= run.range.end) {
                runs.next();
                pen = None;
            }
            if let Some(run) = runs.peek()
                && byte == run.range.start
            {
                pen = Some(Arc::new(run.style.clone()));
            }
            col = editing.print(col, ch, pen.clone());
        }
        editing
    }

    fn materialize(&self) -> TerminalLine {
        let mut line = TerminalLine {
            text: String::with_capacity(self.cells.len()),
            runs: Vec::new(),
        };
        for cell in &self.cells {
            if cell.ch != '\0' {
                let start = line.text.len();
                line.text.push(cell.ch);
                line.text.extend(&cell.combining);
                append_style(&mut line, start, cell.style.as_deref());
            }
        }
        line
    }
}

fn append_style(line: &mut TerminalLine, start: usize, style: Option<&TerminalStyle>) {
    if let Some(style) = style {
        if let Some(run) = line.runs.last_mut()
            && run.range.end == start
            && &run.style == style
        {
            run.range.end = line.text.len();
        } else {
            line.runs.push(TerminalRun {
                range: start..line.text.len(),
                style: style.clone(),
            });
        }
    }
}

#[derive(Debug, Default)]
enum Line {
    #[default]
    Empty,
    Packed {
        line: Box<TerminalLine>,
        columns: usize,
    },
    Editing(Box<Editing>),
}

impl Line {
    fn columns(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Packed { columns, .. } => *columns,
            Self::Editing(row) => row.cells.len(),
        }
    }

    fn rendered(&self) -> &TerminalLine {
        static EMPTY: TerminalLine = TerminalLine {
            text: String::new(),
            runs: Vec::new(),
        };
        match self {
            Self::Empty => &EMPTY,
            Self::Packed { line, .. } => line,
            Self::Editing(row) => row.rendered.get_or_init(|| row.materialize()),
        }
    }

    fn edit(&mut self) -> &mut Editing {
        let row = match self {
            Self::Editing(row) => return row,
            Self::Empty => Editing::default(),
            Self::Packed { line, columns } => Editing::from_line(line, *columns),
        };
        *self = Self::Editing(Box::new(row));
        match self {
            Self::Editing(row) => row,
            Self::Packed { .. } | Self::Empty => {
                unreachable!("invariant: the edited row has cells")
            }
        }
    }

    fn pack(&mut self) {
        if let Self::Editing(row) = self {
            let columns = row.cells.len();
            *self = if columns == 0 {
                Self::Empty
            } else {
                let line = row.rendered.take().unwrap_or_else(|| row.materialize());
                Self::Packed {
                    line: Box::new(line),
                    columns,
                }
            };
        }
    }

    fn print(&mut self, col: usize, ch: char, pen: Option<&Arc<TerminalStyle>>) -> usize {
        if ch.is_ascii() && col >= self.columns() {
            if matches!(self, Self::Empty) {
                *self = Self::Packed {
                    line: Box::default(),
                    columns: 0,
                };
            }
            if let Self::Packed { line, columns } = self {
                line.text.extend(std::iter::repeat_n(' ', col - *columns));
                let start = line.text.len();
                line.text.push(ch);
                append_style(line, start, pen.map(Arc::as_ref));
                *columns = col + 1;
                return *columns;
            }
        }
        self.edit().print(col, ch, pen.cloned())
    }
}

#[derive(Debug)]
struct Grid {
    lines: Vec<Line>,
    row: usize,
    col: usize,
    saved: Option<(usize, usize)>,
    pen: Option<Arc<TerminalStyle>>,
    cleared_lines: u64,
}

impl Grid {
    fn new() -> Self {
        Self {
            lines: vec![Line::Empty],
            row: 0,
            col: 0,
            saved: None,
            pen: None,
            cleared_lines: 0,
        }
    }

    fn content_len(&self) -> usize {
        self.lines.len() - usize::from(self.lines.last().is_some_and(|line| line.columns() == 0))
    }

    fn select(&mut self, row: usize) {
        if self.row != row {
            self.lines[self.row].pack();
            self.row = row;
        }
    }

    fn index(&mut self) {
        if self.row + 1 == self.lines.len() {
            self.lines.push(Line::Empty);
        }
        self.select(self.row + 1);
    }

    fn move_to_row(&mut self, target: usize) {
        if target >= self.lines.len() {
            self.lines.resize_with(target + 1, Line::default);
        }
        self.select(target);
    }

    fn erase_in_line(&mut self, mode: u32) {
        let col = self.col;
        let cells = self.lines[self.row].edit().cells_mut();
        match mode {
            0 => {
                if col > 0 && cells.get(col).is_some_and(|cell| cell.ch == '\0') {
                    cells[col - 1] = BLANK;
                }
                cells.truncate(col);
            }
            1 => {
                let wide = cells.get(col + 1).is_some_and(|cell| cell.ch == '\0');
                let end = (col + 1 + usize::from(wide)).min(cells.len());
                cells[..end].fill(BLANK);
            }
            2 => cells.clear(),
            _ => {}
        }
    }

    fn erase_in_display(&mut self, mode: u32) {
        match mode {
            0 => {
                self.erase_in_line(0);
                self.lines.truncate(self.row + 1);
            }
            1 => {
                for line in &mut self.lines[..self.row] {
                    *line = Line::Empty;
                }
                self.erase_in_line(1);
            }
            2 | 3 => self.clear_screen(),
            _ => {}
        }
    }

    fn clear_screen(&mut self) {
        self.cleared_lines +=
            u64::try_from(self.content_len()).expect("invariant: terminal lines fit in u64");
        self.lines.clear();
        self.lines.push(Line::Empty);
        self.row = 0;
        self.saved = None;
    }

    const fn save_cursor(&mut self) {
        self.saved = Some((self.row, self.col));
    }

    fn restore_cursor(&mut self) {
        if let Some((row, col)) = self.saved {
            self.select(row.min(self.lines.len() - 1));
            self.col = col;
        }
    }

    fn set_pen(&mut self, style: TerminalStyle) {
        self.pen = (style != TerminalStyle::default()).then(|| Arc::new(style));
    }
}

fn cluster_text(cell: &Cell) -> String {
    std::iter::once(cell.ch)
        .chain(cell.combining.iter().copied())
        .collect()
}

fn cluster_before(cells: &[Cell], col: usize) -> Option<usize> {
    let last = col.checked_sub(1)?;
    match cells.get(last)?.ch {
        '\0' => last.checked_sub(1).filter(|start| cells[*start].ch != '\0'),
        _ => Some(last),
    }
}

fn extends(cell: &Cell, ch: char) -> bool {
    let candidate = cell.combining.last() == Some(&'\u{200D}')
        || matches!(ch, '\u{1F1E6}'..='\u{1F1FF}' | '\u{1F3FB}'..='\u{1F3FF}');
    if !candidate {
        return false;
    }
    let cluster = cluster_text(cell);
    let joined = format!("{cluster}{ch}");
    joined.width() < cluster.width() + UnicodeWidthChar::width(ch).unwrap_or(0)
}

impl Editing {
    fn widen_cluster(&mut self, start: usize, col: usize) -> usize {
        let cells = &self.cells;
        let narrow = cells.get(start + 1).is_none_or(|cell| cell.ch != '\0');
        if !narrow || col != start + 1 || cluster_text(&cells[start]).width() < 2 {
            return col;
        }
        let cells = self.cells_mut();
        if cells.get(start + 2).is_some_and(|cell| cell.ch == '\0') {
            cells[start + 2] = BLANK;
        }
        if cells.len() < start + 2 {
            cells.resize(start + 2, BLANK);
        }
        cells[start + 1] = Cell { ch: '\0', ..BLANK };
        start + 2
    }

    fn print(&mut self, col: usize, ch: char, style: Option<Arc<TerminalStyle>>) -> usize {
        let width = UnicodeWidthChar::width(ch).unwrap_or(0);
        let previous = cluster_before(&self.cells, col.min(self.cells.len()));
        if let Some(start) = previous
            && (width == 0 || (col <= self.cells.len() && extends(&self.cells[start], ch)))
        {
            self.cells_mut()[start].combining.push(ch);
            return if width > 0 || ch == '\u{fe0f}' {
                self.widen_cluster(start, col)
            } else {
                col
            };
        }
        if width == 0 {
            return col;
        }
        let cells = self.cells_mut();
        if cells.get(col).is_some_and(|cell| cell.ch == '\0') && col > 0 {
            cells[col - 1] = BLANK;
        }
        if cells.get(col + width).is_some_and(|cell| cell.ch == '\0') {
            cells[col + width] = BLANK;
        }
        if cells.len() < col + width {
            cells.resize(col + width, BLANK);
        }
        cells[col] = Cell { ch, style, ..BLANK };
        if width == 2 {
            cells[col + 1] = Cell { ch: '\0', ..BLANK };
        }
        col + width
    }
}

impl Perform for Grid {
    fn print(&mut self, ch: char) {
        self.col = self.lines[self.row].print(self.col, ch, self.pen.as_ref());
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' | 0x0b | 0x0c => {
                self.index();
                self.col = 0;
            }
            b'\r' => self.col = 0,
            b'\t' => self.col = (self.col / 8 + 1) * 8,
            0x08 => self.col = self.col.saturating_sub(1),
            _ => {}
        }
    }

    fn csi(&mut self, params: &Params, final_byte: u8) {
        let mode = params.first(0);
        let amount = |index: usize| (params.first(index) as usize).max(1);
        match final_byte {
            b'm' => {
                let mut style = self
                    .pen
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(TerminalStyle::default);
                style.apply_sgr(params);
                self.set_pen(style);
            }
            b'K' => self.erase_in_line(mode),
            b'J' => self.erase_in_display(mode),
            b'A' => self.select(self.row.saturating_sub(amount(0))),
            b'F' => {
                self.select(self.row.saturating_sub(amount(0)));
                self.col = 0;
            }
            b'B' => self.select(self.row.saturating_add(amount(0)).min(self.lines.len() - 1)),
            b'E' => {
                self.select(self.row.saturating_add(amount(0)).min(self.lines.len() - 1));
                self.col = 0;
            }
            b'C' => {
                self.col = self.col.saturating_add(amount(0)).min(
                    self.lines[self.row]
                        .columns()
                        .saturating_add(usize::from(u16::MAX)),
                );
            }
            b'D' => self.col = self.col.saturating_sub(amount(0)),
            b'G' | b'`' => self.col = amount(0) - 1,
            b'H' | b'f' => {
                self.move_to_row(amount(0) - 1);
                self.col = amount(1) - 1;
            }
            b'd' => self.move_to_row(amount(0) - 1),
            b's' => self.save_cursor(),
            b'u' => self.restore_cursor(),
            _ => {}
        }
    }

    fn esc(&mut self, final_byte: u8) {
        match final_byte {
            b'7' => self.save_cursor(),
            b'8' => self.restore_cursor(),
            b'c' => {
                self.clear_screen();
                self.set_pen(TerminalStyle::default());
                self.col = 0;
            }
            b'D' => self.index(),
            b'E' => {
                self.index();
                self.col = 0;
            }
            b'M' => self.select(self.row.saturating_sub(1)),
            _ => {}
        }
    }

    fn osc(&mut self, payload: &[u8]) {
        let Some(rest) = payload.strip_prefix(b"8;") else {
            return;
        };
        let target = rest
            .iter()
            .position(|&byte| byte == b';')
            .map_or(&[][..], |split| &rest[split + 1..]);
        let link = (!target.is_empty())
            .then(|| Arc::<str>::from(String::from_utf8_lossy(target).as_ref()));
        let style = TerminalStyle {
            link,
            ..self
                .pen
                .as_deref()
                .cloned()
                .unwrap_or_else(TerminalStyle::default)
        };
        self.set_pen(style);
    }
}

#[derive(Debug)]
pub struct TerminalScreen {
    parser: Parser,
    grid: Grid,
}

impl Default for TerminalScreen {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalScreen {
    #[must_use]
    pub fn new() -> Self {
        Self {
            parser: Parser::default(),
            grid: Grid::new(),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.parser.advance(byte, &mut self.grid);
        }
    }

    #[must_use]
    pub fn line_count(&self) -> usize {
        self.grid.content_len()
    }

    fn lines(&self) -> impl DoubleEndedIterator<Item = &TerminalLine> + ExactSizeIterator {
        self.grid
            .lines
            .iter()
            .take(self.grid.content_len())
            .map(Line::rendered)
    }

    #[must_use]
    pub fn line(&self, index: usize) -> Option<&TerminalLine> {
        if index >= self.grid.content_len() {
            return None;
        }
        self.grid.lines.get(index).map(Line::rendered)
    }

    #[must_use]
    pub fn plain_text(&self) -> String {
        let mut text = String::new();
        for (index, line) in self.lines().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            text.push_str(&line.text);
        }
        text
    }

    #[must_use]
    pub const fn cleared_earlier(&self) -> bool {
        self.grid.cleared_lines > 0
    }

    #[must_use]
    pub const fn cleared_line_count(&self) -> u64 {
        self.grid.cleared_lines
    }
}

#[cfg(test)]
#[path = "../../../../tests/markdown/terminal/screen.rs"]
mod tests;
