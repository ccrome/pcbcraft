//! Multi-pad Properties for several inspected pads on a board.
use crate::{
    ViewInput,
    properties::bulk::{BulkDraft, BulkField},
};
use pcbcraft_chrome::units::{self, Unit};
use pcbcraft_engine::board::{
    definition::{CopperBinding, PadShape, RectPad},
    view::BoardView,
};
use serde_json::{Value, json};

const LENGTH_NM: std::ops::RangeInclusive<i64> = 1..=100_000_000;
const SHAPE_OPTIONS: [(&str, &str); 4] =
    [("rectangle", "Rectangle"), ("rounded_rectangle", "Rounded rectangle"), ("circle", "Circle"), ("oval", "Obround")];

#[derive(Clone, Debug)]
struct PadSnapshot {
    footprint: String,
    pad: String,
    effective: RectPad,
}

fn shape_key(shape: &PadShape) -> Option<&'static str> {
    match shape {
        PadShape::Rectangle => Some("rectangle"),
        PadShape::RoundedRectangle => Some("rounded_rectangle"),
        PadShape::Circle => Some("circle"),
        PadShape::Oval => Some("oval"),
        _ => None,
    }
}

fn shape_name(shape: &PadShape) -> &'static str {
    match shape {
        PadShape::Rectangle => "Rectangle",
        PadShape::RoundedRectangle => "Rounded rectangle",
        PadShape::Circle => "Circle",
        PadShape::Oval => "Obround",
        PadShape::Polygon { .. } => "Polygon",
        PadShape::Compound { .. } => "Compound",
        PadShape::ChamferedRectangle { .. } => "Chamfered rectangle",
        PadShape::Trapezoid { .. } => "Trapezoid",
    }
}

/// One selection-wide draft over two or more physical pads.
#[derive(Debug)]
pub(crate) struct Edit {
    draft: BulkDraft,
    pads: Vec<(String, String)>,
    snapshots: Vec<PadSnapshot>,
    editable: bool,
}

impl Edit {
    /// Capture shared fields from the selected physical pads. Returns `None` when a pad no longer
    /// exists on the addressed board.
    pub(crate) fn read(source: ViewInput, unit: Unit, target: BoardView<'_>, pads: &[(String, String)]) -> Option<Self> {
        if pads.len() < 2 {
            return None;
        }
        let mut snapshots = Vec::with_capacity(pads.len());
        let mut editable = true;
        for (footprint, pad) in pads {
            let auth = target.pad_properties(footprint, pad)?;
            editable &= !auth.locked && !(auth.default.castellated || auth.effective.castellated);
            snapshots.push(PadSnapshot { footprint: footprint.clone(), pad: pad.clone(), effective: auth.effective.clone() });
        }
        let simple_shapes = snapshots.iter().all(|snapshot| shape_key(&snapshot.effective.shape).is_some());
        let mut fields = Vec::new();
        if simple_shapes {
            fields.push(BulkField::choice(
                "shape",
                "Shape",
                snapshots.iter().filter_map(|snapshot| shape_key(&snapshot.effective.shape).map(str::to_owned)),
                &SHAPE_OPTIONS,
            ));
        } else {
            fields.push(
                BulkField::text("shape", "Shape", snapshots.iter().map(|snapshot| shape_name(&snapshot.effective.shape).to_owned()))
                    .read_only()
                    .tooltip("Custom pad shapes stay per-pad."),
            );
        }
        fields.push(BulkField::length("width", "Width", snapshots.iter().map(|snapshot| snapshot.effective.width_nm), unit));
        fields.push(BulkField::length("height", "Height", snapshots.iter().map(|snapshot| snapshot.effective.height_nm), unit));
        fields.push(BulkField::text("angle", "Angle", snapshots.iter().map(|snapshot| snapshot.effective.rotation.to_string())));
        if snapshots.iter().all(|snapshot| matches!(snapshot.effective.shape, PadShape::RoundedRectangle)) {
            fields.push(BulkField::length(
                "corner_radius",
                "Corner radius",
                snapshots.iter().map(|snapshot| snapshot.effective.corner_radius_nm),
                unit,
            ));
        } else {
            fields.push(
                BulkField::text(
                    "corner_radius",
                    "Corner radius",
                    snapshots.iter().map(|snapshot| {
                        if snapshot.effective.corner_radius_nm == 0 {
                            "0 mm".to_owned()
                        } else {
                            units::edit_label(snapshot.effective.corner_radius_nm, unit)
                        }
                    }),
                )
                .read_only()
                .tooltip("Corner radius is editable when all selected pads are rounded rectangles."),
            );
        }
        if snapshots.iter().all(|snapshot| snapshot.effective.drill_nm.is_some()) {
            fields.push(BulkField::length("drill", "Drill diameter", snapshots.iter().filter_map(|snapshot| snapshot.effective.drill_nm), unit));
        } else {
            fields.push(
                BulkField::text(
                    "drill",
                    "Drill diameter",
                    snapshots.iter().map(|snapshot| snapshot.effective.drill_nm.map_or_else(|| "None".to_owned(), |nm| units::edit_label(nm, unit))),
                )
                .read_only()
                .tooltip("Only pads with round drills can share a drill diameter."),
            );
        }
        fields.push(
            BulkField::text(
                "copper",
                "Copper",
                snapshots.iter().map(|snapshot| {
                    match snapshot.effective.copper {
                        CopperBinding::AllCopper => "All copper",
                        CopperBinding::ComponentSide => "Component side",
                    }
                    .to_owned()
                }),
            )
            .read_only(),
        );
        let ids: Vec<String> = pads.iter().map(|(footprint, pad)| format!("{footprint}/{pad}")).collect();
        Some(Self { draft: BulkDraft::new(source, ids, unit, fields), pads: pads.to_vec(), snapshots, editable })
    }

    /// Whether every selected pad can accept a board-local override.
    pub(crate) fn editable(&self) -> bool {
        self.editable
    }

    /// Whether this draft still belongs to the same view/revision and pad selection.
    pub(crate) fn matches(&self, source: ViewInput, pads: &[(String, String)]) -> bool {
        let ids: Vec<String> = pads.iter().map(|(footprint, pad)| format!("{footprint}/{pad}")).collect();
        self.draft.matches(source, &ids)
    }

    /// Reformat length drafts when the display unit changes.
    pub(crate) fn set_units(&mut self, unit: Unit) {
        self.draft.set_units(unit);
    }

    /// Draw the shared multi-pad form and return whether Apply was clicked.
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, view: crate::editor_view::ViewId, enabled: bool, max_height: f32) -> bool {
        let heading = format!("{} pads", self.pads.len());
        let scope = format!("properties:{}:pads", view.0);
        self.draft.show_with(ui, &heading, &scope, enabled, max_height, |_| {})
    }

    /// Build the `pcb.set_pads` request, or `Null` when nothing changed.
    pub(crate) fn params(&self) -> Result<Value, String> {
        let shape = self.draft.choice_change("shape", "Shape")?;
        let width = self.draft.length_change("width", "Width", LENGTH_NM)?;
        let height = self.draft.length_change("height", "Height", LENGTH_NM)?;
        let angle = self
            .draft
            .text_change("angle", "Angle")?
            .map(|text| {
                text.trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|angle| *angle < 360)
                    .ok_or_else(|| "Angle: enter a whole number of degrees from 0 to 359.".to_owned())
            })
            .transpose()?;
        let corner_radius = self.draft.length_change("corner_radius", "Corner radius", LENGTH_NM)?;
        let drill = self.draft.length_change("drill", "Drill diameter", LENGTH_NM)?;
        if shape.is_none() && width.is_none() && height.is_none() && angle.is_none() && corner_radius.is_none() && drill.is_none() {
            return Ok(Value::Null);
        }
        let edits: Vec<Value> = self
            .snapshots
            .iter()
            .map(|snapshot| {
                let mut pad = snapshot.effective.clone();
                if let Some(shape) = &shape {
                    pad.shape = match shape.as_str() {
                        "rounded_rectangle" => PadShape::RoundedRectangle,
                        "circle" => PadShape::Circle,
                        "oval" => PadShape::Oval,
                        _ => PadShape::Rectangle,
                    };
                    if pad.shape != PadShape::RoundedRectangle {
                        pad.corner_radius_nm = 0;
                    }
                }
                if let Some(width) = width {
                    pad.width_nm = width;
                }
                if let Some(height) = height {
                    pad.height_nm = height;
                }
                if pad.shape == PadShape::Circle {
                    if height.is_none() {
                        pad.height_nm = pad.width_nm;
                    } else if width.is_none() {
                        pad.width_nm = pad.height_nm;
                    }
                }
                if shape.is_some() && pad.shape == PadShape::RoundedRectangle && corner_radius.is_none() {
                    pad.corner_radius_nm = (pad.width_nm.min(pad.height_nm) / 4).max(1);
                }
                if let Some(angle) = angle {
                    pad.rotation = angle;
                }
                if let Some(corner_radius) = corner_radius {
                    pad.corner_radius_nm = corner_radius;
                }
                if let Some(drill) = drill {
                    pad.drill_nm = Some(drill);
                }
                pad.process = None;
                pad.finished_hole = None;
                json!({"footprint":snapshot.footprint,"pad":snapshot.pad,"properties":pad})
            })
            .collect();
        Ok(json!({"edits": edits}))
    }

    /// Keep a refusal visible without discarding the draft.
    pub(crate) fn refuse(&mut self, error: String) {
        self.draft.refuse(error);
    }
}
