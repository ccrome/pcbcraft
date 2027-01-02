//! Shared multi-object Properties dispatch for same-type schematic selections.
use super::bulk::{BulkDraft, BulkField};
use super::multi as symbols;
use crate::ViewInput;
use pcbcraft_chrome::units::Unit;
use pcbcraft_engine::{
    Project, buses, hierarchy, net_labels,
    schematic::{MAX_CENTER_NM, Point, TextAlign},
    selection::Selection,
    sheet_graphics::{self as engine_graphics, STROKE_RANGE_NM, Shape},
    sheet_text,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The one object category a homogeneous multi-selection addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    Symbols,
    Texts,
    Graphics,
    NetLabels,
    Buses,
    BusEntries,
    SheetSymbols,
    HierarchicalLabels,
}

fn category(selection: &Selection) -> Option<Category> {
    let homogeneous = |set: &BTreeSet<String>, category: Category| (set.len() >= 2 && selection.len() == set.len()).then_some(category);
    homogeneous(&selection.symbols, Category::Symbols)
        .or_else(|| homogeneous(&selection.texts, Category::Texts))
        .or_else(|| homogeneous(&selection.graphics, Category::Graphics))
        .or_else(|| homogeneous(&selection.net_labels, Category::NetLabels))
        .or_else(|| homogeneous(&selection.buses, Category::Buses))
        .or_else(|| homogeneous(&selection.bus_entries, Category::BusEntries))
        .or_else(|| homogeneous(&selection.sheets, Category::SheetSymbols))
        .or_else(|| homogeneous(&selection.hierarchical_labels, Category::HierarchicalLabels))
}

/// One selected editing form, chosen by the homogeneous selection category.
#[derive(Debug)]
pub(crate) enum Edit {
    Symbols(symbols::Edit),
    Texts(Texts),
    Graphics(Graphics),
    NetLabels(NetLabels),
    Buses(Buses),
    BusEntries(BusEntries),
    SheetSymbols(SheetSymbols),
    HierarchicalLabels(HierarchicalLabels),
}

impl Edit {
    /// Whether the selection holds two or more objects of one editable category.
    pub(crate) fn is_multi(selection: &Selection) -> bool {
        category(selection).is_some()
    }

    /// Capture a draft from the selected objects. `None` when an identity is no longer present.
    pub(crate) fn read(source: ViewInput, unit: Unit, project: &Project, selection: &Selection) -> Option<Self> {
        match category(selection)? {
            Category::Symbols => symbols::Edit::read(source, unit, project, &selection.symbols).map(Self::Symbols),
            Category::Texts => Texts::read(source, unit, project, &selection.texts).map(Self::Texts),
            Category::Graphics => Graphics::read(source, unit, project, &selection.graphics).map(Self::Graphics),
            Category::NetLabels => NetLabels::read(source, unit, project, &selection.net_labels).map(Self::NetLabels),
            Category::Buses => Buses::read(source, unit, project, &selection.buses).map(Self::Buses),
            Category::BusEntries => BusEntries::read(source, unit, project, &selection.bus_entries).map(Self::BusEntries),
            Category::SheetSymbols => SheetSymbols::read(source, unit, project, &selection.sheets).map(Self::SheetSymbols),
            Category::HierarchicalLabels => {
                HierarchicalLabels::read(source, unit, project, &selection.hierarchical_labels).map(Self::HierarchicalLabels)
            }
        }
    }

    /// Captured view input and revision.
    pub(crate) fn source(&self) -> ViewInput {
        match self {
            Self::Symbols(edit) => edit.source,
            Self::Texts(edit) => edit.draft.source(),
            Self::Graphics(edit) => edit.draft.source(),
            Self::NetLabels(edit) => edit.draft.source(),
            Self::Buses(edit) => edit.draft.source(),
            Self::BusEntries(edit) => edit.draft.source(),
            Self::SheetSymbols(edit) => edit.draft.source(),
            Self::HierarchicalLabels(edit) => edit.draft.source(),
        }
    }

    /// Whether this draft still belongs to the exact source and homogeneous selection.
    pub(crate) fn matches_selection(&self, source: ViewInput, selection: &Selection) -> bool {
        match (self, category(selection)) {
            (Self::Symbols(edit), Some(Category::Symbols)) => edit.source == source && edit.matches_selection(&selection.symbols),
            (Self::Texts(edit), Some(Category::Texts)) => edit.matches(source, &selection.texts),
            (Self::Graphics(edit), Some(Category::Graphics)) => edit.matches(source, &selection.graphics),
            (Self::NetLabels(edit), Some(Category::NetLabels)) => edit.matches(source, &selection.net_labels),
            (Self::Buses(edit), Some(Category::Buses)) => edit.matches(source, &selection.buses),
            (Self::BusEntries(edit), Some(Category::BusEntries)) => edit.matches(source, &selection.bus_entries),
            (Self::SheetSymbols(edit), Some(Category::SheetSymbols)) => edit.matches(source, &selection.sheets),
            (Self::HierarchicalLabels(edit), Some(Category::HierarchicalLabels)) => edit.matches(source, &selection.hierarchical_labels),
            _ => false,
        }
    }

    /// Whether any field holds a pending change.
    pub(crate) fn changed(&self) -> bool {
        match self {
            Self::Symbols(edit) => edit.changed(),
            Self::Texts(edit) => edit.draft.changed(),
            Self::Graphics(edit) => edit.draft.changed(),
            Self::NetLabels(edit) => edit.draft.changed(),
            Self::Buses(edit) => edit.draft.changed(),
            Self::BusEntries(edit) => edit.draft.changed(),
            Self::SheetSymbols(edit) => edit.draft.changed(),
            Self::HierarchicalLabels(edit) => edit.draft.changed(),
        }
    }

    /// Reformat length drafts when the display unit changes.
    pub(crate) fn set_units(&mut self, unit: Unit) {
        match self {
            Self::Symbols(edit) => edit.set_units(unit),
            Self::Texts(edit) => edit.draft.set_units(unit),
            Self::Graphics(edit) => edit.draft.set_units(unit),
            Self::NetLabels(edit) => edit.draft.set_units(unit),
            Self::Buses(edit) => edit.draft.set_units(unit),
            Self::BusEntries(edit) => edit.draft.set_units(unit),
            Self::SheetSymbols(edit) => edit.draft.set_units(unit),
            Self::HierarchicalLabels(edit) => edit.draft.set_units(unit),
        }
    }

    /// Whether this form edits net labels and can share net appearance controls.
    pub(crate) fn is_net_labels(&self) -> bool {
        matches!(self, Self::NetLabels(_))
    }

    /// Draw the shared bulk form and optional type-specific controls in the same scroll area.
    pub(crate) fn show_with(&mut self, ui: &mut egui::Ui, enabled: bool, max_height: f32, extra: impl FnOnce(&mut egui::Ui)) -> bool {
        let view = self.source().view().0;
        match self {
            Self::Symbols(edit) => {
                let scope = format!("properties:{view}:symbols");
                let heading = format!("{} symbols", edit.len());
                edit.draft_mut().show_with(ui, &heading, &scope, enabled, max_height, extra)
            }
            Self::Texts(edit) => {
                let scope = format!("properties:{view}:texts");
                let heading = format!("{} text notes", edit.ids.len());
                edit.draft.show_with(ui, &heading, &scope, enabled, max_height, extra)
            }
            Self::Graphics(edit) => {
                let scope = format!("properties:{view}:graphics");
                let heading = format!("{} drawings", edit.ids.len());
                edit.draft.show_with(ui, &heading, &scope, enabled, max_height, extra)
            }
            Self::NetLabels(edit) => {
                let scope = format!("properties:{view}:net_labels");
                let heading = format!("{} net labels", edit.ids.len());
                edit.draft.show_with(ui, &heading, &scope, enabled, max_height, extra)
            }
            Self::Buses(edit) => {
                let scope = format!("properties:{view}:buses");
                let heading = format!("{} buses", edit.ids.len());
                edit.draft.show_with(ui, &heading, &scope, enabled, max_height, extra)
            }
            Self::BusEntries(edit) => {
                let scope = format!("properties:{view}:bus_entries");
                let heading = format!("{} bus entries", edit.ids.len());
                edit.draft.show_with(ui, &heading, &scope, enabled, max_height, extra)
            }
            Self::SheetSymbols(edit) => {
                let scope = format!("properties:{view}:sheet_symbols");
                let heading = format!("{} sheet symbols", edit.ids.len());
                edit.draft.show_with(ui, &heading, &scope, enabled, max_height, extra)
            }
            Self::HierarchicalLabels(edit) => {
                let scope = format!("properties:{view}:hierarchical_labels");
                let heading = format!("{} hierarchical labels", edit.ids.len());
                edit.draft.show_with(ui, &heading, &scope, enabled, max_height, extra)
            }
        }
    }

    /// Build the changed command request, or `Ok(Null)` when nothing changed.
    pub(crate) fn params(&self, sheet: Option<uuid::Uuid>, auto_heal: bool) -> Result<Value, String> {
        let mut params = match self {
            Self::Symbols(edit) => edit.changes(auto_heal)?,
            Self::Texts(edit) => edit.changes()?,
            Self::Graphics(edit) => edit.changes()?,
            Self::NetLabels(edit) => edit.changes(auto_heal)?,
            Self::Buses(edit) => edit.changes()?,
            Self::BusEntries(edit) => edit.changes()?,
            Self::SheetSymbols(edit) => edit.changes()?,
            Self::HierarchicalLabels(edit) => edit.changes(auto_heal)?,
        };
        if params.is_null() {
            return Ok(Value::Null);
        }
        params["expected_revision"] = json!(self.source().revision);
        if let Some(sheet) = sheet {
            params["sheet"] = json!(sheet);
        }
        Ok(params)
    }

    /// The engine command this form commits through.
    pub(crate) fn command(&self) -> &'static str {
        match self {
            Self::Symbols(_) => pcbcraft_engine::SET_SYMBOLS_FIELDS,
            Self::Texts(_) => sheet_text::SET_TEXTS,
            Self::Graphics(_) => engine_graphics::SET_GRAPHICS,
            Self::NetLabels(_) => net_labels::SET_NET_LABELS,
            Self::Buses(_) => buses::SET_BUSES,
            Self::BusEntries(_) => buses::SET_BUS_ENTRIES,
            Self::SheetSymbols(_) => hierarchy::SET_SHEET_SYMBOLS,
            Self::HierarchicalLabels(_) => hierarchy::SET_HIERARCHICAL_LABELS,
        }
    }

    /// Keep an apply refusal visible in the draft.
    pub(crate) fn refuse(&mut self, error: String) {
        match self {
            Self::Symbols(edit) => edit.refuse(error),
            Self::Texts(edit) => edit.draft.refuse(error),
            Self::Graphics(edit) => edit.draft.refuse(error),
            Self::NetLabels(edit) => edit.draft.refuse(error),
            Self::Buses(edit) => edit.draft.refuse(error),
            Self::BusEntries(edit) => edit.draft.refuse(error),
            Self::SheetSymbols(edit) => edit.draft.refuse(error),
            Self::HierarchicalLabels(edit) => edit.draft.refuse(error),
        }
    }
}

/// Shared selection matching for variants backed by [`BulkDraft`].
fn matches_draft(draft: &BulkDraft, source: ViewInput, selected: &BTreeSet<String>) -> bool {
    let ids: Vec<String> = selected.iter().cloned().collect();
    draft.matches(source, &ids)
}

#[derive(Debug)]
pub(crate) struct Texts {
    draft: BulkDraft,
    ids: Vec<String>,
}

impl Texts {
    fn read(source: ViewInput, unit: Unit, project: &Project, selection: &BTreeSet<String>) -> Option<Self> {
        let ids: Vec<String> = selection.iter().cloned().collect();
        let texts = ids.iter().map(|id| project.texts().iter().find(|text| text.object_id() == *id).cloned()).collect::<Option<Vec<_>>>()?;
        let fields = vec![
            BulkField::text_area("text", "Text", texts.iter().map(|text| text.text.clone()), 3, sheet_text::MAX_CHARS),
            BulkField::length("height", "Height", texts.iter().map(|text| text.height_nm), unit),
            BulkField::turn("rotation", "Rotation", texts.iter().map(|text| text.rotation)),
            BulkField::choice(
                "alignment",
                "Alignment",
                texts.iter().map(|text| {
                    match text.align {
                        TextAlign::Start => "start",
                        TextAlign::Middle => "middle",
                        TextAlign::End => "end",
                    }
                    .to_owned()
                }),
                &[("start", "Start"), ("middle", "Middle"), ("end", "End")],
            ),
            BulkField::length("x", "X", texts.iter().map(|text| text.at.x_nm), unit),
            BulkField::length("y", "Y", texts.iter().map(|text| text.at.y_nm), unit),
        ];
        Some(Self { draft: BulkDraft::new(source, ids.clone(), unit, fields), ids })
    }

    fn matches(&self, source: ViewInput, selection: &BTreeSet<String>) -> bool {
        matches_draft(&self.draft, source, selection)
    }

    fn changes(&self) -> Result<Value, String> {
        let text = self.draft.text_change("text", "Text")?;
        let height_nm = self.draft.length_change("height", "Height", sheet_text::HEIGHT_RANGE_NM.clone())?;
        let rotation = self.draft.turn_change("rotation")?;
        let alignment = self.draft.choice_change("alignment", "Alignment")?;
        let x_nm = self.draft.length_change("x", "X", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        let y_nm = self.draft.length_change("y", "Y", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        if text.is_none() && height_nm.is_none() && rotation.is_none() && alignment.is_none() && x_nm.is_none() && y_nm.is_none() {
            return Ok(Value::Null);
        }
        let edits: Vec<Value> = self
            .ids
            .iter()
            .map(|id| {
                let mut row = serde_json::Map::new();
                row.insert("id".into(), json!(id));
                if let Some(text) = &text {
                    row.insert("text".into(), json!(text));
                }
                if let Some(height_nm) = height_nm {
                    row.insert("height_nm".into(), json!(height_nm));
                }
                if let Some(rotation) = rotation {
                    row.insert("rotation".into(), json!(rotation));
                }
                if let Some(alignment) = &alignment {
                    row.insert("align".into(), json!(alignment));
                }
                if let Some(x_nm) = x_nm {
                    row.insert("x_nm".into(), json!(x_nm));
                }
                if let Some(y_nm) = y_nm {
                    row.insert("y_nm".into(), json!(y_nm));
                }
                Value::Object(row)
            })
            .collect();
        Ok(json!({"edits": edits}))
    }
}

#[derive(Debug)]
pub(crate) struct GraphicSnapshot {
    id: String,
    shape: Shape,
}

#[derive(Debug)]
pub(crate) struct Graphics {
    draft: BulkDraft,
    ids: Vec<String>,
    shapes: Vec<GraphicSnapshot>,
    /// Editable point index and its 1-based display number when all drawings share one shape
    /// kind and point count.
    geometry: Option<Vec<(usize, usize)>>,
}

impl Graphics {
    fn read(source: ViewInput, unit: Unit, project: &Project, selection: &BTreeSet<String>) -> Option<Self> {
        let ids: Vec<String> = selection.iter().cloned().collect();
        let graphics =
            ids.iter().map(|id| project.graphics().iter().find(|graphic| graphic.object_id() == *id).cloned()).collect::<Option<Vec<_>>>()?;
        let handles: Vec<Vec<Point>> = graphics.iter().map(|graphic| crate::sheet_graphics::handles(&graphic.shape)).collect();
        let rectangle = matches!(graphics.first()?.shape, Shape::Rectangle { .. });
        let same_kind = graphics.iter().all(|graphic| matches!(graphic.shape, Shape::Rectangle { .. }) == rectangle);
        let same_points = handles.iter().all(|points| points.len() == handles[0].len());
        let geometry = if same_kind && same_points {
            if rectangle { Some(vec![(0, 1), (2, 2)]) } else { Some((0..handles[0].len()).map(|index| (index, index + 1)).collect()) }
        } else {
            None
        };
        let mut fields = vec![
            BulkField::length("width", "Width", graphics.iter().map(|graphic| graphic.stroke_width_nm), unit),
            BulkField::choice(
                "style",
                "Style",
                graphics.iter().map(|graphic| {
                    match graphic.style {
                        engine_graphics::LineStyle::Solid => "solid",
                        engine_graphics::LineStyle::Dashed => "dashed",
                        engine_graphics::LineStyle::Dotted => "dotted",
                    }
                    .to_owned()
                }),
                &[("solid", "Solid"), ("dashed", "Dashed"), ("dotted", "Dotted")],
            ),
        ];
        if let Some(points) = &geometry {
            for &(index, number) in points {
                fields.push(BulkField::length(
                    format!("point:{index}:x"),
                    format!("X{number}"),
                    handles.iter().map(|points| points[index].x_nm),
                    unit,
                ));
                fields.push(BulkField::length(
                    format!("point:{index}:y"),
                    format!("Y{number}"),
                    handles.iter().map(|points| points[index].y_nm),
                    unit,
                ));
            }
        }
        let shapes = graphics.iter().map(|graphic| GraphicSnapshot { id: graphic.object_id(), shape: graphic.shape.clone() }).collect();
        Some(Self { draft: BulkDraft::new(source, ids.clone(), unit, fields), ids, shapes, geometry })
    }

    fn matches(&self, source: ViewInput, selection: &BTreeSet<String>) -> bool {
        matches_draft(&self.draft, source, selection)
    }

    fn changes(&self) -> Result<Value, String> {
        let width = self.draft.length_change("width", "Width", STROKE_RANGE_NM.clone())?;
        let style = self.draft.choice_change("style", "Style")?;
        let mut point_changes: Vec<(usize, bool, i64)> = Vec::new();
        if let Some(points) = &self.geometry {
            for &(index, number) in points {
                if let Some(x) = self.draft.length_change(&format!("point:{index}:x"), &format!("X{number}"), -MAX_CENTER_NM..=MAX_CENTER_NM)? {
                    point_changes.push((index, false, x));
                }
                if let Some(y) = self.draft.length_change(&format!("point:{index}:y"), &format!("Y{number}"), -MAX_CENTER_NM..=MAX_CENTER_NM)? {
                    point_changes.push((index, true, y));
                }
            }
        }
        let shapes_changed = !point_changes.is_empty();
        if width.is_none() && style.is_none() && !shapes_changed {
            return Ok(Value::Null);
        }
        let edits: Vec<Value> = self
            .shapes
            .iter()
            .map(|snapshot| {
                let mut row = serde_json::Map::new();
                row.insert("id".into(), json!(snapshot.id));
                if let Some(width) = width {
                    row.insert("stroke_width_nm".into(), json!(width));
                }
                if let Some(style) = &style {
                    row.insert("style".into(), json!(style));
                }
                if shapes_changed {
                    let mut shape = snapshot.shape.clone();
                    match &mut shape {
                        Shape::Line { points } => {
                            for &(index, y_axis, value) in &point_changes {
                                if let Some(point) = points.get_mut(index) {
                                    if y_axis {
                                        point.y_nm = value;
                                    } else {
                                        point.x_nm = value;
                                    }
                                }
                            }
                        }
                        Shape::Rectangle { start, end } => {
                            for &(index, y_axis, value) in &point_changes {
                                let target: &mut Point = if index == 0 { &mut *start } else { &mut *end };
                                if y_axis {
                                    target.y_nm = value;
                                } else {
                                    target.x_nm = value;
                                }
                            }
                        }
                    }
                    row.insert("shape".into(), json!(shape.normalized()));
                }
                Value::Object(row)
            })
            .collect();
        Ok(json!({"edits": edits}))
    }
}

#[derive(Debug)]
pub(crate) struct NetLabels {
    draft: BulkDraft,
    ids: Vec<String>,
}

impl NetLabels {
    fn read(source: ViewInput, unit: Unit, project: &Project, selection: &BTreeSet<String>) -> Option<Self> {
        let ids: Vec<String> = selection.iter().cloned().collect();
        let labels = ids.iter().map(|id| project.net_labels().iter().find(|label| label.object_id() == *id).cloned()).collect::<Option<Vec<_>>>()?;
        let fields = vec![
            BulkField::text("name", "Net name", labels.iter().map(|label| label.name.clone())),
            BulkField::choice(
                "scope",
                "Scope",
                labels.iter().map(|label| {
                    match label.style {
                        net_labels::Style::Local => "local",
                        net_labels::Style::Global => "global",
                        net_labels::Style::Bus => "bus",
                    }
                    .to_owned()
                }),
                &[("local", "Local"), ("global", "Global"), ("bus", "Bus")],
            ),
            BulkField::turn("rotation", "Rotation", labels.iter().map(|label| label.rotation)),
            BulkField::length("x", "X", labels.iter().map(|label| label.at.x_nm), unit),
            BulkField::length("y", "Y", labels.iter().map(|label| label.at.y_nm), unit),
        ];
        Some(Self { draft: BulkDraft::new(source, ids.clone(), unit, fields), ids })
    }

    fn matches(&self, source: ViewInput, selection: &BTreeSet<String>) -> bool {
        matches_draft(&self.draft, source, selection)
    }

    fn changes(&self, auto_heal: bool) -> Result<Value, String> {
        let name = self.draft.text_change("name", "Net name")?;
        let scope = self.draft.choice_change("scope", "Scope")?;
        let rotation = self.draft.turn_change("rotation")?;
        let x_nm = self.draft.length_change("x", "X", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        let y_nm = self.draft.length_change("y", "Y", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        if name.is_none() && scope.is_none() && rotation.is_none() && x_nm.is_none() && y_nm.is_none() {
            return Ok(Value::Null);
        }
        let edits: Vec<Value> = self
            .ids
            .iter()
            .map(|id| {
                let mut row = serde_json::Map::new();
                row.insert("id".into(), json!(id));
                if let Some(name) = &name {
                    row.insert("name".into(), json!(name));
                }
                if let Some(scope) = &scope {
                    row.insert("style".into(), json!(scope));
                }
                if let Some(rotation) = rotation {
                    row.insert("rotation".into(), json!(rotation));
                }
                if let Some(x_nm) = x_nm {
                    row.insert("x_nm".into(), json!(x_nm));
                }
                if let Some(y_nm) = y_nm {
                    row.insert("y_nm".into(), json!(y_nm));
                }
                Value::Object(row)
            })
            .collect();
        Ok(json!({"edits": edits, "keep_connected": true, "auto_heal": auto_heal}))
    }
}

const BUS_DIRECTION_OPTIONS: [(&str, &str); 4] =
    [("up_right", "Up right"), ("down_right", "Down right"), ("down_left", "Down left"), ("up_left", "Up left")];
const DIRECTION_OPTIONS: [(&str, &str); 5] =
    [("input", "Input"), ("output", "Output"), ("bidirectional", "Bidirectional"), ("tri_state", "Tri-state"), ("passive", "Passive")];
const ORIENTATION_OPTIONS: [(&str, &str); 4] = [("right", "Right"), ("down", "Down"), ("left", "Left"), ("up", "Up")];

fn orientation_key(orientation: pcbcraft_engine::schematic::PinOrientation) -> &'static str {
    match orientation {
        pcbcraft_engine::schematic::PinOrientation::Right => "right",
        pcbcraft_engine::schematic::PinOrientation::Down => "down",
        pcbcraft_engine::schematic::PinOrientation::Left => "left",
        pcbcraft_engine::schematic::PinOrientation::Up => "up",
    }
}

#[derive(Debug)]
pub(crate) struct Buses {
    draft: BulkDraft,
    ids: Vec<String>,
    points: Vec<Vec<Point>>,
}

impl Buses {
    fn read(source: ViewInput, unit: Unit, project: &Project, selection: &BTreeSet<String>) -> Option<Self> {
        let ids: Vec<String> = selection.iter().cloned().collect();
        let buses = ids.iter().map(|id| project.buses().iter().find(|bus| bus.object_id() == *id).cloned()).collect::<Option<Vec<_>>>()?;
        let points: Vec<Vec<Point>> = buses.iter().map(|bus| bus.points.clone()).collect();
        let mut fields = Vec::new();
        if let Some(first) = points.first()
            && points.iter().all(|points| points.len() == first.len())
        {
            for (index, _) in first.iter().enumerate() {
                let number = index + 1;
                fields.push(BulkField::length(
                    format!("point:{index}:x"),
                    format!("X{number}"),
                    points.iter().map(|points| points[index].x_nm),
                    unit,
                ));
                fields.push(BulkField::length(
                    format!("point:{index}:y"),
                    format!("Y{number}"),
                    points.iter().map(|points| points[index].y_nm),
                    unit,
                ));
            }
        }
        Some(Self { draft: BulkDraft::new(source, ids.clone(), unit, fields), ids, points })
    }

    fn matches(&self, source: ViewInput, selection: &BTreeSet<String>) -> bool {
        matches_draft(&self.draft, source, selection)
    }

    fn changes(&self) -> Result<Value, String> {
        let mut point_changes: Vec<(usize, bool, i64)> = Vec::new();
        for index in 0..self.points.first().map_or(0, Vec::len) {
            let number = index + 1;
            if let Some(x) = self.draft.length_change(&format!("point:{index}:x"), &format!("X{number}"), -MAX_CENTER_NM..=MAX_CENTER_NM)? {
                point_changes.push((index, false, x));
            }
            if let Some(y) = self.draft.length_change(&format!("point:{index}:y"), &format!("Y{number}"), -MAX_CENTER_NM..=MAX_CENTER_NM)? {
                point_changes.push((index, true, y));
            }
        }
        if point_changes.is_empty() {
            return Ok(Value::Null);
        }
        let edits: Vec<Value> = self
            .ids
            .iter()
            .zip(&self.points)
            .map(|(id, points)| {
                let mut points = points.clone();
                for &(index, y_axis, value) in &point_changes {
                    if let Some(point) = points.get_mut(index) {
                        if y_axis {
                            point.y_nm = value;
                        } else {
                            point.x_nm = value;
                        }
                    }
                }
                json!({"id": id, "points": points})
            })
            .collect();
        Ok(json!({"edits": edits}))
    }
}

#[derive(Debug)]
pub(crate) struct BusEntries {
    draft: BulkDraft,
    ids: Vec<String>,
}

impl BusEntries {
    fn read(source: ViewInput, unit: Unit, project: &Project, selection: &BTreeSet<String>) -> Option<Self> {
        let ids: Vec<String> = selection.iter().cloned().collect();
        let entries =
            ids.iter().map(|id| project.bus_entries().iter().find(|entry| entry.object_id() == *id).cloned()).collect::<Option<Vec<_>>>()?;
        let fields = vec![
            BulkField::length("x", "X", entries.iter().map(|entry| entry.at.x_nm), unit),
            BulkField::length("y", "Y", entries.iter().map(|entry| entry.at.y_nm), unit),
            BulkField::choice("direction", "Direction", entries.iter().map(|entry| entry.direction.as_str().to_owned()), &BUS_DIRECTION_OPTIONS),
        ];
        Some(Self { draft: BulkDraft::new(source, ids.clone(), unit, fields), ids })
    }

    fn matches(&self, source: ViewInput, selection: &BTreeSet<String>) -> bool {
        matches_draft(&self.draft, source, selection)
    }

    fn changes(&self) -> Result<Value, String> {
        let x_nm = self.draft.length_change("x", "X", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        let y_nm = self.draft.length_change("y", "Y", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        let direction = self.draft.choice_change("direction", "Direction")?;
        if x_nm.is_none() && y_nm.is_none() && direction.is_none() {
            return Ok(Value::Null);
        }
        let edits: Vec<Value> = self
            .ids
            .iter()
            .map(|id| {
                let mut row = serde_json::Map::new();
                row.insert("id".into(), json!(id));
                if let Some(x_nm) = x_nm {
                    row.insert("x_nm".into(), json!(x_nm));
                }
                if let Some(y_nm) = y_nm {
                    row.insert("y_nm".into(), json!(y_nm));
                }
                if let Some(direction) = &direction {
                    row.insert("direction".into(), json!(direction));
                }
                Value::Object(row)
            })
            .collect();
        Ok(json!({"edits": edits}))
    }
}

#[derive(Debug)]
pub(crate) struct SheetSymbols {
    draft: BulkDraft,
    ids: Vec<String>,
}

impl SheetSymbols {
    fn read(source: ViewInput, unit: Unit, project: &Project, selection: &BTreeSet<String>) -> Option<Self> {
        let ids: Vec<String> = selection.iter().cloned().collect();
        let blocks = ids
            .iter()
            .map(|id| {
                project
                    .sheet_symbols()
                    .iter()
                    .find(|block| format!("sheet-symbol-{}", block.id) == *id)
                    .map(|block| (block.at, project.sheet_symbol_size(block)))
            })
            .collect::<Option<Vec<_>>>()?;
        let fields = vec![
            BulkField::length("x", "X", blocks.iter().map(|(at, _)| at.x_nm), unit),
            BulkField::length("y", "Y", blocks.iter().map(|(at, _)| at.y_nm), unit),
            BulkField::length("width", "Width", blocks.iter().map(|(_, size)| size.x_nm), unit),
            BulkField::length("height", "Height", blocks.iter().map(|(_, size)| size.y_nm), unit),
        ];
        Some(Self { draft: BulkDraft::new(source, ids.clone(), unit, fields), ids })
    }

    fn matches(&self, source: ViewInput, selection: &BTreeSet<String>) -> bool {
        matches_draft(&self.draft, source, selection)
    }

    fn changes(&self) -> Result<Value, String> {
        let x_nm = self.draft.length_change("x", "X", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        let y_nm = self.draft.length_change("y", "Y", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        let width_nm = self.draft.length_change("width", "Width", 1..=2 * MAX_CENTER_NM)?;
        let height_nm = self.draft.length_change("height", "Height", 1..=2 * MAX_CENTER_NM)?;
        if x_nm.is_none() && y_nm.is_none() && width_nm.is_none() && height_nm.is_none() {
            return Ok(Value::Null);
        }
        let edits: Vec<Value> = self
            .ids
            .iter()
            .map(|id| {
                let mut row = serde_json::Map::new();
                row.insert("id".into(), json!(id));
                if let Some(x_nm) = x_nm {
                    row.insert("x_nm".into(), json!(x_nm));
                }
                if let Some(y_nm) = y_nm {
                    row.insert("y_nm".into(), json!(y_nm));
                }
                if let Some(width_nm) = width_nm {
                    row.insert("width_nm".into(), json!(width_nm));
                }
                if let Some(height_nm) = height_nm {
                    row.insert("height_nm".into(), json!(height_nm));
                }
                Value::Object(row)
            })
            .collect();
        Ok(json!({"edits": edits}))
    }
}

#[derive(Debug)]
pub(crate) struct HierarchicalLabels {
    draft: BulkDraft,
    ids: Vec<String>,
}

impl HierarchicalLabels {
    fn read(source: ViewInput, unit: Unit, project: &Project, selection: &BTreeSet<String>) -> Option<Self> {
        let ids: Vec<String> = selection.iter().cloned().collect();
        let labels = ids
            .iter()
            .map(|id| project.hierarchical_labels().iter().find(|label| format!("label-{}", label.id) == *id).cloned())
            .collect::<Option<Vec<_>>>()?;
        let fields = vec![
            BulkField::text("name", "Name", labels.iter().map(|label| label.name.clone()))
                .read_only_when_mixed()
                .tooltip("Hierarchical label names are unique to each sheet. Edit them individually or use Find and Replace."),
            BulkField::choice("direction", "Direction", labels.iter().map(|label| label.direction.as_str().to_owned()), &DIRECTION_OPTIONS),
            BulkField::choice(
                "orientation",
                "Orientation",
                labels.iter().map(|label| orientation_key(label.orientation()).to_owned()),
                &ORIENTATION_OPTIONS,
            ),
            BulkField::length("x", "X", labels.iter().map(|label| label.at.x_nm), unit),
            BulkField::length("y", "Y", labels.iter().map(|label| label.at.y_nm), unit),
        ];
        Some(Self { draft: BulkDraft::new(source, ids.clone(), unit, fields), ids })
    }

    fn matches(&self, source: ViewInput, selection: &BTreeSet<String>) -> bool {
        matches_draft(&self.draft, source, selection)
    }

    fn changes(&self, auto_heal: bool) -> Result<Value, String> {
        let name = self.draft.text_change("name", "Name")?;
        let direction = self.draft.choice_change("direction", "Direction")?;
        let orientation = self.draft.choice_change("orientation", "Orientation")?;
        let x_nm = self.draft.length_change("x", "X", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        let y_nm = self.draft.length_change("y", "Y", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        if name.is_none() && direction.is_none() && orientation.is_none() && x_nm.is_none() && y_nm.is_none() {
            return Ok(Value::Null);
        }
        let edits: Vec<Value> = self
            .ids
            .iter()
            .map(|id| {
                let mut row = serde_json::Map::new();
                row.insert("id".into(), json!(id));
                if let Some(name) = &name {
                    row.insert("name".into(), json!(name));
                }
                if let Some(direction) = &direction {
                    row.insert("direction".into(), json!(direction));
                }
                if let Some(orientation) = &orientation {
                    row.insert("orientation".into(), json!(orientation));
                }
                if let Some(x_nm) = x_nm {
                    row.insert("x_nm".into(), json!(x_nm));
                }
                if let Some(y_nm) = y_nm {
                    row.insert("y_nm".into(), json!(y_nm));
                }
                Value::Object(row)
            })
            .collect();
        Ok(json!({"edits": edits, "auto_heal": auto_heal}))
    }
}
