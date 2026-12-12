//! StoatSheet: an unprivileged everyday spreadsheet over the user VFS.
//!
//! The grid, the bounded formula evaluator and the CSV reader/writer live in
//! the application's own address space. Nothing here is a kernel screen or a
//! privileged service: the app opens and saves ordinary files through
//! `crate::fs`, just as Stoat Notes does. Formulas cover cell references,
//! arithmetic with parentheses, and SUM/AVERAGE/MIN/MAX over rectangular
//! ranges. Errors are values in the cell, never a panic or a desktop hang.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::{max, min};

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_vfs::{NodeKind, path};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::dialog::{Dialog, DialogEvent};
use crate::picker::{PickerEntry, PickerEvent, PickerFs, PickerModal, PickerMode};
use crate::ui::cursor::CursorKind;
use crate::ui::theme::{Fonts, metrics, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

const ROWS: usize = 200;
const COLS: usize = 26;
const MAX_CELL_CHARS: usize = 512;
const MAX_FILE_BYTES: usize = 512 * 1024;
const HOME: &str = "/home/stoat";
const TOOLBAR_H: i32 = 48;
const FORMULA_H: i32 = 32;
const STATUS_H: i32 = 28;
const HEADER_W: i32 = 40;
const COL_HEADER_H: i32 = 24;
const CELL_W: i32 = 92;
const CELL_H: i32 = 24;
const PAD: i32 = metrics::SPACE_2;
const MAX_FORMULA_DEPTH: u8 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CellError {
    Circular,
    DivideByZero,
    Value,
    Reference,
    Syntax,
}

impl CellError {
    fn text(self) -> &'static str {
        match self {
            Self::Circular => "#CIRC!",
            Self::DivideByZero => "#DIV/0!",
            Self::Value => "#VALUE!",
            Self::Reference => "#REF!",
            Self::Syntax => "#ERROR!",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum CellValue {
    Empty,
    Number(f64),
    Text(String),
    Error(CellError),
}

impl CellValue {
    fn number(&self) -> Result<f64, CellError> {
        match self {
            Self::Empty => Ok(0.0),
            Self::Number(value) => Ok(*value),
            Self::Text(_) => Err(CellError::Value),
            Self::Error(error) => Err(*error),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Cell {
    input: String,
}

struct Evaluator<'a> {
    cells: &'a [Cell],
    cache: Vec<Option<CellValue>>,
    visiting: Vec<bool>,
}

impl<'a> Evaluator<'a> {
    fn new(cells: &'a [Cell]) -> Self {
        let len = cells.len();
        Self { cells, cache: vec![None; len], visiting: vec![false; len] }
    }

    fn value(&mut self, index: usize) -> CellValue {
        if let Some(value) = &self.cache[index] {
            return value.clone();
        }
        if self.visiting[index] {
            return CellValue::Error(CellError::Circular);
        }
        let input = self.cells[index].input.clone();
        if input.trim().is_empty() {
            self.cache[index] = Some(CellValue::Empty);
            return CellValue::Empty;
        }
        let value = if let Some(body) = input.strip_prefix('=') {
            self.visiting[index] = true;
            let mut parser = Parser::new(body);
            let result = match parser.expression(self) {
                Ok(value) if parser.finished() => value,
                Ok(_) => CellValue::Error(CellError::Syntax),
                Err(error) => CellValue::Error(error),
            };
            self.visiting[index] = false;
            result
        } else if let Ok(number) = input.trim().parse::<f64>()
            && number.is_finite()
        {
            CellValue::Number(number)
        } else {
            CellValue::Text(input)
        };
        self.cache[index] = Some(value.clone());
        value
    }

    fn cell(&mut self, row: usize, col: usize) -> CellValue {
        self.value(row * COLS + col)
    }
}

#[derive(Clone, Debug)]
enum Argument {
    Value(CellValue),
    Range(usize, usize, usize, usize),
}

struct Parser<'a> {
    text: &'a [u8],
    pos: usize,
    depth: u8,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self { text: text.as_bytes(), pos: 0, depth: 0 }
    }

    fn finished(&mut self) -> bool {
        self.space();
        self.pos == self.text.len()
    }

    fn space(&mut self) {
        while self.pos < self.text.len() && self.text[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.pos).copied()
    }

    fn take(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expression(&mut self, evaluator: &mut Evaluator<'_>) -> Result<CellValue, CellError> {
        let mut value = self.term(evaluator)?;
        loop {
            self.space();
            let op = match self.peek() {
                Some(b'+') => b'+',
                Some(b'-') => b'-',
                _ => break,
            };
            self.pos += 1;
            let right = self.term(evaluator)?;
            let (left, right) = (value.number()?, right.number()?);
            value = CellValue::Number(if op == b'+' { left + right } else { left - right });
        }
        Ok(value)
    }

    fn term(&mut self, evaluator: &mut Evaluator<'_>) -> Result<CellValue, CellError> {
        let mut value = self.factor(evaluator)?;
        loop {
            self.space();
            let op = match self.peek() {
                Some(b'*') => b'*',
                Some(b'/') => b'/',
                _ => break,
            };
            self.pos += 1;
            let right = self.factor(evaluator)?;
            let (left, right) = (value.number()?, right.number()?);
            if op == b'/' && right == 0.0 {
                return Err(CellError::DivideByZero);
            }
            value = CellValue::Number(if op == b'*' { left * right } else { left / right });
        }
        Ok(value)
    }

    fn factor(&mut self, evaluator: &mut Evaluator<'_>) -> Result<CellValue, CellError> {
        self.space();
        if let Some(sign) = self.peek().filter(|c| *c == b'+' || *c == b'-') {
            self.pos += 1;
            self.enter()?;
            let value = self.factor(evaluator);
            self.depth -= 1;
            let value = value?;
            return if sign == b'-' { Ok(CellValue::Number(-value.number()?)) } else { Ok(value) };
        }
        self.primary(evaluator)
    }

    fn primary(&mut self, evaluator: &mut Evaluator<'_>) -> Result<CellValue, CellError> {
        self.space();
        match self.peek() {
            Some(b'(') => {
                self.pos += 1;
                self.enter()?;
                let value = self.expression(evaluator);
                self.depth -= 1;
                let value = value?;
                self.space();
                if !self.take(b')') {
                    return Err(CellError::Syntax);
                }
                Ok(value)
            }
            Some(b'.') | Some(b'0'..=b'9') => self.number(),
            Some(c) if c.is_ascii_alphabetic() => {
                let start = self.pos;
                let mut end = self.pos;
                while end < self.text.len() && self.text[end].is_ascii_alphabetic() {
                    end += 1;
                }
                if self.text.get(end) == Some(&b'(') {
                    let name = String::from_utf8_lossy(&self.text[start..end]).to_ascii_uppercase();
                    self.pos = end + 1;
                    self.enter()?;
                    let result = self.function(&name, evaluator);
                    self.depth -= 1;
                    result
                } else {
                    self.pos = start;
                    let (row, col) = self.cell_reference()?.ok_or(CellError::Syntax)?;
                    Ok(evaluator.cell(row, col))
                }
            }
            _ => Err(CellError::Syntax),
        }
    }

    fn number(&mut self) -> Result<CellValue, CellError> {
        let start = self.pos;
        let mut dot = false;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                self.pos += 1;
            } else if c == b'.' && !dot {
                dot = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        let text = core::str::from_utf8(&self.text[start..self.pos]).map_err(|_| CellError::Syntax)?;
        let value = text.parse::<f64>().map_err(|_| CellError::Syntax)?;
        if !value.is_finite() {
            return Err(CellError::Value);
        }
        Ok(CellValue::Number(value))
    }

    fn cell_reference(&mut self) -> Result<Option<(usize, usize)>, CellError> {
        let start = self.pos;
        let mut column = 0usize;
        let mut letters = 0usize;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphabetic() {
                column = column.saturating_mul(26).saturating_add((c.to_ascii_uppercase() - b'A') as usize + 1);
                letters += 1;
                self.pos += 1;
            } else {
                break;
            }
        }
        if letters == 0 {
            self.pos = start;
            return Ok(None);
        }
        let row_start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == row_start {
            self.pos = start;
            return Ok(None);
        }
        let row = core::str::from_utf8(&self.text[row_start..self.pos])
            .map_err(|_| CellError::Syntax)?
            .parse::<usize>()
            .map_err(|_| CellError::Reference)?;
        if letters != 1 || column == 0 || column > COLS || row == 0 || row > ROWS {
            return Err(CellError::Reference);
        }
        Ok(Some((row - 1, column - 1)))
    }

    fn argument(&mut self, evaluator: &mut Evaluator<'_>) -> Result<Argument, CellError> {
        self.space();
        let save = self.pos;
        if self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            match self.cell_reference() {
                Ok(Some((row, col))) => {
                    self.space();
                    if self.take(b':') {
                        self.space();
                        let (end_row, end_col) = self.cell_reference()?.ok_or(CellError::Syntax)?;
                        return Ok(Argument::Range(row, col, end_row, end_col));
                    }
                    self.pos = save;
                }
                Ok(None) => self.pos = save,
                Err(error) => return Err(error),
            }
        }
        let value = self.expression(evaluator)?;
        Ok(Argument::Value(value))
    }

    fn function(&mut self, name: &str, evaluator: &mut Evaluator<'_>) -> Result<CellValue, CellError> {
        let mut arguments = Vec::new();
        self.space();
        if !self.take(b')') {
            loop {
                if arguments.len() >= 64 {
                    return Err(CellError::Syntax);
                }
                arguments.push(self.argument(evaluator)?);
                self.space();
                if self.take(b')') {
                    break;
                }
                if !self.take(b',') {
                    return Err(CellError::Syntax);
                }
            }
        }
        let mut sum = 0.0;
        let mut count = 0usize;
        let mut lowest = f64::INFINITY;
        let mut highest = f64::NEG_INFINITY;
        let include = |value: CellValue, sum: &mut f64, count: &mut usize, lowest: &mut f64, highest: &mut f64| -> Result<(), CellError> {
            match value {
                CellValue::Number(number) => {
                    *sum += number;
                    *count += 1;
                    *lowest = lowest.min(number);
                    *highest = highest.max(number);
                }
                CellValue::Empty | CellValue::Text(_) => {}
                CellValue::Error(error) => return Err(error),
            }
            Ok(())
        };
        for argument in arguments {
            match argument {
                Argument::Value(value) => include(value, &mut sum, &mut count, &mut lowest, &mut highest)?,
                Argument::Range(row0, col0, row1, col1) => {
                    let (row0, row1) = (min(row0, row1), max(row0, row1));
                    let (col0, col1) = (min(col0, col1), max(col0, col1));
                    for row in row0..=row1 {
                        for col in col0..=col1 {
                            include(evaluator.cell(row, col), &mut sum, &mut count, &mut lowest, &mut highest)?;
                        }
                    }
                }
            }
        }
        match name {
            "SUM" => Ok(CellValue::Number(sum)),
            "AVERAGE" => {
                if count == 0 {
                    Err(CellError::DivideByZero)
                } else {
                    Ok(CellValue::Number(sum / count as f64))
                }
            }
            "MIN" => {
                if count == 0 {
                    Err(CellError::Value)
                } else {
                    Ok(CellValue::Number(lowest))
                }
            }
            "MAX" => {
                if count == 0 {
                    Err(CellError::Value)
                } else {
                    Ok(CellValue::Number(highest))
                }
            }
            _ => Err(CellError::Syntax),
        }
    }

    fn enter(&mut self) -> Result<(), CellError> {
        if self.depth >= MAX_FORMULA_DEPTH {
            return Err(CellError::Syntax);
        }
        self.depth += 1;
        Ok(())
    }
}

fn number_text(value: f64) -> String {
    if !value.is_finite() {
        return String::from("#VALUE!");
    }
    if value == 0.0 {
        return String::from("0");
    }
    if value % 1.0 == 0.0 && value.abs() < 1_000_000_000_000_000.0 {
        return format!("{}", value as i64);
    }
    let mut text = format!("{value:.12}");
    while text.contains('.') && text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Selection {
    anchor: (usize, usize),
    cursor: (usize, usize),
}

impl Selection {
    fn single(row: usize, col: usize) -> Self {
        Self { anchor: (row, col), cursor: (row, col) }
    }

    fn range(self) -> (usize, usize, usize, usize) {
        (
            min(self.anchor.0, self.cursor.0),
            min(self.anchor.1, self.cursor.1),
            max(self.anchor.0, self.cursor.0),
            max(self.anchor.1, self.cursor.1),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Open,
    Save,
    SaveAs,
    InsertRow,
    DeleteRow,
    InsertColumn,
    DeleteColumn,
}

struct Layout {
    open: Rect,
    save: Rect,
    save_as: Rect,
    insert_row: Rect,
    delete_row: Rect,
    insert_column: Rect,
    delete_column: Rect,
    formula: Rect,
    grid: Rect,
    status: Rect,
}

impl Layout {
    fn new(size: Size) -> Self {
        let button = |x: i32, w: i32| Rect::new(x, 10, w, crate::ui::theme::metrics::CONTROL_H);
        Self {
            open: button(PAD, 58),
            save: button(PAD + 66, 58),
            save_as: button(PAD + 132, 72),
            insert_row: button(PAD + 214, 62),
            delete_row: button(PAD + 284, 62),
            insert_column: button(PAD + 354, 62),
            delete_column: button(PAD + 424, 62),
            formula: Rect::new(0, TOOLBAR_H, size.w, FORMULA_H),
            grid: Rect::new(
                HEADER_W,
                TOOLBAR_H + FORMULA_H + COL_HEADER_H,
                (size.w - HEADER_W).max(1),
                (size.h - TOOLBAR_H - FORMULA_H - COL_HEADER_H - STATUS_H).max(1),
            ),
            status: Rect::new(0, size.h - STATUS_H, size.w, STATUS_H),
        }
    }

    fn target_at(&self, point: Point) -> Option<Target> {
        for (rect, target) in [
            (self.open, Target::Open),
            (self.save, Target::Save),
            (self.save_as, Target::SaveAs),
            (self.insert_row, Target::InsertRow),
            (self.delete_row, Target::DeleteRow),
            (self.insert_column, Target::InsertColumn),
            (self.delete_column, Target::DeleteColumn),
        ] {
            if rect.contains(point) {
                return Some(target);
            }
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Info,
    Ok,
    Error,
}

struct Edit {
    row: usize,
    col: usize,
    draft: String,
}

enum Modal {
    Picker { picker: PickerModal, save: bool },
    DiscardOpen { dialog: Dialog, path: String },
}

pub struct Sheet {
    size: Size,
    cells: Vec<Cell>,
    values: Vec<CellValue>,
    path: Option<String>,
    modified: bool,
    selection: Selection,
    scroll_row: usize,
    scroll_col: usize,
    edit: Option<Edit>,
    hover: Option<Target>,
    pressed: Option<Target>,
    dragging_grid: bool,
    modal: Option<Modal>,
    close_dialog: Option<Dialog>,
    status: String,
    tone: Tone,
    notice: Option<(String, String)>,
    last_state: String,
}

struct SheetFs;

impl PickerFs for SheetFs {
    fn list(&self, dir: &str) -> Result<Vec<PickerEntry>, String> {
        crate::fs::with(|vfs| vfs.read_dir(dir))
            .map(|entries| {
                entries.into_iter().map(|entry| PickerEntry { name: entry.name, is_dir: entry.kind == NodeKind::Directory }).collect()
            })
            .map_err(|error| format!("Cannot read {dir}: {error}"))
    }

    fn is_dir(&self, path: &str) -> bool {
        crate::fs::with(|vfs| vfs.is_dir(path))
    }

    fn exists(&self, path: &str) -> bool {
        crate::fs::with(|vfs| vfs.exists(path))
    }
}

impl Sheet {
    pub fn new(argument: Option<&str>) -> Self {
        let mut sheet = Self {
            size: AppKind::Sheet.default_size(),
            cells: vec![Cell::default(); ROWS * COLS],
            values: vec![CellValue::Empty; ROWS * COLS],
            path: None,
            modified: false,
            selection: Selection::single(0, 0),
            scroll_row: 0,
            scroll_col: 0,
            edit: None,
            hover: None,
            pressed: None,
            dragging_grid: false,
            modal: None,
            close_dialog: None,
            status: String::from("New sheet. Type a value or =SUM(A1:A3), then press Enter. Ctrl+S saves a CSV."),
            tone: Tone::Info,
            notice: None,
            last_state: String::new(),
        };
        if let Some(argument) = argument {
            sheet.load(argument);
        } else {
            crate::log::info!("sheet", "new rows={ROWS} cols={COLS}");
            sheet.log_state();
        }
        sheet
    }

    fn layout(&self) -> Layout {
        Layout::new(self.size)
    }

    fn index(row: usize, col: usize) -> usize {
        row * COLS + col
    }

    fn cell_name(row: usize, col: usize) -> String {
        format!("{}{}", Self::column_name(col), row + 1)
    }

    fn column_name(col: usize) -> String {
        String::from((b'A' + col as u8) as char)
    }

    fn set_status(&mut self, tone: Tone, text: impl Into<String>) {
        self.tone = tone;
        self.status = text.into();
    }

    fn used_bounds(&self) -> (usize, usize) {
        let mut rows = 0;
        let mut cols = 0;
        for row in 0..ROWS {
            for col in 0..COLS {
                if !self.cells[Self::index(row, col)].input.is_empty() {
                    rows = rows.max(row + 1);
                    cols = cols.max(col + 1);
                }
            }
        }
        (rows, cols)
    }

    fn value_text(&self, row: usize, col: usize) -> String {
        match &self.values[Self::index(row, col)] {
            CellValue::Empty => String::new(),
            CellValue::Number(number) => number_text(*number),
            CellValue::Text(text) => text.clone(),
            CellValue::Error(error) => String::from(error.text()),
        }
    }

    fn display_text(&self, row: usize, col: usize) -> String {
        if let Some(edit) = &self.edit
            && edit.row == row
            && edit.col == col
        {
            return edit.draft.clone();
        }
        self.value_text(row, col)
    }

    fn selected_input(&self) -> &str {
        let (row, col) = self.selection.cursor;
        &self.cells[Self::index(row, col)].input
    }

    fn recalc(&mut self) {
        let mut evaluator = Evaluator::new(&self.cells);
        let values = (0..self.cells.len()).map(|index| evaluator.value(index)).collect();
        self.values = values;
        for row in 0..ROWS {
            for col in 0..COLS {
                let index = Self::index(row, col);
                if !self.cells[index].input.starts_with('=') {
                    continue;
                }
                match &self.values[index] {
                    CellValue::Number(number) => {
                        crate::log::info!("sheet", "value cell={} result={}", Self::cell_name(row, col), number_text(*number))
                    }
                    CellValue::Error(error) => {
                        crate::log::info!("sheet", "value cell={} error={}", Self::cell_name(row, col), error.text())
                    }
                    CellValue::Text(text) => crate::log::info!("sheet", "value cell={} text={:?}", Self::cell_name(row, col), text),
                    CellValue::Empty => {}
                }
            }
        }
    }

    fn after_change(&mut self) {
        self.modified = true;
        self.recalc();
        self.log_state();
    }

    fn set_input(&mut self, row: usize, col: usize, text: &str) {
        let cleaned: String = text.chars().filter(|character| !character.is_control()).take(MAX_CELL_CHARS).collect();
        let index = Self::index(row, col);
        if self.cells[index].input == cleaned {
            return;
        }
        self.cells[index].input = cleaned;
        self.after_change();
    }

    fn start_edit(&mut self, initial: Option<char>) {
        let (row, col) = self.selection.cursor;
        let mut draft = self.cells[Self::index(row, col)].input.clone();
        if let Some(character) = initial {
            draft.clear();
            if !character.is_control() {
                draft.push(character);
            }
        }
        self.edit = Some(Edit { row, col, draft });
        self.log_state();
    }

    fn commit_edit(&mut self) {
        let Some(edit) = self.edit.take() else { return };
        self.set_input(edit.row, edit.col, &edit.draft);
    }

    fn cancel_edit(&mut self) {
        self.edit = None;
        self.set_status(Tone::Info, "Edit cancelled");
    }

    fn ensure_visible(&mut self) {
        let layout = self.layout();
        let rows_visible = (layout.grid.h / CELL_H).max(1) as usize;
        let cols_visible = (layout.grid.w / CELL_W).max(1) as usize;
        let (row, col) = self.selection.cursor;
        if row < self.scroll_row {
            self.scroll_row = row;
        } else if row >= self.scroll_row + rows_visible {
            self.scroll_row = row + 1 - rows_visible;
        }
        if col < self.scroll_col {
            self.scroll_col = col;
        } else if col >= self.scroll_col + cols_visible {
            self.scroll_col = col + 1 - cols_visible;
        }
        self.scroll_row = self.scroll_row.min(ROWS.saturating_sub(rows_visible));
        self.scroll_col = self.scroll_col.min(COLS.saturating_sub(cols_visible));
    }

    fn select(&mut self, row: usize, col: usize, extend: bool) {
        let row = row.min(ROWS - 1);
        let col = col.min(COLS - 1);
        if !extend {
            self.selection.anchor = (row, col);
        }
        self.selection.cursor = (row, col);
        self.ensure_visible();
        self.log_state();
    }

    fn move_by(&mut self, d_row: i32, d_col: i32, extend: bool) {
        self.commit_edit();
        let (row, col) = self.selection.cursor;
        self.select(
            (row as i32 + d_row).clamp(0, ROWS as i32 - 1) as usize,
            (col as i32 + d_col).clamp(0, COLS as i32 - 1) as usize,
            extend,
        );
    }

    fn clear_selection(&mut self) {
        self.commit_edit();
        let (row0, col0, row1, col1) = self.selection.range();
        for row in row0..=row1 {
            for col in col0..=col1 {
                self.cells[Self::index(row, col)].input.clear();
            }
        }
        self.after_change();
        self.set_status(Tone::Info, "Cleared the selected cells");
    }

    fn insert_row(&mut self) {
        self.commit_edit();
        let at = self.selection.cursor.0;
        let mut next = vec![Cell::default(); ROWS * COLS];
        for row in 0..ROWS {
            let source = match row.cmp(&at) {
                core::cmp::Ordering::Less => Some(row),
                core::cmp::Ordering::Equal => None,
                core::cmp::Ordering::Greater => Some(row - 1),
            };
            if let Some(source) = source {
                for col in 0..COLS {
                    next[Self::index(row, col)] = self.cells[Self::index(source, col)].clone();
                }
            }
        }
        self.cells = next;
        self.after_change();
        self.set_status(Tone::Info, format!("Inserted a row above row {}", at + 1));
        crate::log::info!("sheet", "inserted row at {at}");
    }

    fn delete_row(&mut self) {
        self.commit_edit();
        let at = self.selection.cursor.0;
        let mut next = vec![Cell::default(); ROWS * COLS];
        for row in 0..ROWS {
            let source = if row < at {
                Some(row)
            } else if row + 1 < ROWS {
                Some(row + 1)
            } else {
                None
            };
            if let Some(source) = source {
                for col in 0..COLS {
                    next[Self::index(row, col)] = self.cells[Self::index(source, col)].clone();
                }
            }
        }
        self.cells = next;
        self.select(at.min(ROWS - 1), self.selection.cursor.1, false);
        self.after_change();
        self.set_status(Tone::Info, format!("Deleted row {}", at + 1));
        crate::log::info!("sheet", "deleted row at {at}");
    }

    fn insert_column(&mut self) {
        self.commit_edit();
        let at = self.selection.cursor.1;
        let mut next = vec![Cell::default(); ROWS * COLS];
        for row in 0..ROWS {
            for col in 0..COLS {
                let source = match col.cmp(&at) {
                    core::cmp::Ordering::Less => Some(col),
                    core::cmp::Ordering::Equal => None,
                    core::cmp::Ordering::Greater => Some(col - 1),
                };
                if let Some(source) = source {
                    next[Self::index(row, col)] = self.cells[Self::index(row, source)].clone();
                }
            }
        }
        self.cells = next;
        self.after_change();
        self.set_status(Tone::Info, format!("Inserted a column before {}", Self::cell_name(0, at)));
        crate::log::info!("sheet", "inserted column at {at}");
    }

    fn delete_column(&mut self) {
        self.commit_edit();
        let at = self.selection.cursor.1;
        let mut next = vec![Cell::default(); ROWS * COLS];
        for row in 0..ROWS {
            for col in 0..COLS {
                let source = if col < at {
                    Some(col)
                } else if col + 1 < COLS {
                    Some(col + 1)
                } else {
                    None
                };
                if let Some(source) = source {
                    next[Self::index(row, col)] = self.cells[Self::index(row, source)].clone();
                }
            }
        }
        self.cells = next;
        self.select(self.selection.cursor.0, at.min(COLS - 1), false);
        self.after_change();
        self.set_status(Tone::Info, format!("Deleted column {}", Self::cell_name(0, at)));
        crate::log::info!("sheet", "deleted column at {at}");
    }

    fn keyword(&mut self, event: KeyEvent, ctx: &mut AppCtx) {
        let modifiers = event.modifiers;
        if modifiers.ctrl() {
            match event.key {
                Key::S if modifiers.shift() => {
                    self.commit_edit();
                    self.open_picker(true);
                    return;
                }
                Key::S => {
                    self.commit_edit();
                    self.save();
                    return;
                }
                Key::O => {
                    self.commit_edit();
                    self.open_picker(false);
                    return;
                }
                _ => {}
            }
        }
        if let Some(edit) = self.edit.as_mut() {
            match event.key {
                Key::Escape => {
                    self.cancel_edit();
                    return;
                }
                Key::Enter | Key::KeypadEnter => {
                    self.commit_edit();
                    self.move_by(1, 0, false);
                    return;
                }
                Key::Tab => {
                    self.commit_edit();
                    self.move_by(0, if modifiers.shift() { -1 } else { 1 }, false);
                    return;
                }
                Key::Backspace => {
                    edit.draft.pop();
                    self.log_state();
                    return;
                }
                Key::Delete => {
                    edit.draft.clear();
                    self.log_state();
                    return;
                }
                Key::Left | Key::Right | Key::Home | Key::End => return,
                _ => {}
            }
        }
        match event.key {
            Key::Escape => {
                self.selection.anchor = self.selection.cursor;
                self.set_status(Tone::Info, "Selection collapsed");
            }
            Key::F2 => self.start_edit(None),
            Key::Delete | Key::Backspace => self.clear_selection(),
            Key::Enter | Key::KeypadEnter => self.move_by(1, 0, false),
            Key::Tab => self.move_by(0, if modifiers.shift() { -1 } else { 1 }, false),
            Key::Up => self.move_by(-1, 0, modifiers.shift()),
            Key::Down => self.move_by(1, 0, modifiers.shift()),
            Key::Left => self.move_by(0, -1, modifiers.shift()),
            Key::Right => self.move_by(0, 1, modifiers.shift()),
            Key::Home => self.select(self.selection.cursor.0, 0, modifiers.shift()),
            Key::End => {
                let (_, cols) = self.used_bounds();
                self.select(self.selection.cursor.0, cols.saturating_sub(1), modifiers.shift());
            }
            Key::PageUp => self.move_by(-10, 0, modifiers.shift()),
            Key::PageDown => self.move_by(10, 0, modifiers.shift()),
            _ => {
                if let Some(character) = event.character.filter(|character| !character.is_control()) {
                    if self.edit.is_none() {
                        self.start_edit(Some(character));
                    } else if let Some(edit) = self.edit.as_mut() {
                        edit.draft.push(character);
                    }
                }
            }
        }
        ctx.invalidate();
    }

    fn pointer(&mut self, event: PointerEvent, ctx: &mut AppCtx) {
        let layout = self.layout();
        let point = Point::new(event.x, event.y);
        match event.kind {
            PointerKind::Move => {
                if self.dragging_grid
                    && layout.grid.contains(point)
                    && let Some((row, col)) = self.cell_at(point)
                {
                    self.selection.cursor = (row, col);
                    self.ensure_visible();
                    self.log_state();
                    ctx.invalidate();
                } else {
                    self.hover = layout.target_at(point);
                }
            }
            PointerKind::ButtonDown(Button::Left) => {
                if let Some(target) = layout.target_at(point) {
                    self.pressed = Some(target);
                } else if layout.grid.contains(point)
                    && let Some((row, col)) = self.cell_at(point)
                {
                    self.commit_edit();
                    self.selection.anchor = (row, col);
                    self.selection.cursor = (row, col);
                    self.dragging_grid = true;
                    self.ensure_visible();
                    self.log_state();
                    ctx.invalidate();
                }
            }
            PointerKind::ButtonUp(Button::Left) => {
                self.dragging_grid = false;
                if let Some(target) = self.pressed.take()
                    && layout.target_at(point) == Some(target)
                {
                    self.activate(target, ctx);
                }
            }
            PointerKind::Scroll(notches) => {
                if layout.grid.contains(point) {
                    let rows_visible = (layout.grid.h / CELL_H).max(1) as usize;
                    let cols_visible = (layout.grid.w / CELL_W).max(1) as usize;
                    self.scroll_row = (self.scroll_row as i32 - notches * 3).clamp(0, (ROWS - rows_visible) as i32) as usize;
                    self.scroll_col = (self.scroll_col as i32 - notches * 2).clamp(0, (COLS - cols_visible) as i32) as usize;
                    ctx.invalidate();
                }
            }
            _ => {}
        }
    }

    fn cell_at(&self, point: Point) -> Option<(usize, usize)> {
        let layout = self.layout();
        if !layout.grid.contains(point) {
            return None;
        }
        let col = (point.x - layout.grid.x) / CELL_W;
        let row = (point.y - layout.grid.y) / CELL_H;
        let row = self.scroll_row + row.max(0) as usize;
        let col = self.scroll_col + col.max(0) as usize;
        (row < ROWS && col < COLS).then_some((row, col))
    }

    fn activate(&mut self, target: Target, ctx: &mut AppCtx) {
        match target {
            Target::Open => self.open_picker(false),
            Target::Save => self.save(),
            Target::SaveAs => self.open_picker(true),
            Target::InsertRow => self.insert_row(),
            Target::DeleteRow => self.delete_row(),
            Target::InsertColumn => self.insert_column(),
            Target::DeleteColumn => self.delete_column(),
        }
        ctx.invalidate();
    }

    /* ------------------------------------------------------------ file I/O */

    fn save(&mut self) {
        if self.path.is_none() {
            self.open_picker(true);
            return;
        }
        let Some(path) = self.path.clone() else { return };
        self.write_to(&path);
    }

    fn write_to(&mut self, path: &str) {
        let bytes = self.to_csv();
        if bytes.len() > MAX_FILE_BYTES {
            self.fail_save(path, "the sheet is larger than the 512 KiB CSV limit");
            return;
        }
        match crate::fs::with(|vfs| vfs.write_file(path, bytes.as_bytes())) {
            Ok(()) => {
                self.path = Some(path.to_string());
                self.modified = false;
                self.set_status(Tone::Ok, format!("Saved {path}"));
                crate::log::info!("sheet", "saved path={} bytes={}", path, bytes.len());
            }
            Err(error) => self.fail_save(path, &format!("{error}")),
        }
    }

    fn fail_save(&mut self, path: &str, reason: &str) {
        let message = format!("{path}: {reason}");
        crate::log::info!("sheet", "save error path={} reason={}", path, reason);
        self.notice = Some((String::from("StoatSheet couldn't save"), message.clone()));
        self.set_status(Tone::Error, format!("Couldn't save {message}"));
    }

    fn open_picker(&mut self, save: bool) {
        let start = self
            .path
            .as_deref()
            .and_then(|path| path::split_parent(path).map(|(dir, _)| String::from(dir)))
            .unwrap_or_else(|| String::from(HOME));
        let mode = if save { PickerMode::SaveFile } else { PickerMode::OpenFile };
        let mut picker = PickerModal::new(&SheetFs, mode, &start, &["csv"], if save { "Save sheet as CSV" } else { "Open a CSV sheet" });
        if save {
            if let Some((_, name)) = self.path.as_deref().and_then(path::split_parent) {
                picker.picker.name.set_text(name);
            } else {
                picker.picker.name.set_text("sheet.csv");
            }
        }
        crate::log::info!("sheet", "picker opened save={} dir={}", save, start);
        self.modal = Some(Modal::Picker { picker, save });
    }

    fn picker_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        let Some(Modal::Picker { mut picker, save }) = self.modal.take() else { return };
        let screen = Rect::new(0, 0, self.size.w, self.size.h);
        let outcome = match *event {
            AppEvent::Key(event) => picker.on_key(&SheetFs, event),
            AppEvent::Pointer(event) => picker.on_pointer(&SheetFs, screen, event, ctx.now_ms),
            _ => PickerEvent::None,
        };
        match outcome {
            PickerEvent::Cancelled => {
                crate::log::info!("sheet", "picker cancelled: nothing was written");
                self.set_status(Tone::Info, "Cancelled: the existing file was not changed");
            }
            PickerEvent::Chosen(full) => {
                crate::log::info!("sheet", "picker chose path={} save={}", full, save);
                if save {
                    self.write_to(&full);
                } else if self.modified {
                    let message = format!("Opening {full} replaces the sheet you are editing.");
                    self.modal = Some(Modal::DiscardOpen {
                        dialog: Dialog::confirm("Discard unsaved changes?", &message, "Discard and open", "Keep editing"),
                        path: full,
                    });
                } else {
                    self.load(&full);
                }
            }
            PickerEvent::Changed | PickerEvent::None => self.modal = Some(Modal::Picker { picker, save }),
        }
        ctx.invalidate();
    }

    fn discard_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        let Some(Modal::DiscardOpen { mut dialog, path }) = self.modal.take() else { return };
        let screen = Rect::new(0, 0, self.size.w, self.size.h);
        let outcome = match *event {
            AppEvent::Key(event) => dialog.on_key(event),
            AppEvent::Pointer(event) => dialog.on_pointer(screen, event),
            _ => DialogEvent::None,
        };
        match outcome {
            DialogEvent::Chosen(1) => self.load(&path),
            DialogEvent::Chosen(_) => {
                crate::log::info!("sheet", "discard dialog: kept editing");
                self.set_status(Tone::Info, "Kept your current sheet");
            }
            DialogEvent::Changed | DialogEvent::None => {
                self.modal = Some(Modal::DiscardOpen { dialog, path });
            }
        }
        ctx.invalidate();
    }

    fn load(&mut self, target: &str) {
        let full = match path::normalize(HOME, target) {
            Ok(full) => full,
            Err(_) => {
                self.fail_open(target, "that isn't a valid path");
                return;
            }
        };
        let result = crate::fs::with(|vfs| {
            let metadata = vfs.metadata(&full)?;
            if metadata.kind != NodeKind::File {
                return Err(stoat_vfs::VfsError::IsADirectory);
            }
            if metadata.size as usize > MAX_FILE_BYTES {
                return Err(stoat_vfs::VfsError::NoSpace);
            }
            vfs.read_file(&full)
        });
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) => return self.fail_open(&full, &format!("{error}")),
        };
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => return self.fail_open(&full, "the file is not UTF-8 text"),
        };
        let rows = match parse_csv(&text) {
            Ok(rows) => rows,
            Err(reason) => return self.fail_open(&full, &reason),
        };
        self.cells = vec![Cell::default(); ROWS * COLS];
        for (row, fields) in rows.iter().take(ROWS).enumerate() {
            for (col, field) in fields.iter().take(COLS).enumerate() {
                self.cells[Self::index(row, col)].input =
                    field.chars().filter(|character| !character.is_control()).take(MAX_CELL_CHARS).collect();
            }
        }
        self.path = Some(full.clone());
        self.modified = false;
        self.selection = Selection::single(0, 0);
        self.scroll_row = 0;
        self.scroll_col = 0;
        self.recalc();
        let (used_rows, used_cols) = self.used_bounds();
        crate::log::info!("sheet", "opened path={} bytes={} used={}x{}", full, text.len(), used_rows, used_cols);
        let name = full.rsplit('/').next().unwrap_or(&full);
        self.set_status(Tone::Ok, format!("Opened {name}"));
        self.log_state();
        let mut logged = 0usize;
        for row in 0..used_rows.min(ROWS) {
            for col in 0..used_cols.min(COLS) {
                let value = self.value_text(row, col);
                if value.is_empty() {
                    continue;
                }
                crate::log::info!("sheet", "loaded cell={} value={:?}", Self::cell_name(row, col), value);
                logged += 1;
                if logged >= 40 {
                    break;
                }
            }
            if logged >= 40 {
                break;
            }
        }
    }

    fn fail_open(&mut self, target: &str, reason: &str) {
        crate::log::info!("sheet", "error path={} reason={}", target, reason);
        self.set_status(Tone::Error, format!("Couldn't open {target}: {reason}"));
    }

    fn to_csv(&self) -> String {
        let (rows, cols) = self.used_bounds();
        let mut output = String::new();
        for row in 0..rows {
            let mut end = cols;
            while end > 0 && self.cells[Self::index(row, end - 1)].input.is_empty() {
                end -= 1;
            }
            for col in 0..end {
                if col > 0 {
                    output.push(',');
                }
                let input = &self.cells[Self::index(row, col)].input;
                let value = if input.starts_with('=') { self.value_text(row, col) } else { input.clone() };
                output.push_str(&csv_field(&value));
            }
            output.push('\n');
        }
        output
    }

    /* -------------------------------------------------------------- logging */

    fn log_state(&mut self) {
        let layout = self.layout();
        let (row, col) = self.selection.cursor;
        let (used_rows, used_cols) = self.used_bounds();
        let line = format!(
            "state path={} cell={} used={}x{} scroll={},{} grid={},{},{},{} cell={},{}",
            self.path.as_deref().unwrap_or("<untitled>"),
            Self::cell_name(row, col),
            used_rows,
            used_cols,
            self.scroll_row,
            self.scroll_col,
            layout.grid.x,
            layout.grid.y,
            layout.grid.w,
            layout.grid.h,
            CELL_W,
            CELL_H
        );
        if line != self.last_state {
            crate::log::info!("sheet", "{line}");
            self.last_state = line;
        }
    }

    fn close_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) -> bool {
        let Some(mut dialog) = self.close_dialog.take() else { return false };
        let screen = Rect::new(0, 0, self.size.w, self.size.h);
        let outcome = match *event {
            AppEvent::Key(event) => dialog.on_key(event),
            AppEvent::Pointer(event) => dialog.on_pointer(screen, event),
            _ => DialogEvent::None,
        };
        match outcome {
            DialogEvent::Chosen(1) => {
                ctx.request(super::Request::CloseWindow);
                true
            }
            DialogEvent::Chosen(_) => {
                self.set_status(Tone::Info, "Kept your sheet open");
                true
            }
            DialogEvent::Changed | DialogEvent::None => {
                self.close_dialog = Some(dialog);
                true
            }
        }
    }
}

impl App for Sheet {
    fn kind(&self) -> AppKind {
        AppKind::Sheet
    }

    fn title(&self) -> String {
        let name = self.path.as_deref().and_then(|path| path.rsplit('/').next()).unwrap_or("Untitled");
        format!("{name}{} — StoatSheet", if self.modified { " *" } else { "" })
    }

    fn take_notice(&mut self) -> Option<(String, String)> {
        self.notice.take()
    }

    fn request_close(&mut self, _now_ms: u64) -> bool {
        if self.modified {
            self.close_dialog = Some(Dialog::confirm(
                "Close without saving?",
                "This sheet has changes that haven't been saved.",
                "Discard and close",
                "Keep editing",
            ));
            self.set_status(Tone::Error, "Unsaved changes: save, discard or cancel");
            false
        } else {
            true
        }
    }

    fn cursor_at(&self, point: Point) -> CursorKind {
        if self.modal.is_some() || self.close_dialog.is_some() {
            return CursorKind::Arrow;
        }
        if self.layout().grid.contains(point) { CursorKind::IBeam } else { CursorKind::Arrow }
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        if self.close_dialog.is_some() {
            if self.close_event(event, ctx) {
                ctx.invalidate();
            }
            return;
        }
        if self.modal.is_some() {
            match self.modal {
                Some(Modal::Picker { .. }) => self.picker_event(event, ctx),
                Some(Modal::DiscardOpen { .. }) => self.discard_event(event, ctx),
                None => {}
            }
            return;
        }
        match *event {
            AppEvent::Key(event) => self.keyword(event, ctx),
            AppEvent::Pointer(event) => self.pointer(event, ctx),
            AppEvent::PointerLeft => self.hover = None,
            AppEvent::Resized(size) => {
                self.size = size;
                self.ensure_visible();
                self.log_state();
                ctx.invalidate();
            }
            _ => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        let layout = self.layout();
        self.log_state();
        canvas.clear(palette::surface());
        canvas.fill_rect(Rect::new(0, 0, self.size.w, TOOLBAR_H), palette::surface_raised());
        canvas.hline(0, TOOLBAR_H - 1, self.size.w, palette::border());

        let state = |target: Target| Interaction::new(self.hover == Some(target), self.pressed == Some(target));
        widgets::button(canvas, layout.open, "Open", ButtonKind::Normal, state(Target::Open), ctx.theme);
        widgets::button(canvas, layout.save, "Save", ButtonKind::Primary, state(Target::Save), ctx.theme);
        widgets::button(canvas, layout.save_as, "Save As", ButtonKind::Normal, state(Target::SaveAs), ctx.theme);
        widgets::button(canvas, layout.insert_row, "+ Row", ButtonKind::Normal, state(Target::InsertRow), ctx.theme);
        widgets::button(canvas, layout.delete_row, "- Row", ButtonKind::Normal, state(Target::DeleteRow), ctx.theme);
        widgets::button(canvas, layout.insert_column, "+ Col", ButtonKind::Normal, state(Target::InsertColumn), ctx.theme);
        widgets::button(canvas, layout.delete_column, "- Col", ButtonKind::Normal, state(Target::DeleteColumn), ctx.theme);

        canvas.fill_rect(layout.formula, palette::surface_raised());
        canvas.hline(0, layout.formula.bottom() - 1, self.size.w, palette::border());
        let (row, col) = self.selection.cursor;
        canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(PAD + 2, layout.formula.y + 8), &Self::cell_name(row, col), ctx.theme.accent);
        let input = self.edit.as_ref().map(|edit| edit.draft.as_str()).unwrap_or_else(|| self.selected_input());
        canvas.clipped(Rect::new(PAD + 62, layout.formula.y + 1, self.size.w - PAD - 64, FORMULA_H - 2)).draw_text(
            Fonts::MONO_SMALL,
            Point::new(PAD + 62, layout.formula.y + 10),
            input,
            palette::text(),
        );

        // Column headers.
        canvas.fill_rect(Rect::new(0, layout.grid.y - COL_HEADER_H, self.size.w, COL_HEADER_H), palette::surface_raised());
        canvas.fill_rect(Rect::new(0, layout.grid.y - COL_HEADER_H, HEADER_W, layout.grid.h), palette::surface_raised());
        canvas.draw_text_in(
            Fonts::SMALL,
            Rect::new(0, layout.grid.y - COL_HEADER_H, HEADER_W, COL_HEADER_H),
            Align::Center,
            "#",
            palette::text_dim(),
        );
        let rows_visible = (layout.grid.h / CELL_H).max(1) as usize;
        let cols_visible = (layout.grid.w / CELL_W).max(1) as usize;
        for visible_col in 0..=cols_visible {
            let col_index = self.scroll_col + visible_col;
            if col_index >= COLS {
                break;
            }
            let x = layout.grid.x + visible_col as i32 * CELL_W;
            if visible_col < cols_visible {
                canvas.draw_text_in(
                    Fonts::SMALL,
                    Rect::new(x, layout.grid.y - COL_HEADER_H, CELL_W, COL_HEADER_H),
                    Align::Center,
                    &Self::column_name(col_index),
                    palette::text_dim(),
                );
            }
            canvas.vline(x, layout.grid.y - COL_HEADER_H, layout.grid.h + COL_HEADER_H, palette::border());
        }
        for visible_row in 0..=rows_visible {
            let row_index = self.scroll_row + visible_row;
            if row_index >= ROWS {
                break;
            }
            let y = layout.grid.y + visible_row as i32 * CELL_H;
            canvas.draw_text_in(
                Fonts::SMALL,
                Rect::new(0, y, HEADER_W, CELL_H),
                Align::Center,
                &format!("{}", row_index + 1),
                palette::text_dim(),
            );
            canvas.hline(0, y, layout.grid.x, palette::border());
            canvas.hline(layout.grid.x, y, layout.grid.w, palette::border());
        }

        let (row0, col0, row1, col1) = self.selection.range();
        for visible_row in 0..rows_visible {
            let row_index = self.scroll_row + visible_row;
            if row_index >= ROWS {
                break;
            }
            for visible_col in 0..cols_visible {
                let col_index = self.scroll_col + visible_col;
                if col_index >= COLS {
                    break;
                }
                let rect =
                    Rect::new(layout.grid.x + visible_col as i32 * CELL_W, layout.grid.y + visible_row as i32 * CELL_H, CELL_W, CELL_H);
                let selected = row_index >= row0 && row_index <= row1 && col_index >= col0 && col_index <= col1;
                if selected {
                    canvas
                        .fill_rect(rect.inset(1), ctx.theme.accent.with_alpha(if row_index == row && col_index == col { 76 } else { 34 }));
                }
                if row_index == row && col_index == col {
                    canvas.stroke_rect(rect, 2, ctx.theme.accent);
                }
                let text = self.display_text(row_index, col_index);
                if !text.is_empty() {
                    let color = match self.values[Self::index(row_index, col_index)] {
                        CellValue::Error(_) => palette::danger(),
                        _ => palette::text(),
                    };
                    let mut cell = canvas.clipped(rect.inset(1));
                    cell.draw_text_in(Fonts::BODY, Rect::new(rect.x + 6, rect.y + 4, rect.w - 10, CELL_H - 6), Align::Left, &text, color);
                }
            }
        }

        canvas.fill_rect(layout.status, palette::surface_raised());
        canvas.hline(0, layout.status.y, self.size.w, palette::border());
        let name = self.path.as_deref().unwrap_or("Unsaved sheet");
        let position = format!(
            "{} · row {} col {} · {}×{} used",
            name,
            row + 1,
            Self::cell_name(row, col),
            self.used_bounds().0,
            self.used_bounds().1
        );
        let position_w = (self.size.w * 45 / 100).max(160);
        let left_w = (self.size.w - 2 * PAD - position_w - 16).max(80);
        let message = if self.status.is_empty() { "Ready" } else { self.status.as_str() };
        let ink = if self.tone == Tone::Error {
            palette::danger()
        } else if self.tone == Tone::Ok {
            palette::success()
        } else {
            palette::text_dim()
        };
        canvas.draw_text_in(
            Fonts::SMALL,
            Rect::new(PAD, layout.status.y + 5, left_w, 18),
            Align::Left,
            &Fonts::SMALL.ellipsize(message, left_w),
            ink,
        );
        canvas.draw_text_in(
            Fonts::SMALL,
            Rect::new(PAD + left_w + 16, layout.status.y + 5, position_w, 18),
            Align::Right,
            &Fonts::SMALL.ellipsize(&position, position_w),
            palette::text_dim(),
        );

        let screen = Rect::new(0, 0, self.size.w, self.size.h);
        match self.modal.as_mut() {
            Some(Modal::Picker { picker, .. }) => picker.paint(canvas, screen, ctx.theme),
            Some(Modal::DiscardOpen { dialog, .. }) => dialog.paint(canvas, screen, ctx.theme),
            None => {}
        }
        if let Some(dialog) = &self.close_dialog {
            dialog.paint(canvas, screen, ctx.theme);
        }
    }
}

fn csv_field(value: &str) -> String {
    let quote = value.contains(',')
        || value.contains('"')
        || value.contains('\n')
        || value.contains('\r')
        || value.starts_with(' ')
        || value.ends_with(' ');
    if !quote {
        return value.to_string();
    }
    let mut out = String::from("\"");
    for character in value.chars() {
        if character == '"' {
            out.push('"');
        }
        out.push(character);
    }
    out.push('"');
    out
}

/// Parses RFC-4188-style comma-separated text within the grid and file bounds.
/// Quotes, doubled quotes, embedded commas and newlines are accepted; an
/// unclosed quote is rejected rather than guessed at.
fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.len() > MAX_FILE_BYTES {
        return Err(String::from("the file is larger than the 512 KiB CSV limit"));
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut quote_closed = false;
    let mut chars = text.chars().peekable();
    let finish_field = |row: &mut Vec<String>, field: &mut String| -> Result<(), String> {
        if row.len() >= COLS {
            return Err(String::from("the CSV has more than 26 columns"));
        }
        row.push(core::mem::take(field));
        Ok(())
    };
    while let Some(character) = chars.next() {
        if quoted {
            if character == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                    quote_closed = true;
                }
            } else {
                field.push(character);
            }
        } else if quote_closed {
            match character {
                ',' => {
                    finish_field(&mut row, &mut field)?;
                    quote_closed = false;
                }
                '\n' => {
                    finish_field(&mut row, &mut field)?;
                    rows.push(core::mem::take(&mut row));
                    quote_closed = false;
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    finish_field(&mut row, &mut field)?;
                    rows.push(core::mem::take(&mut row));
                    quote_closed = false;
                }
                ' ' | '\t' => {}
                _ => return Err(String::from("a quoted CSV field has trailing characters")),
            }
        } else {
            match character {
                ',' => finish_field(&mut row, &mut field)?,
                '\n' => {
                    finish_field(&mut row, &mut field)?;
                    rows.push(core::mem::take(&mut row));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    finish_field(&mut row, &mut field)?;
                    rows.push(core::mem::take(&mut row));
                }
                '"' if field.is_empty() => quoted = true,
                '"' => return Err(String::from("a quote appears inside an unquoted CSV field")),
                c => field.push(c),
            }
        }
    }
    if quoted {
        return Err(String::from("a quoted CSV field is not closed"));
    }
    if quote_closed || !field.is_empty() || !row.is_empty() {
        finish_field(&mut row, &mut field)?;
        rows.push(row);
    }
    if rows.len() > ROWS {
        return Err(String::from("the CSV has more than 200 rows"));
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank_sheet() -> Sheet {
        Sheet::new(None)
    }

    fn input(sheet: &mut Sheet, cell: &str, text: &str) {
        let bytes = cell.as_bytes();
        let col = (bytes[0].to_ascii_uppercase() - b'A') as usize;
        let row = core::str::from_utf8(&bytes[1..]).unwrap().parse::<usize>().unwrap() - 1;
        sheet.set_input(row, col, text);
    }

    #[test]
    fn arithmetic_parentheses_and_cell_references_are_real() {
        let mut sheet = blank_sheet();
        input(&mut sheet, "A1", "2");
        input(&mut sheet, "B1", "3");
        input(&mut sheet, "C1", "=(A1+B1)*2-1");
        input(&mut sheet, "D1", "=C1/3+A1");
        assert_eq!(sheet.value_text(0, 2), "9");
        assert_eq!(sheet.value_text(0, 3), "5");
        input(&mut sheet, "A1", "4");
        assert_eq!(sheet.value_text(0, 2), "13");
        assert_eq!(sheet.value_text(0, 3), "8.333333333333");
    }

    #[test]
    fn aggregate_functions_cover_ranges_and_ignore_text() {
        let mut sheet = blank_sheet();
        for (cell, value) in [("A1", "2"), ("A2", "4"), ("A3", "hello"), ("A4", "6")] {
            input(&mut sheet, cell, value);
        }
        input(&mut sheet, "B1", "=SUM(A1:A4)");
        input(&mut sheet, "B2", "=AVERAGE(A1:A4)");
        input(&mut sheet, "B3", "=MIN(A1:A4)");
        input(&mut sheet, "B4", "=MAX(A1:A4)");
        assert_eq!(sheet.value_text(0, 1), "12");
        assert_eq!(sheet.value_text(1, 1), "4");
        assert_eq!(sheet.value_text(2, 1), "2");
        assert_eq!(sheet.value_text(3, 1), "6");
    }

    #[test]
    fn visible_errors_replace_failed_formulas() {
        let mut sheet = blank_sheet();
        input(&mut sheet, "A1", "text");
        input(&mut sheet, "A2", "=1/0");
        input(&mut sheet, "A3", "=A201");
        input(&mut sheet, "A4", "=A1+1");
        input(&mut sheet, "A5", "=A6");
        input(&mut sheet, "A6", "=A5");
        input(&mut sheet, "A7", "=1+");
        assert_eq!(sheet.value_text(1, 0), "#DIV/0!");
        assert_eq!(sheet.value_text(2, 0), "#REF!");
        assert_eq!(sheet.value_text(3, 0), "#VALUE!");
        assert_eq!(sheet.value_text(4, 0), "#CIRC!");
        assert_eq!(sheet.value_text(5, 0), "#CIRC!");
        assert_eq!(sheet.value_text(6, 0), "#ERROR!");
    }

    #[test]
    fn csv_round_trip_quotes_commas_and_newlines() {
        let mut sheet = blank_sheet();
        input(&mut sheet, "A1", "Name");
        input(&mut sheet, "B1", "Value");
        input(&mut sheet, "A2", "Smith, Ada");
        input(&mut sheet, "B2", "=1+2");
        input(&mut sheet, "A3", "a \"quote\"");
        let text = sheet.to_csv();
        assert!(text.contains("\"Smith, Ada\",3\n"));
        assert!(text.contains("\"a \"\"quote\"\"\""));
        let parsed = parse_csv(&text).unwrap();
        assert_eq!(parsed[0], ["Name", "Value"]);
        assert_eq!(parsed[1], ["Smith, Ada", "3"]);
        assert_eq!(parsed[2], ["a \"quote\""]);
        let mut reopened = blank_sheet();
        for (row, fields) in parsed.iter().enumerate() {
            for (col, field) in fields.iter().enumerate() {
                reopened.set_input(row, col, field);
            }
        }
        assert_eq!(reopened.value_text(1, 1), "3");
    }

    #[test]
    fn malformed_csv_is_rejected_without_guessing() {
        assert!(parse_csv("\"unclosed").is_err());
        assert!(parse_csv("a,b\nc").is_ok());
        assert!(parse_csv("a\"b").is_err());
    }

    #[test]
    fn row_and_column_edits_change_the_grid() {
        let mut sheet = blank_sheet();
        input(&mut sheet, "A1", "one");
        input(&mut sheet, "B2", "two");
        sheet.select(0, 0, false);
        sheet.insert_row();
        assert_eq!(sheet.value_text(1, 0), "one");
        assert_eq!(sheet.value_text(2, 1), "two");
        sheet.select(1, 0, false);
        sheet.delete_row();
        assert_eq!(sheet.value_text(1, 1), "two");
        sheet.select(0, 0, false);
        sheet.insert_column();
        assert_eq!(sheet.value_text(1, 2), "two");
        sheet.select(0, 1, false);
        sheet.delete_column();
        assert_eq!(sheet.value_text(1, 1), "two");
    }

    #[test]
    fn edits_recalculate_dependants_immediately() {
        let mut sheet = blank_sheet();
        input(&mut sheet, "A1", "2");
        input(&mut sheet, "A2", "3");
        input(&mut sheet, "B1", "=SUM(A1:A2)");
        assert_eq!(sheet.value_text(0, 1), "5");
        input(&mut sheet, "A2", "8");
        assert_eq!(sheet.value_text(0, 1), "10");
    }
}
