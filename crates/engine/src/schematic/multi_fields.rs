//! Atomic multi-symbol field, metadata and placement edits shared by Properties and MCP.
use crate::{
    Command, CommandError, Param, ParamKind, Session,
    bulk::Row,
    schematic::{
        self, MAX_CENTER_NM, Point,
        fields::{Layouts, Metadata},
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Set fields, attributes, designator locks, orientation and center coordinates on several
/// placed symbols in one undo step.
pub const SET_SYMBOLS_FIELDS: &str = "schematic.set_symbols_fields";

/// Discoverable through the ordinary engine catalog by GUI and MCP clients.
pub(crate) const COMMAND: Command = Command {
    id: SET_SYMBOLS_FIELDS,
    title: "Edit Multiple Symbol Fields",
    summary: "Set fields, attributes, designator locks, orientation and center coordinates on several placed symbols in one undo step. Each row addresses one symbol; omitted members keep their current value. References remain unique across the project. Moving centers preserve attached-wire contacts and honor auto_heal. The whole edit is validated first; one refused row changes nothing. Undoable.",
    params: &[
        Param {
            required: true,
            name: "edits",
            summary: "One row per symbol ID: optional reference, value, designator_locked, rotation, x_nm, y_nm, metadata and field_layout. Omitted members keep their current values",
            kind: ParamKind::SymbolFieldEdits,
        },
        crate::EXPECTED_REVISION,
        crate::AUTO_HEAL,
        crate::CONNECT_TOUCHING_PINS,
        crate::JOIN_NETS,
    ],
};

/// One placed symbol's requested changes. Omitted members keep their current state.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    symbol: String,
    reference: Option<String>,
    value: Option<String>,
    designator_locked: Option<bool>,
    rotation: Option<u16>,
    x_nm: Option<i64>,
    y_nm: Option<i64>,
    metadata: Option<Metadata>,
    field_layout: Option<Layouts>,
}

/// Component-owned changes shared by every selected unit of one component.
#[derive(Default)]
struct ComponentChanges {
    reference: Option<String>,
    value: Option<String>,
    designator_locked: Option<bool>,
    metadata: Option<Metadata>,
}

/// Publish the row shape for the command catalog and generated contracts.
pub(crate) fn edits_schema() -> Value {
    crate::bulk::edits_schema(
        schematic::MAX_SYMBOLS,
        ("symbol", ParamKind::SymbolId.schema()),
        &[
            ("reference", json!({"type": "string"})),
            ("value", json!({"type": "string"})),
            ("designator_locked", json!({"type": "boolean"})),
            ("rotation", ParamKind::Rotation.schema()),
            ("x_nm", ParamKind::Coordinate.schema()),
            ("y_nm", ParamKind::Coordinate.schema()),
            ("metadata", ParamKind::PartMetadata.schema()),
            ("field_layout", ParamKind::FieldLayouts.schema()),
        ],
    )
}

impl Row for Edit {
    type Id = u64;

    fn identity(&self) -> Option<Self::Id> {
        schematic::parse_symbol_id(&self.symbol)
    }

    fn label(&self) -> &str {
        &self.symbol
    }
}

/// Parse the bounded row list. Explicit nulls are refused where the schema has no null, and a
/// symbol must be named in the canonical `symbol-N` form.
fn parse_edits(value: &Value) -> Result<Vec<Edit>, &'static str> {
    let edits = crate::bulk::parse_edits::<Edit>(
        value,
        schematic::MAX_SYMBOLS,
        &[],
        "rows take symbol, reference, value, designator_locked, rotation, x_nm, y_nm, metadata and field_layout",
    )?;
    for edit in &edits {
        if schematic::parse_symbol_id(&edit.symbol).is_none() {
            return Err("rows name a symbol as symbol-N");
        }
        if edit.rotation.is_some_and(|degrees| !matches!(degrees, 0 | 90 | 180 | 270)) {
            return Err("rotation must be 0, 90, 180 or 270 degrees");
        }
        if edit.x_nm.is_some_and(|nm| nm.unsigned_abs() > MAX_CENTER_NM as u64)
            || edit.y_nm.is_some_and(|nm| nm.unsigned_abs() > MAX_CENTER_NM as u64)
        {
            return Err("coordinates must be within the schematic bounds");
        }
        if edit.field_layout.as_ref().is_some_and(|layouts| layouts.len() > 66) {
            return Err("a row sets at most 66 field appearances");
        }
    }
    Ok(edits)
}

/// Check the row list for catalog validation.
pub(crate) fn validate_edits(value: &Value) -> Result<(), &'static str> {
    parse_edits(value).map(|_| ())
}

/// Record one component-owned member, refusing two rows that ask for different values for the
/// same component.
fn merge<T: PartialEq>(slot: &mut Option<T>, value: Option<T>, field: &str, component: &str) -> Result<(), CommandError> {
    if let Some(value) = value {
        if slot.as_ref().is_some_and(|existing| existing != &value) {
            return Err(CommandError::InvalidParams(format!("{component}: rows give conflicting {field} values for this component")));
        }
        *slot = Some(value);
    }
    Ok(())
}

impl Session {
    /// Apply every row to a candidate, validate the complete result, then publish it as one undo
    /// step. A refused row refuses all rows; an unchanged request publishes nothing.
    pub(crate) fn set_symbols_fields(&mut self, params: &Value) -> Result<(), CommandError> {
        crate::bulk::apply_edits::<Edit>(
            self,
            params,
            schematic::MAX_SYMBOLS,
            &[],
            "rows take symbol, reference, value, designator_locked, rotation, x_nm, y_nm, metadata and field_layout",
            |project, edits, revision| {
                let mut rows = Vec::with_capacity(edits.len());
                for edit in edits {
                    let id = edit.identity().ok_or_else(|| CommandError::InvalidParams(format!("{}: invalid symbol ID", edit.symbol)))?;
                    let index = project.symbol_index(id).ok_or_else(|| CommandError::NotFound(format!("{}: symbol does not exist", edit.symbol)))?;
                    rows.push((index, edit));
                }

                let mut component_changes: BTreeMap<u64, ComponentChanges> = BTreeMap::new();
                for (index, edit) in &rows {
                    let symbol = &project.symbols[*index];
                    let component = project
                        .components
                        .get(&symbol.component)
                        .ok_or_else(|| CommandError::InvalidParams(format!("{}: symbol has no component", edit.symbol)))?;
                    let component_id = component.id();
                    let changes = component_changes.entry(symbol.component).or_default();
                    merge(&mut changes.reference, edit.reference.clone(), "reference", &component_id)?;
                    merge(&mut changes.value, edit.value.clone(), "value", &component_id)?;
                    merge(&mut changes.designator_locked, edit.designator_locked, "designator lock", &component_id)?;
                    merge(&mut changes.metadata, edit.metadata.clone(), "metadata", &component_id)?;
                }

                let mut candidate = project.clone();
                let mut changed_references = BTreeSet::new();
                let mut any_names_changed = false;
                let mut introduced_lock = false;
                for (&ordinal, changes) in &component_changes {
                    let original = project
                        .components
                        .get(&ordinal)
                        .ok_or_else(|| CommandError::InvalidParams(format!("component-{ordinal} no longer exists")))?;
                    let mut component = original.clone();
                    if let Some(reference) = &changes.reference {
                        let reference = reference.trim();
                        schematic::check_reference(reference).map_err(|error| CommandError::InvalidParams(format!("{}: {error}", original.id())))?;
                        reference.clone_into(&mut component.reference);
                    }
                    if let Some(value) = &changes.value {
                        crate::part_instances::fields::typed_value(&mut component, value)
                            .map_err(|error| CommandError::InvalidParams(format!("{}: {error}", original.id())))?;
                    }
                    if let Some(locked) = changes.designator_locked {
                        component.designator_locked = locked;
                    }
                    if let Some(metadata) = &changes.metadata {
                        metadata.validate().map_err(|error| CommandError::InvalidParams(format!("{}: {error}", original.id())))?;
                        if metadata.attributes.exclude_from_board
                            && project.board.baseline.is_none()
                            && project.board.footprints().iter().any(|footprint| footprint.component == ordinal)
                        {
                            return Err(CommandError::InvalidParams(format!(
                                "{}: Remove the component's board footprint before excluding it from the board.",
                                original.id()
                            )));
                        }
                        component.metadata = metadata.clone();
                    }
                    if component == *original {
                        continue;
                    }
                    let reference_changed = component.reference != original.reference;
                    if reference_changed {
                        changed_references.insert(ordinal);
                    }
                    if reference_changed || (component.value != original.value && component.definition.power_terminal().is_some()) {
                        any_names_changed = true;
                    }
                    if component.designator_locked && !original.designator_locked {
                        introduced_lock = true;
                    }
                    Arc::make_mut(&mut candidate.components).insert(ordinal, component);
                }
                for &ordinal in &changed_references {
                    let component = &candidate.components[&ordinal];
                    if candidate.components.values().any(|other| other.ordinal != ordinal && other.reference == component.reference) {
                        return Err(CommandError::InvalidParams(format!("another component is already {}", component.reference)));
                    }
                }

                let mut layout_updates = Vec::new();
                for (index, edit) in &rows {
                    let symbol = &project.symbols[*index];
                    let metadata = &candidate.components.get(&symbol.component).unwrap_or_else(|| &project.components[&symbol.component]).metadata;
                    let layout = edit.field_layout.as_ref().unwrap_or(&symbol.field_layout);
                    schematic::fields::validate_layouts(layout, metadata)
                        .map_err(|error| CommandError::InvalidParams(format!("{}: {error}", edit.symbol)))?;
                    if edit.field_layout.as_ref().is_some_and(|layout| layout != &symbol.field_layout) {
                        layout_updates.push((*index, layout.clone()));
                    }
                }

                let mut poses = Vec::new();
                let mut position_changed = false;
                for (index, edit) in &rows {
                    let symbol = &project.symbols[*index];
                    let position = Point { x_nm: edit.x_nm.unwrap_or(symbol.position.x_nm), y_nm: edit.y_nm.unwrap_or(symbol.position.y_nm) };
                    let target_rotation = edit.rotation.map_or(symbol.rotation, |degrees| (degrees / 90) as u8);
                    if target_rotation > 3 {
                        return Err(CommandError::InvalidParams(format!("{}: invalid rotation", edit.symbol)));
                    }
                    if !crate::wire::valid_point(&position) {
                        return Err(CommandError::InvalidParams(format!("{}: symbol exceeds schematic bounds", edit.symbol)));
                    }
                    if position != symbol.position || target_rotation != symbol.rotation {
                        position_changed |= position != symbol.position;
                        poses.push((*index, position, target_rotation, symbol.mirrored));
                    }
                }

                let changed = candidate.components != project.components || !poses.is_empty() || !layout_updates.is_empty();
                if !changed {
                    return Ok(None);
                }

                let healing = crate::wire::Healing::from_params(params);
                let mut next = if poses.is_empty() {
                    candidate
                } else {
                    if any_names_changed {
                        candidate.named_graph = Arc::default();
                        candidate.sheet_mut().connectivity = Arc::default();
                    }
                    let before_pose = candidate.clone();
                    let posed = candidate.retained_symbol_poses_checked(&poses, revision, healing)?;
                    let posed = if position_changed { posed.healed(&before_pose, revision, healing)? } else { posed };
                    if position_changed {
                        let unchanged = BTreeSet::new();
                        posed.check_followed_wires(&before_pose, &unchanged, healing.landing)?;
                    }
                    posed
                };
                if !layout_updates.is_empty() {
                    let sheet = next.sheet_mut();
                    let symbols = Arc::make_mut(&mut sheet.symbols);
                    for (index, layout) in layout_updates {
                        symbols[index].field_layout = layout;
                    }
                }
                if introduced_lock {
                    next.prepare_designator_metadata().map_err(CommandError::InvalidParams)?;
                }
                Ok(Some(next))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SET_SYMBOL_FIELDS,
        schematic::{
            GRID_NM,
            fields::{Attributes, Field, Metadata},
        },
    };

    /// Three placed resistors share a command fixture. The first two share a position axis and
    /// the third differs, so a common-value edit can be checked against retained per-object values.
    fn fixture() -> Session {
        let mut session = Session::default();
        session.apply("project.new", &json!({})).unwrap();
        for (x_nm, y_nm) in [(0, 0), (20 * GRID_NM, 0), (40 * GRID_NM, 20 * GRID_NM)] {
            session.apply(crate::PLACE_RESISTOR, &json!({"x_nm":x_nm,"y_nm":y_nm,"expected_revision":session.revision()})).unwrap();
        }
        let project = session.project().unwrap();
        let ids: Vec<_> = project.symbols().iter().map(|symbol| symbol.id()).collect();
        for id in ids {
            let revision = session.revision();
            session.apply(SET_SYMBOL_FIELDS, &json!({"symbol":id,"value":"5.1k","rotation":270,"expected_revision":revision})).unwrap();
        }
        session
    }

    /// One edit distributes each supplied common value to every selected symbol in one undo step;
    /// omitted members (including a mixed Y) keep each symbol's own value.
    #[test]
    fn common_values_apply_to_every_symbol_and_omitted_members_stay_mixed() {
        let mut session = fixture();
        let before = session.snapshot().unwrap();
        let project = session.project().unwrap();
        let symbols: Vec<_> = project.symbols().iter().map(|s| s.id()).collect();
        let (y_first, y_third) = (project.symbols()[0].position.y_nm, project.symbols()[2].position.y_nm);
        assert_ne!(y_first, y_third);
        let revision = session.revision();
        let metadata = Metadata {
            fields: BTreeMap::from([("description".to_owned(), Field { name: "Description".to_owned(), value: "Shared".to_owned() })]),
            attributes: Attributes { do_not_populate: true, ..Attributes::default() },
        };
        let metadata_value = json!(metadata);
        let edits: Vec<_> = symbols
            .iter()
            .map(|symbol| {
                let mut row = json!({
                    "symbol": symbol,
                    "value": "4.7k",
                    "rotation": 90,
                    "x_nm": 5 * GRID_NM,
                    "metadata": metadata_value,
                });
                if symbol == &symbols[2] {
                    row["y_nm"] = json!(30 * GRID_NM);
                }
                row
            })
            .collect();
        session.apply(SET_SYMBOLS_FIELDS, &json!({"edits":edits,"expected_revision":revision})).unwrap();
        assert_eq!(session.revision(), revision + 1);
        let changed = session.project().unwrap();
        for (index, symbol) in changed.symbols().iter().enumerate() {
            let component = changed.component(symbol).unwrap();
            assert_eq!(component.value, "4.7k");
            assert_eq!(&component.metadata, &metadata);
            assert_eq!(symbol.turns(), 1);
            assert_eq!(symbol.position.x_nm, 5 * GRID_NM);
            assert_eq!(symbol.position.y_nm, if index == 2 { 30 * GRID_NM } else { y_first });
            assert_eq!(component.reference, before.reference(&before.symbols()[index]));
        }
        session.apply("edit.undo", &json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &session.snapshot().unwrap()));
    }

    /// Duplicate references, duplicate rows and stale revisions refuse the whole edit without
    /// publishing a revision or changing a single field.
    #[test]
    fn refused_rows_preserve_every_symbol_and_history() {
        let mut session = fixture();
        let before = session.snapshot().unwrap();
        let revision = session.revision();
        let symbols: Vec<_> = session.project().unwrap().symbols().iter().map(|s| s.id()).collect();
        let duplicate_reference = json!({"edits":[
            {"symbol":symbols[0],"reference":"R9","value":"1k"},
            {"symbol":symbols[1],"reference":"R9","value":"1k"}
        ],"expected_revision":revision});
        assert!(matches!(session.apply(SET_SYMBOLS_FIELDS, &duplicate_reference), Err(CommandError::InvalidParams(_))));
        let duplicate_row = json!({"edits":[
            {"symbol":symbols[0],"value":"1k"},
            {"symbol":symbols[0],"value":"2k"}
        ],"expected_revision":revision});
        assert!(matches!(session.apply(SET_SYMBOLS_FIELDS, &duplicate_row), Err(CommandError::InvalidParams(_))));
        let stale = json!({"edits":[{"symbol":symbols[0],"value":"1k"}],"expected_revision":revision - 1});
        assert!(matches!(session.apply(SET_SYMBOLS_FIELDS, &stale), Err(CommandError::StaleRevision { .. })));
        let invalid_metadata = json!({"edits":[{"symbol":symbols[0],"value":"1k","metadata":{"fields":{"description":{"name":"Description","value":"x"}},"attributes":{"do_not_populate":false,"exclude_from_bom":false,"exclude_from_board":false,"exclude_from_simulation":false,"exclude_from_position_files":false,"unknown":true}}}],"expected_revision":revision});
        assert!(session.apply(SET_SYMBOLS_FIELDS, &invalid_metadata).is_err());
        assert_eq!(session.revision(), revision);
        assert!(Arc::ptr_eq(&before, &session.snapshot().unwrap()));
    }

    /// Moving and turning several wired symbols together keeps their exact electrical contacts.
    #[test]
    fn multi_symbol_poses_keep_connections() {
        let mut session = Session::default();
        session.apply("project.new", &json!({})).unwrap();
        for x_nm in [0, 25_400_000] {
            session
                .apply(crate::PLACE_SYMBOL, &json!({"definition":"resistor","x_nm":x_nm,"y_nm":0,"expected_revision":session.revision()}))
                .unwrap();
        }
        session
            .apply(
                crate::CONNECT_PINS,
                &json!({"from":{"symbol":"symbol-2","terminal":"2"},"to":{"symbol":"symbol-3","terminal":"1"},
                    "expected_revision":session.revision()}),
            )
            .unwrap();
        let before = session.snapshot().unwrap();
        let revision = session.revision();
        let edits = json!([
            {"symbol":"symbol-2","x_nm":2_540_000,"y_nm":2_540_000,"rotation":90},
            {"symbol":"symbol-3","x_nm":27_940_000,"y_nm":2_540_000,"rotation":90}
        ]);
        session.apply(SET_SYMBOLS_FIELDS, &json!({"edits":edits,"expected_revision":revision})).unwrap();
        let changed = session.project().unwrap();
        assert_eq!(changed.symbols()[0].position, Point { x_nm: 2_540_000, y_nm: 2_540_000 });
        assert_eq!(changed.symbols()[1].turns(), 1);
        assert!(before.same_connectivity(changed));
    }
}
