//! Multi-symbol Properties: common fields show once and differing values show "Mixed".
use super::bulk::{BulkDraft, BulkField};
use crate::ViewInput;
use pcbcraft_chrome::units::Unit;
use pcbcraft_engine::{
    Project,
    schematic::{
        MAX_CENTER_NM, Point,
        fields::{self, Field, Layouts, Metadata},
    },
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Per-symbol state the form needs to address one placed unit independently of its component.
#[derive(Debug)]
struct SymbolSnapshot {
    id: String,
    component: String,
    rotation: u16,
    position: Point,
    field_layout: Layouts,
}

/// Component-owned state shared by every selected unit of one component.
#[derive(Debug)]
struct ComponentSnapshot {
    reference: String,
    value: String,
    designator_locked: bool,
    metadata: Metadata,
}

/// Describes one displayed component field for matching and removal during apply.
#[derive(Debug)]
struct FieldSpec {
    key: String,
    name: String,
    standard_id: Option<&'static str>,
}

/// Final component metadata assembled from the draft, with the field IDs its symbols may prune
/// from their per-unit text appearances.
#[derive(Debug)]
struct ComponentResult {
    metadata: Metadata,
    changed: bool,
    removed_ids: BTreeSet<String>,
}

/// One selection-wide edit draft for two or more placed symbols.
#[derive(Debug)]
pub(crate) struct Edit {
    pub(crate) source: ViewInput,
    draft: BulkDraft,
    symbols: Vec<SymbolSnapshot>,
    components: BTreeMap<String, ComponentSnapshot>,
    fields: Vec<FieldSpec>,
}

/// Whether a stored metadata key is one of the four standard field identities.
fn is_standard(id: &str) -> bool {
    fields::STANDARD.iter().any(|(standard, _)| *standard == id)
}

/// A unique standard/custom field name in the selection, in display order.
fn field_specs(components: &BTreeMap<String, ComponentSnapshot>) -> Vec<FieldSpec> {
    let mut specs: Vec<FieldSpec> =
        fields::STANDARD.into_iter().map(|(id, name)| FieldSpec { key: id.to_owned(), name: name.to_owned(), standard_id: Some(id) }).collect();
    let mut custom: BTreeMap<String, String> = BTreeMap::new();
    for component in components.values() {
        for (id, field) in &component.metadata.fields {
            if !is_standard(id) {
                custom.entry(field.name.to_lowercase()).or_insert_with(|| field.name.clone());
            }
        }
    }
    for (key, name) in custom {
        specs.push(FieldSpec { key, name, standard_id: None });
    }
    specs
}

impl Edit {
    /// Capture a draft from the selected placed symbols. Returns `None` when a selected ID is no
    /// longer a placed symbol on the addressed sheet.
    pub(super) fn read(source: ViewInput, unit: Unit, project: &Project, selection: &BTreeSet<String>) -> Option<Self> {
        if selection.len() < 2 {
            return None;
        }
        let mut symbols = Vec::with_capacity(selection.len());
        let mut components = BTreeMap::new();
        for id in selection {
            let symbol = project.symbol(id)?;
            let component = project.component(symbol)?;
            let component_id = component.id();
            components.entry(component_id.clone()).or_insert_with(|| ComponentSnapshot {
                reference: component.reference().to_owned(),
                value: component.display_value().into_owned(),
                designator_locked: component.designator_locked(),
                metadata: component.metadata.clone(),
            });
            symbols.push(SymbolSnapshot {
                id: id.clone(),
                component: component_id,
                rotation: u16::from(symbol.turns()) * 90,
                position: symbol.position,
                field_layout: symbol.field_layout.clone(),
            });
        }
        let fields = field_specs(&components);
        let mut rows = vec![
            BulkField::text("reference", "Reference", components.values().map(|component| component.reference.clone()))
                .read_only_when_mixed()
                .tooltip("References are unique to each component. Use annotation or edit each component separately."),
            BulkField::checkbox("designator_locked", "Lock designator", components.values().map(|component| component.designator_locked))
                .tooltip("Record a lock for future automatic annotation. Manual reference edits remain available."),
            BulkField::text("value", "Value", components.values().map(|component| component.value.clone())),
            BulkField::turn("rotation", "Rotation", symbols.iter().map(|symbol| symbol.rotation)),
            BulkField::length("x", "X", symbols.iter().map(|symbol| symbol.position.x_nm), unit),
            BulkField::length("y", "Y", symbols.iter().map(|symbol| symbol.position.y_nm), unit),
        ];
        for (key, label) in [
            ("do_not_populate", "Do not populate"),
            ("exclude_from_bom", "Exclude from bill of materials"),
            ("exclude_from_board", "Exclude from board"),
            ("exclude_from_simulation", "Exclude from simulation"),
            ("exclude_from_position_files", "Exclude from pick-and-place files"),
        ] {
            let row = BulkField::checkbox(
                key,
                label,
                components.values().map(|component| {
                    let attributes = &component.metadata.attributes;
                    match key {
                        "do_not_populate" => attributes.do_not_populate,
                        "exclude_from_bom" => attributes.exclude_from_bom,
                        "exclude_from_board" => attributes.exclude_from_board,
                        "exclude_from_simulation" => attributes.exclude_from_simulation,
                        _ => attributes.exclude_from_position_files,
                    }
                }),
            )
            .section("Attributes");
            rows.push(if key == "exclude_from_position_files" {
                row.tooltip("Omit from assembly position exports. PCBcraft stores this setting; export generation is not implemented yet.")
            } else {
                row
            });
        }
        for spec in &fields {
            let values = components.values().map(|component| {
                if let Some(standard) = spec.standard_id {
                    component.metadata.fields.get(standard).map(|field| field.value.clone()).unwrap_or_default()
                } else {
                    component
                        .metadata
                        .fields
                        .iter()
                        .filter(|(id, _)| !is_standard(id))
                        .find(|(_, field)| field.name.to_lowercase() == spec.key)
                        .map(|(_, field)| field.value.clone())
                        .unwrap_or_default()
                }
            });
            rows.push(
                BulkField::text(format!("field:{}", spec.key), &spec.name, values)
                    .section("Component fields")
                    .tooltip("Clear a field to remove it from every selected component."),
            );
        }
        let ids: Vec<String> = symbols.iter().map(|symbol| symbol.id.clone()).collect();
        Some(Self { source, draft: BulkDraft::new(source, ids, unit, rows), symbols, components, fields })
    }

    /// Whether this draft still belongs to the exact selected symbol set.
    pub(super) fn matches_selection(&self, selection: &BTreeSet<String>) -> bool {
        let ids: Vec<String> = selection.iter().cloned().collect();
        self.draft.matches(self.source, &ids)
    }

    /// Whether any field holds a pending change that Apply would send.
    pub(super) fn changed(&self) -> bool {
        self.draft.changed()
    }

    /// Number of selected symbols.
    pub(super) fn len(&self) -> usize {
        self.symbols.len()
    }

    /// Mutable shared draft state for generic rendering.
    pub(super) fn draft_mut(&mut self) -> &mut BulkDraft {
        &mut self.draft
    }

    /// Reformat coordinate drafts when the display unit changes.
    pub(super) fn set_units(&mut self, unit: Unit) {
        self.draft.set_units(unit);
    }

    /// Validate the draft and build the changed-row request body. `Ok(Null)` means no field
    /// changed and nothing should be sent.
    pub(super) fn changes(&self, auto_heal: bool) -> Result<Value, String> {
        let reference = self.draft.text_change("reference", "Reference")?;
        let value = self.draft.text_change("value", "Value")?;
        let designator_locked = self.draft.bool_change("designator_locked", "Lock designator")?;
        let rotation = self.draft.turn_change("rotation")?;
        let x_nm = self.draft.length_change("x", "X", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        let y_nm = self.draft.length_change("y", "Y", -MAX_CENTER_NM..=MAX_CENTER_NM)?;
        let do_not_populate = self.draft.bool_change("do_not_populate", "Do not populate")?;
        let exclude_from_bom = self.draft.bool_change("exclude_from_bom", "Exclude from bill of materials")?;
        let exclude_from_board = self.draft.bool_change("exclude_from_board", "Exclude from board")?;
        let exclude_from_simulation = self.draft.bool_change("exclude_from_simulation", "Exclude from simulation")?;
        let exclude_from_position_files = self.draft.bool_change("exclude_from_position_files", "Exclude from pick-and-place files")?;
        let mut changed_fields = Vec::new();
        for spec in &self.fields {
            let key = format!("field:{}", spec.key);
            if let Some(value) = self.draft.text_change(&key, &spec.name)? {
                changed_fields.push((spec, value));
            }
        }
        let any = x_nm.is_some()
            || y_nm.is_some()
            || rotation.is_some()
            || reference.is_some()
            || value.is_some()
            || designator_locked.is_some()
            || !changed_fields.is_empty()
            || do_not_populate.is_some()
            || exclude_from_bom.is_some()
            || exclude_from_board.is_some()
            || exclude_from_simulation.is_some()
            || exclude_from_position_files.is_some();
        if !any {
            return Ok(Value::Null);
        }

        let mut results = BTreeMap::new();
        for (id, snapshot) in &self.components {
            let mut metadata = snapshot.metadata.clone();
            let mut removed_ids = BTreeSet::new();
            if let Some(value) = do_not_populate {
                metadata.attributes.do_not_populate = value;
            }
            if let Some(value) = exclude_from_bom {
                metadata.attributes.exclude_from_bom = value;
            }
            if let Some(value) = exclude_from_board {
                metadata.attributes.exclude_from_board = value;
            }
            if let Some(value) = exclude_from_simulation {
                metadata.attributes.exclude_from_simulation = value;
            }
            if let Some(value) = exclude_from_position_files {
                metadata.attributes.exclude_from_position_files = value;
            }
            for (spec, value) in &changed_fields {
                if let Some(standard_id) = spec.standard_id {
                    if value.is_empty() {
                        if metadata.fields.remove(standard_id).is_some() {
                            removed_ids.insert(standard_id.to_owned());
                        }
                    } else {
                        metadata.fields.insert(standard_id.to_owned(), Field { name: spec.name.clone(), value: value.clone() });
                    }
                } else if value.is_empty() {
                    let ids: Vec<String> = metadata
                        .fields
                        .iter()
                        .filter(|(id, field)| !is_standard(id) && field.name.to_lowercase() == spec.key)
                        .map(|(id, _)| id.clone())
                        .collect();
                    for field_id in ids {
                        metadata.fields.remove(&field_id);
                        removed_ids.insert(field_id);
                    }
                } else if let Some(field_id) = metadata
                    .fields
                    .iter()
                    .filter(|(id, _)| !is_standard(id))
                    .find(|(_, field)| field.name.to_lowercase() == spec.key)
                    .map(|(id, _)| id.clone())
                {
                    if let Some(existing) = metadata.fields.get_mut(&field_id) {
                        existing.value = value.clone();
                    }
                } else {
                    let field_id = fields::new_id()?;
                    metadata.fields.insert(field_id, Field { name: spec.name.clone(), value: value.clone() });
                }
            }
            let changed = metadata != snapshot.metadata;
            results.insert(id.clone(), ComponentResult { metadata, changed, removed_ids });
        }

        let mut edits = Vec::with_capacity(self.symbols.len());
        for symbol in &self.symbols {
            let mut row = serde_json::Map::new();
            row.insert("symbol".into(), json!(symbol.id));
            if let Some(reference) = &reference {
                row.insert("reference".into(), json!(reference));
            }
            if let Some(value) = &value {
                row.insert("value".into(), json!(value));
            }
            if let Some(locked) = designator_locked {
                row.insert("designator_locked".into(), json!(locked));
            }
            if let Some(result) = results.get(&symbol.component) {
                if result.changed {
                    row.insert("metadata".into(), json!(result.metadata));
                }
                if !result.removed_ids.is_empty() {
                    let mut layout = symbol.field_layout.clone();
                    let before = layout.len();
                    for id in &result.removed_ids {
                        layout.remove(id);
                    }
                    if layout.len() != before {
                        row.insert("field_layout".into(), json!(layout));
                    }
                }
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
            edits.push(Value::Object(row));
        }
        Ok(json!({"edits": edits, "auto_heal": auto_heal}))
    }

    /// Show a refusal from the last Apply attempt without discarding the draft.
    pub(super) fn refuse(&mut self, error: String) {
        self.draft.refuse(error);
    }
}
