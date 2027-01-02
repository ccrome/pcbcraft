//! Multi-drawing Properties for selected non-copper board graphics.
use crate::{
    ViewInput,
    properties::bulk::{BulkDraft, BulkField},
};
use pcbcraft_chrome::units::{self, Unit};
use pcbcraft_engine::board::{
    track::{MAX_WIDTH_NM, MIN_WIDTH_NM},
    view::BoardView,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use uuid::Uuid;

/// One selection-wide draft over two or more board layer graphics.
#[derive(Debug)]
pub(crate) struct Edit {
    draft: BulkDraft,
    ids: Vec<String>,
}

impl Edit {
    /// Capture the shared display fields from the selected drawings. Returns `None` when a
    /// selected drawing no longer exists on the addressed board.
    pub(crate) fn read(source: ViewInput, unit: Unit, target: BoardView<'_>, selection: &BTreeSet<Uuid>) -> Option<Self> {
        let ids: Vec<String> = selection.iter().map(Uuid::to_string).collect();
        let drawings = selection.iter().map(|id| target.drawings_for_ids(&BTreeSet::from([*id])).pop()).collect::<Option<Vec<_>>>()?;
        if drawings.len() != selection.len() {
            return None;
        }
        let layers = drawings.iter().map(|drawing| {
            target.layers().into_iter().find(|layer| layer.id == drawing.layer).map_or_else(|| "Drawing".to_owned(), |layer| layer.name)
        });
        let chains = drawings.iter().map(|drawing| if drawing.closed { "Closed".to_owned() } else { "Open".to_owned() });
        let vertices = drawings.iter().map(|drawing| drawing.points.len().to_string());
        let mut fields = vec![
            BulkField::text("layer", "Layer", layers).read_only(),
            BulkField::text("chain", "Chain", chains).read_only(),
            BulkField::text("vertices", "Vertices", vertices).read_only(),
        ];
        let editable_width = drawings.iter().all(|drawing| drawing.code.is_none() && drawing.stroke_nm.is_some());
        if editable_width {
            fields.push(BulkField::length("width", "Line width", drawings.iter().filter_map(|drawing| drawing.stroke_nm), unit));
        } else {
            fields.push(
                BulkField::text(
                    "width",
                    "Line width",
                    drawings.iter().map(|drawing| drawing.stroke_nm.map_or_else(|| "Hairline".to_owned(), |nm| units::edit_label(nm, unit))),
                )
                .read_only()
                .tooltip("Hairline and QR-code drawings keep their own width."),
            );
        }
        Some(Self { draft: BulkDraft::new(source, ids.clone(), unit, fields), ids })
    }

    /// Whether this draft still belongs to the same view/revision and drawing selection.
    pub(crate) fn matches(&self, source: ViewInput, selection: &BTreeSet<Uuid>) -> bool {
        let ids: Vec<String> = selection.iter().map(Uuid::to_string).collect();
        self.draft.matches(source, &ids)
    }

    /// Reformat length drafts when the display unit changes.
    pub(crate) fn set_units(&mut self, unit: Unit) {
        self.draft.set_units(unit);
    }

    /// Draw the shared multi-drawing form and return whether Apply was clicked.
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, view: crate::editor_view::ViewId, enabled: bool, max_height: f32) -> bool {
        let heading = format!("{} drawings", self.ids.len());
        let scope = format!("properties:{}:drawings", view.0);
        self.draft.show_with(ui, &heading, &scope, enabled, max_height, |_| {})
    }

    /// Build the `pcb.set_drawings` request, or `Null` when nothing changed.
    pub(crate) fn params(&self) -> Result<Value, String> {
        let Some(width) = self.draft.length_change("width", "Line width", MIN_WIDTH_NM..=MAX_WIDTH_NM)? else {
            return Ok(Value::Null);
        };
        let edits: Vec<Value> = self.ids.iter().map(|id| json!({"drawing":id,"stroke_nm":width})).collect();
        Ok(json!({"edits":edits}))
    }

    /// Keep a refusal visible without discarding the draft.
    pub(crate) fn refuse(&mut self, error: String) {
        self.draft.refuse(error);
    }
}
