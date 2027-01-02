//! Free text notes on schematic sheets and their shared revision-checked commands.
//!
//! A note carries no electrical meaning: it joins no net, takes no wire and is skipped by
//! connectivity, checks and netlists. Its lettering uses the library text geometry, so the
//! canvas, extents and PDF export agree with the text drawn inside symbols.
//!
//! A note may hold several lines separated by `\n`. It stays one object: it moves, turns,
//! selects and edits as a whole, and each line is drawn as its own run of library lettering,
//! [`line_pitch_nm`] apart (see [`Text::lines`]).
use crate::bulk::Row;
use crate::library_graphics::{Fill, Geometry, Graphic};
use crate::schematic::{Point, TextAlign};
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Place a free text note on a sheet.
pub const ADD: &str = "schematic.place_text";
/// Change a note's text, appearance, orientation or position.
pub const SET: &str = "schematic.set_text";
/// Change text, appearance, orientation or position of several notes in one undo step.
pub const SET_TEXTS: &str = "schematic.set_texts";
/// Remove a note.
pub const DELETE: &str = "schematic.delete_text";
/// Per-sheet limit independent of component, wire and label counts.
pub const MAX_TEXTS: usize = 256;
/// Height of a new note: the default height of schematic field and net-name text.
pub const DEFAULT_HEIGHT_NM: i64 = 1_270_000;
/// Longest line of a note, in characters; the library text limit.
pub const MAX_LINE_CHARS: usize = 128;
/// Most lines in one note, blank lines included.
pub const MAX_LINES: usize = 64;
/// Longest note in characters, line breaks included: room for a block of engineering notes
/// while keeping one record, its layout and its PDF text small.
pub const MAX_CHARS: usize = 2048;
/// Smallest and largest letter height; the library text limits.
pub const HEIGHT_RANGE_NM: std::ops::RangeInclusive<i64> = 100_000..=10_000_000;

/// Distance between the centres of a note's lines: 1.61 letter heights, rounded to the
/// nanometre. This is the stroke-font line pitch the KiCad importer measured, so an imported
/// multi-line text keeps its layout as one note.
pub fn line_pitch_nm(height_nm: i64) -> i64 {
    height_nm.saturating_mul(161).saturating_add(50) / 100
}

/// Discoverable through the ordinary engine catalog by GUI and MCP clients.
pub(crate) const COMMAND: Command = Command {
    id: SET_TEXTS,
    title: "Edit Multiple Texts",
    summary: "Edit text, height, quarter-turn orientation, alignment and position on several named text notes in one undo step. Each row addresses one note; omitted members keep their current values. Text is normalized as Place Text does. The whole edit is validated first; one refused row changes nothing. Undoable.",
    params: &[
        Param {
            required: true,
            name: "edits",
            summary: "One row per text note ID: optional text, height_nm, rotation, align, x_nm and y_nm. Omitted members keep their current values",
            kind: ParamKind::SheetTextEdits,
        },
        crate::EXPECTED_REVISION,
    ],
};

/// One text note's requested changes. Omitted members keep their current state.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextEdit {
    id: String,
    text: Option<String>,
    x_nm: Option<i64>,
    y_nm: Option<i64>,
    rotation: Option<u16>,
    height_nm: Option<i64>,
    align: Option<TextAlign>,
}

/// Publish the row shape for the command catalog and generated contracts.
pub(crate) fn edits_schema() -> Value {
    bulk::edits_schema(
        MAX_TEXTS,
        ("id", ParamKind::SheetTextId.schema()),
        &[
            ("text", ParamKind::Text.schema()),
            ("x_nm", ParamKind::Coordinate.schema()),
            ("y_nm", ParamKind::Coordinate.schema()),
            ("rotation", ParamKind::Rotation.schema()),
            ("height_nm", ParamKind::TextHeight.schema()),
            ("align", ParamKind::TextAlign.schema()),
        ],
    )
}

impl bulk::Row for TextEdit {
    type Id = u64;

    fn identity(&self) -> Option<Self::Id> {
        schematic::wiring::parse_id(&self.id, "text-")
    }

    fn label(&self) -> &str {
        &self.id
    }
}

/// Parse the bounded row list. Explicit nulls are refused where the schema has no null, and an
/// ID must use the canonical `text-N` form.
fn parse_edits(value: &Value) -> Result<Vec<TextEdit>, &'static str> {
    let edits = bulk::parse_edits::<TextEdit>(value, MAX_TEXTS, &[], "rows take id, text, x_nm, y_nm, rotation, height_nm and align")?;
    for edit in &edits {
        if schematic::wiring::parse_id(&edit.id, "text-").is_none() {
            return Err("rows name a text note as text-N");
        }
        if edit.rotation.is_some_and(|degrees| !matches!(degrees, 0 | 90 | 180 | 270)) {
            return Err("rotation must be 0, 90, 180 or 270 degrees");
        }
        if edit.height_nm.is_some_and(|nm| !HEIGHT_RANGE_NM.contains(&nm)) {
            return Err("text height must be from 100000 to 10000000 nanometres");
        }
        if edit.x_nm.is_some_and(|nm| nm.unsigned_abs() > schematic::MAX_CENTER_NM as u64)
            || edit.y_nm.is_some_and(|nm| nm.unsigned_abs() > schematic::MAX_CENTER_NM as u64)
        {
            return Err("coordinates must be within the schematic bounds");
        }
    }
    Ok(edits)
}

/// Check the row list for catalog validation.
pub(crate) fn validate_edits(value: &Value) -> Result<(), &'static str> {
    parse_edits(value).map(|_| ())
}

/// The text a command stores: `\r\n` line breaks become `\n`, and blank lines (empty or only
/// spaces) before the first and after the last line with text are dropped, so a trailing
/// line break typed or pasted by the user adds nothing. A line holding a tab or another
/// control character is never blank, so it is kept and [`Text::validate`] refuses it instead
/// of the character being dropped silently. Other text is kept as written; what remains is
/// checked by [`Text::validate`].
pub fn normalize(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let blank = |line: &&str| line.chars().all(|c| c.is_whitespace() && !c.is_control());
    let first = lines.iter().position(|line| !blank(line));
    let last = lines.iter().rposition(|line| !blank(line));
    match (first, last) {
        (Some(first), Some(last)) => lines[first..=last].join("\n"),
        _ => lines.join("\n"),
    }
}

/// Check note text: some text, at most [`MAX_CHARS`] characters in at most [`MAX_LINES`]
/// lines of at most [`MAX_LINE_CHARS`] each, no control character except the `\n` line
/// break, and no blank first or last line (see [`normalize`]).
pub(crate) fn check_text(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err(format!("Enter 1–{MAX_CHARS} characters of text."));
    }
    if text.chars().any(|c| c.is_control() && c != '\n') {
        return Err("Text can hold line breaks but no other control characters.".into());
    }
    if text.chars().count() > MAX_CHARS {
        return Err(format!("A text note holds at most {MAX_CHARS} characters."));
    }
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.len() > MAX_LINES {
        return Err(format!("A text note holds at most {MAX_LINES} lines."));
    }
    if lines.iter().any(|line| line.chars().count() > MAX_LINE_CHARS) {
        return Err(format!("Each line of a text note holds at most {MAX_LINE_CHARS} characters."));
    }
    if lines.first().is_some_and(|line| line.trim().is_empty()) || lines.last().is_some_and(|line| line.trim().is_empty()) {
        return Err("A text note can't start or end with a blank line.".into());
    }
    Ok(())
}

/// Free text anchored on a sheet: one or more lines that move, turn and edit as one note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Text {
    pub id: u64,
    pub text: String,
    pub at: Point,
    /// Counterclockwise quarter turn on the sheet.
    pub rotation: u16,
    pub height_nm: i64,
    /// Which part of each line sits on the anchor before rotation.
    pub align: TextAlign,
}

impl Text {
    /// Resolve a disposable display/output note in its addressed sheet. Authored text stays
    /// editable and unchanged; values exceeding note limits retain their original expression.
    pub fn resolved<'a>(&'a self, project: &Project) -> std::borrow::Cow<'a, Self> {
        if !crate::parameters::needs_resolution(&self.text) {
            return std::borrow::Cow::Borrowed(self);
        }
        let shown = project.resolve_text(Some(project.sheet_target()), &self.text).text;
        if shown == self.text || (!shown.is_empty() && check_text(&shown).is_err()) {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut projected = self.clone();
        projected.text = shown;
        std::borrow::Cow::Owned(projected)
    }

    /// Stable command identity independent of the displayed text.
    pub fn object_id(&self) -> String {
        format!("text-{}", self.id)
    }

    /// Editable properties in the shared command format.
    pub fn inspect(&self) -> Value {
        json!({"id":self.object_id(),"text":self.text,"at":self.at,"rotation":self.rotation,"height_nm":self.height_nm,"align":self.align})
    }

    /// The counterclockwise angle and alignment the note is drawn with. A half turn keeps the
    /// lettering upright and moves it to the other side of its anchor instead of turning it
    /// upside down, so 180 and 270 degrees read like 0 and 90.
    pub fn drawn(&self) -> (u16, TextAlign) {
        if self.rotation < 180 {
            return (self.rotation, self.align);
        }
        let align = match self.align {
            TextAlign::Start => TextAlign::End,
            TextAlign::End => TextAlign::Start,
            TextAlign::Middle => TextAlign::Middle,
        };
        (self.rotation - 180, align)
    }

    /// Each line with text and the point its lettering is anchored on, in reading order. Blank
    /// lines draw nothing but keep their place. Lines stack [`line_pitch_nm`] apart across the
    /// drawn lettering, so the block turns with the note: below 180 degrees the first line sits
    /// on the anchor and later lines follow below it (to the right at 90 degrees); at 180 and 270
    /// degrees the last line sits on the anchor and earlier lines are above it (to the left at
    /// 270 degrees). A single-line note is drawn on its anchor at every rotation.
    pub fn lines(&self) -> Vec<(Point, &str)> {
        let (degrees, _) = self.drawn();
        let pitch = line_pitch_nm(self.height_nm);
        let lines: Vec<&str> = self.text.split('\n').collect();
        let last = lines.len() as i64 - 1;
        (0i64..)
            .zip(lines)
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(i, line)| {
                let across = pitch.saturating_mul(if self.rotation < 180 { i } else { i - last });
                let at = if degrees == 0 {
                    Point { x_nm: self.at.x_nm, y_nm: self.at.y_nm.saturating_add(across) }
                } else {
                    Point { x_nm: self.at.x_nm.saturating_add(across), y_nm: self.at.y_nm }
                };
                (at, line)
            })
            .collect()
    }

    /// The library lettering this note draws, one graphic per line with text (see
    /// [`Self::lines`]), with a stroke proportional to its height. Library text turns clockwise
    /// on the Y-down sheet, so the angle is negated.
    pub fn graphics(&self) -> Vec<Graphic> {
        let (degrees, align) = self.drawn();
        self.lines()
            .into_iter()
            .map(|(at, line)| Graphic {
                geometry: Geometry::Text { at, text: line.into(), height_nm: self.height_nm, rotation: (360 - degrees) % 360, align },
                stroke_nm: (self.height_nm / 8).max(1),
                fill: Fill::None,
            })
            .collect()
    }

    /// Apply the note text rules (see [`normalize`] for what commands tidy first), quarter turns
    /// and the schematic coordinate bounds for every line. Text and height are checked first so
    /// their messages say what to change.
    pub fn validate(&self) -> Result<(), String> {
        check_text(&self.text)?;
        if !HEIGHT_RANGE_NM.contains(&self.height_nm) {
            return Err("Text height must be from 0.1 mm to 10 mm.".into());
        }
        if !matches!(self.rotation, 0 | 90 | 180 | 270) {
            return Err("Text rotation must be 0, 90, 180 or 270 degrees.".into());
        }
        if !wire::valid_point(&self.at) || self.graphics().iter().any(|line| line.validate(schematic::SHEET_EDGE_NM).is_err()) {
            return Err("Text extends outside the schematic area.".into());
        }
        Ok(())
    }

    /// Reflect a note across one screen axis about a doubled pivot. The anchor moves; the
    /// lettering keeps reading left to right or bottom to top, so a line along the mirrored
    /// axis swaps which end sits on its anchor. The lines keep their reading order, so a
    /// multi-line block stays on the same side of its anchor across the mirrored axis.
    pub(crate) fn mirrored(&self, at: Point, axis: schematic::MirrorAxis) -> Self {
        let along = match axis {
            schematic::MirrorAxis::Horizontal => matches!(self.rotation, 0 | 180),
            schematic::MirrorAxis::Vertical => matches!(self.rotation, 90 | 270),
        };
        let align = match (along, self.align) {
            (true, TextAlign::Start) => TextAlign::End,
            (true, TextAlign::End) => TextAlign::Start,
            (_, align) => align,
        };
        Self { at, align, ..self.clone() }
    }
}

impl Project {
    /// Notes on the addressed schematic sheet, in ascending identity order.
    pub fn texts(&self) -> &[Text] {
        &self.texts
    }

    /// Validate every sheet's notes before adoption; codecs also check IDs against other objects.
    pub(crate) fn validate_texts(&self) -> Result<(), String> {
        for sheet in self.sheets.iter() {
            if sheet.texts.len() > MAX_TEXTS {
                return Err(format!("a sheet holds at most {MAX_TEXTS} text notes"));
            }
            let mut ids = BTreeSet::new();
            for text in sheet.texts.iter() {
                persistence::validate_id(&mut ids, text.id)?;
                text.validate()?;
            }
        }
        Ok(())
    }
}

/// Read an optional parameter, keeping the current value when it is omitted.
fn optional<T: serde::de::DeserializeOwned>(params: &Value, key: &str, current: T) -> Result<T, CommandError> {
    match params.get(key) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|_| CommandError::InvalidParams(format!("invalid text {key}"))),
        None => Ok(current),
    }
}

impl Session {
    /// Apply every row to a candidate, validate the complete result, then publish it as one undo
    /// step. A refused row refuses all rows; an unchanged request publishes nothing.
    pub(crate) fn set_texts(&mut self, params: &Value) -> Result<(), CommandError> {
        bulk::apply_edits::<TextEdit>(
            self,
            params,
            MAX_TEXTS,
            &[],
            "rows take id, text, x_nm, y_nm, rotation, height_nm and align",
            |project, edits, _| {
                let mut project = project.clone();
                let mut changed = false;
                for edit in edits {
                    let id = edit.identity().ok_or_else(|| CommandError::InvalidParams(format!("{}: invalid text ID", edit.id)))?;
                    let index = project
                        .texts
                        .iter()
                        .position(|text| text.id == id)
                        .ok_or_else(|| CommandError::NotFound(format!("{}: unknown text on this sheet", edit.id)))?;
                    let current = project.texts[index].clone();
                    let mut text = current.clone();
                    if let Some(body) = &edit.text {
                        text.text = normalize(body);
                    }
                    if let Some(x_nm) = edit.x_nm {
                        text.at.x_nm = x_nm;
                    }
                    if let Some(y_nm) = edit.y_nm {
                        text.at.y_nm = y_nm;
                    }
                    if let Some(rotation) = edit.rotation {
                        text.rotation = rotation;
                    }
                    if let Some(height_nm) = edit.height_nm {
                        text.height_nm = height_nm;
                    }
                    if let Some(align) = edit.align {
                        text.align = align;
                    }
                    text.validate().map_err(|error| CommandError::InvalidParams(format!("{}: {error}", edit.id)))?;
                    if text != current {
                        Arc::make_mut(&mut project.sheet_mut().texts)[index] = text;
                        changed = true;
                    }
                }
                Ok(changed.then_some(project))
            },
        )
    }

    /// Place, edit or delete one note as a single undo step. The text is tidied by
    /// [`normalize`] first. Unknown or foreign IDs, invalid text and stale revisions leave the
    /// snapshot intact; an unchanged edit records nothing. Returns the new note for
    /// `schematic.place_text` once the edit has committed, and `None` for an edit or a delete.
    pub(crate) fn edit_text(&mut self, command: &str, params: &Value) -> Result<Option<Created>, CommandError> {
        self.check_revision(params)?;
        let mut project = self.open_project()?.clone();
        let index = if command == ADD {
            None
        } else {
            let id = params["id"].as_str().and_then(|id| schematic::wiring::parse_id(id, "text-"));
            Some(
                project
                    .texts
                    .iter()
                    .position(|text| Some(text.id) == id)
                    .ok_or_else(|| CommandError::NotFound("unknown text on this sheet".into()))?,
            )
        };
        let mut created = None;
        match index {
            Some(index) if command == DELETE => {
                Arc::make_mut(&mut project.sheet_mut().texts).remove(index);
            }
            _ => {
                if index.is_none() && project.texts.len() >= MAX_TEXTS {
                    return Err(CommandError::CapExceeded(format!("sheet already has {MAX_TEXTS} text notes")));
                }
                let current = index.map(|index| project.texts[index].clone());
                let text = Text {
                    id: match &current {
                        Some(text) => text.id,
                        None => self.next_object_id()?,
                    },
                    text: normalize(params["text"].as_str().unwrap_or_default()),
                    at: Point { x_nm: params["x_nm"].as_i64().unwrap_or_default(), y_nm: params["y_nm"].as_i64().unwrap_or_default() },
                    rotation: optional(params, "rotation", current.as_ref().map_or(0, |text| text.rotation))?,
                    height_nm: optional(params, "height_nm", current.as_ref().map_or(DEFAULT_HEIGHT_NM, |text| text.height_nm))?,
                    align: optional(params, "align", current.as_ref().map_or(TextAlign::Start, |text| text.align))?,
                };
                text.validate().map_err(CommandError::InvalidParams)?;
                match index {
                    Some(index) if project.texts[index] == text => return Ok(None),
                    Some(index) => Arc::make_mut(&mut project.sheet_mut().texts)[index] = text,
                    None => {
                        created = Some(Created::Text(text.id));
                        Arc::make_mut(&mut project.sheet_mut().texts).push(text);
                    }
                }
            }
        }
        self.change(project)?;
        Ok(created)
    }
}

#[cfg(test)]
mod tests;
