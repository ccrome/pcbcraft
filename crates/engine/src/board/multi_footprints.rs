//! Atomic multi-footprint field and placement edits shared by Properties and MCP.
use super::{
    Footprint,
    track::{DraggedTracks, carry_copper, leave_copper},
    transform::{PlannedMove, leaves_tracks, require_unlocked_placements},
};
use crate::{
    Command, CommandError, Param, ParamKind, Session,
    bulk::Row,
    schematic::{self, MAX_CENTER_NM},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Set references, values, orientation and board positions on several placed footprints in one undo step.
pub const SET_FOOTPRINTS: &str = "pcb.set_footprints";

/// Discoverable through the ordinary engine catalog by GUI and MCP clients.
pub(crate) const COMMAND: Command = Command {
    id: SET_FOOTPRINTS,
    title: "Edit Multiple Footprints",
    summary: "Set footprint references and values, center coordinates, counterclockwise orientation and board side on several placed footprints in one undo step. Each row addresses one footprint; omitted members keep their current values. References remain unique. Moved pads carry attached tracks unless drag_tracks is false; a refusal changes nothing. Undoable.",
    params: &[
        crate::BOARD,
        Param {
            required: true,
            name: "edits",
            summary: "One row per footprint ID: optional reference, value, x_nm, y_nm, rotation and side. Omitted members keep their current values",
            kind: ParamKind::FootprintFieldEdits,
        },
        Param {
            required: false,
            name: "drag_tracks",
            summary: "false leaves attached tracks where they are and lists the ends that lose their pad in detached_tracks. Defaults to true",
            kind: ParamKind::Flag,
        },
        crate::MOVE_DRY_RUN,
        crate::EXPECTED_REVISION,
    ],
};

/// One placed footprint's requested changes. Omitted members keep their current state.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    footprint: String,
    reference: Option<String>,
    value: Option<String>,
    x_nm: Option<i64>,
    y_nm: Option<i64>,
    rotation: Option<u16>,
    side: Option<String>,
}

/// Component-owned changes shared by every selected placement of one component.
#[derive(Default)]
struct ComponentChanges {
    reference: Option<String>,
    value: Option<String>,
}

/// Publish the row shape for the command catalog and generated contracts.
pub(crate) fn edits_schema() -> Value {
    crate::bulk::edits_schema(
        schematic::MAX_SYMBOLS,
        ("footprint", ParamKind::FootprintId.schema()),
        &[
            ("reference", json!({"type": "string"})),
            ("value", json!({"type": "string"})),
            ("x_nm", ParamKind::Coordinate.schema()),
            ("y_nm", ParamKind::Coordinate.schema()),
            ("rotation", ParamKind::BoardRotation.schema()),
            ("side", ParamKind::BoardSide.schema()),
        ],
    )
}

impl Row for Edit {
    type Id = u64;

    fn identity(&self) -> Option<Self::Id> {
        schematic::wiring::parse_id(&self.footprint, "footprint-")
    }

    fn label(&self) -> &str {
        &self.footprint
    }
}

/// Parse the bounded row list. Explicit nulls are refused where the schema has no null, and a
/// footprint must be named in the canonical `footprint-N` form.
fn parse_edits(value: &Value) -> Result<Vec<Edit>, &'static str> {
    let edits =
        crate::bulk::parse_edits::<Edit>(value, schematic::MAX_SYMBOLS, &[], "rows take footprint, reference, value, x_nm, y_nm, rotation and side")?;
    for edit in &edits {
        if schematic::wiring::parse_id(&edit.footprint, "footprint-").is_none() {
            return Err("rows name a footprint as footprint-N");
        }
        if edit.rotation.is_some_and(|degrees| degrees >= 360) {
            return Err("rotation must be a whole number of degrees from 0 through 359");
        }
        if edit.x_nm.is_some_and(|nm| nm.unsigned_abs() > MAX_CENTER_NM as u64)
            || edit.y_nm.is_some_and(|nm| nm.unsigned_abs() > MAX_CENTER_NM as u64)
        {
            return Err("coordinates must be within the board placement bounds");
        }
        if edit.side.as_deref().is_some_and(|side| !matches!(side, "front" | "back")) {
            return Err("side must be front or back");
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
    pub(crate) fn set_footprints(&mut self, params: &Value) -> Result<(), CommandError> {
        let planned = self.planned_footprints(params)?;
        self.commit_planned_move(planned.next, planned.poses, params)?;
        Ok(())
    }

    /// Plan [`Self::set_footprints`] without publishing it: the unprepared candidate, changed
    /// placements, selected pose IDs and tracks whose ends follow the moved pads.
    pub(crate) fn planned_footprints(&self, params: &Value) -> Result<PlannedMove, CommandError> {
        self.check_revision(params)?;
        let project = self.open_project()?;
        project.resolve_board(params.get("board").and_then(Value::as_str))?;
        let edits = parse_edits(&params["edits"]).map_err(|message| CommandError::InvalidParams(format!("`edits` {message}")))?;
        crate::bulk::validate_rows(&edits)?;
        let mut rows = Vec::with_capacity(edits.len());
        for edit in &edits {
            let id = edit.identity().ok_or_else(|| CommandError::InvalidParams(format!("{}: invalid footprint ID", edit.footprint)))?;
            let index = project
                .board
                .footprints
                .binary_search_by_key(&id, |footprint| footprint.id)
                .map_err(|_| CommandError::NotFound(format!("{}: unknown footprint ID", edit.footprint)))?;
            rows.push((index, edit));
        }

        let mut component_changes: BTreeMap<u64, ComponentChanges> = BTreeMap::new();
        let mut footprint_updates: BTreeMap<usize, Footprint> = BTreeMap::new();
        let mut changed_transform_ids = BTreeSet::new();
        let mut changed_board_references = Vec::new();
        for (index, edit) in &rows {
            let original = &project.board.footprints[*index];
            let mut footprint = original.clone();
            let live_component = original.component != 0 && project.components.contains_key(&original.component);
            if let Some(reference) = &edit.reference {
                let reference = reference.trim();
                schematic::check_reference(reference).map_err(|error| CommandError::InvalidParams(format!("{}: {error}", edit.footprint)))?;
                if live_component {
                    let changes = component_changes.entry(original.component).or_default();
                    merge(&mut changes.reference, Some(reference.to_owned()), "reference", &edit.footprint)?;
                } else if original.component == 0 {
                    footprint.board_reference = Some(reference.to_owned());
                } else {
                    return Err(CommandError::InvalidParams(format!(
                        "{}: cannot rename a placement whose schematic component is no longer live",
                        edit.footprint
                    )));
                }
            }
            if let Some(value) = &edit.value {
                if live_component {
                    let changes = component_changes.entry(original.component).or_default();
                    merge(&mut changes.value, Some(value.clone()), "value", &edit.footprint)?;
                } else {
                    return Err(CommandError::InvalidParams(format!(
                        "{}: board-only or retired placements have no schematic component value",
                        edit.footprint
                    )));
                }
            }
            if let Some(x) = edit.x_nm {
                footprint.x_nm = x;
            }
            if let Some(y) = edit.y_nm {
                footprint.y_nm = y;
            }
            if let Some(rotation) = edit.rotation {
                footprint.rotation = rotation;
            }
            if let Some(side) = &edit.side {
                footprint.bottom = side == "back";
            }
            let transform_changed = (footprint.x_nm, footprint.y_nm, footprint.rotation, footprint.bottom)
                != (original.x_nm, original.y_nm, original.rotation, original.bottom);
            let reference_changed = footprint.board_reference != original.board_reference;
            if (transform_changed || reference_changed) && !footprint.valid() {
                return Err(CommandError::InvalidParams(format!("{}: invalid footprint transform", edit.footprint)));
            }
            if transform_changed {
                changed_transform_ids.insert(original.id);
            }
            if reference_changed {
                changed_board_references.push(original.id);
            }
            if transform_changed || reference_changed {
                footprint_updates.insert(*index, footprint);
            }
        }
        if !changed_transform_ids.is_empty() {
            require_unlocked_placements(project, changed_transform_ids.iter().map(|id| project.board.placement(*id)))?;
        }

        let mut next = project.clone();
        let mut changed_components = BTreeSet::new();
        let mut changed_references = BTreeSet::new();
        for (&ordinal, changes) in &component_changes {
            let original =
                project.components.get(&ordinal).ok_or_else(|| CommandError::InvalidParams(format!("component-{ordinal} no longer exists")))?;
            let mut component = original.clone();
            if let Some(reference) = &changes.reference {
                reference.clone_into(&mut component.reference);
            }
            if let Some(value) = &changes.value {
                crate::part_instances::fields::typed_value(&mut component, value)
                    .map_err(|error| CommandError::InvalidParams(format!("{}: {error}", original.id())))?;
            }
            if component == *original {
                continue;
            }
            if component.reference != original.reference {
                changed_references.insert(ordinal);
            }
            Arc::make_mut(&mut next.components).insert(ordinal, component);
            changed_components.insert(ordinal);
        }
        if !changed_references.is_empty() {
            let retired_board_only: BTreeSet<&str> =
                next.board.footprints.iter().filter(|f| f.component == 0).filter_map(|f| f.board_reference.as_deref()).collect();
            for &ordinal in &changed_references {
                let reference = &next.components[&ordinal].reference;
                if next.components.values().any(|other| other.ordinal != ordinal && other.reference == *reference)
                    || retired_board_only.contains(reference.as_str())
                {
                    return Err(CommandError::InvalidParams(format!("another component is already {reference}")));
                }
            }
        }
        if !footprint_updates.is_empty() {
            let board = Arc::make_mut(&mut next.board);
            for (index, footprint) in &footprint_updates {
                board.footprints[*index] = footprint.clone();
            }
        }
        for &id in &changed_board_references {
            let changed = next.board.footprints.iter().find(|footprint| footprint.id == id);
            let Some(reference) = changed.and_then(|footprint| footprint.board_reference.as_deref()) else { continue };
            if next.board.footprints.iter().any(|other| other.id != id && other.reference_on(&next) == Some(reference))
                || next.components.values().any(|component| component.reference == reference)
            {
                return Err(CommandError::InvalidParams(format!("another component or footprint is already {reference}")));
            }
        }

        let changed = !changed_components.is_empty() || !footprint_updates.is_empty();
        if !changed {
            return Ok(PlannedMove::unchanged(project));
        }
        let (moved, dragged) = if changed_transform_ids.is_empty() {
            (BTreeSet::new(), DraggedTracks { board: project.board_target().map(|target| target.board), tracks: Vec::new() })
        } else {
            let fixed = changed_transform_ids.clone();
            let followers = super::relations::follow(project, &mut next, &fixed)?;
            let moved: BTreeSet<String> = fixed.iter().chain(followers.iter()).map(|id| format!("footprint-{id}")).collect();
            let dragged = if leaves_tracks(params) { leave_copper(&next, &moved)? } else { carry_copper(project, &mut next, &moved)? };
            (moved, dragged)
        };
        Ok(PlannedMove { next: Some(next), moved, poses: changed_transform_ids.into_iter().collect(), dragged })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PLACE_FOOTPRINT, PLACE_RESISTOR, SET_FOOTPRINTS, board::view::FootprintView};

    /// Two resistor placements at different positions, each with a through-hole footprint.
    fn fixture() -> Session {
        let mut session = Session::default();
        session.apply("project.new", &json!({"create_board":true})).unwrap();
        for x_nm in [0, 25_400_000] {
            session.apply(PLACE_RESISTOR, &json!({"x_nm":x_nm,"y_nm":0,"expected_revision":session.revision()})).unwrap();
        }
        let symbols: Vec<_> = session.project().unwrap().symbols().iter().map(|symbol| symbol.id()).collect();
        for (index, symbol) in symbols.iter().enumerate() {
            session
                .apply(
                    PLACE_FOOTPRINT,
                    &json!({
                        "symbol": symbol,
                        "definition": "generic-through-hole-2",
                        "pin_1_pad": 1,
                        "x_nm": if index == 0 { 0 } else { 25_400_000 },
                        "y_nm": if index == 0 { 0 } else { 5_080_000 },
                        "expected_revision": session.revision()
                    }),
                )
                .unwrap();
        }
        session
    }

    fn footprint<'a>(session: &'a Session, id: &'a str) -> FootprintView<'a> {
        let target = session.project().unwrap().board_target().unwrap();
        session.project().unwrap().board_view(target).unwrap().footprint(id).unwrap()
    }

    /// A common value, rotation, side and X reach every selected footprint in one undo step, while
    /// an omitted mixed Y keeps each footprint's own coordinate.
    #[test]
    fn common_values_apply_to_every_footprint_and_omitted_members_stay_mixed() {
        let mut session = fixture();
        let before = session.snapshot().unwrap();
        let ids: Vec<String> = session.project().unwrap().boards().next().unwrap().footprints().map(|footprint| footprint.id.clone()).collect();
        let (first, second) = (ids[0].clone(), ids[1].clone());
        let references = (footprint(&session, &first).reference.into_owned(), footprint(&session, &second).reference.into_owned());
        let revisions = session.revision();
        let edits = json!([
            {"footprint":first,"value":"10k","x_nm":1_000_000,"rotation":90,"side":"back"},
            {"footprint":second,"value":"10k","x_nm":1_000_000,"rotation":90,"side":"back"}
        ]);
        session.apply(SET_FOOTPRINTS, &json!({"edits":edits,"expected_revision":revisions})).unwrap();
        assert_eq!(session.revision(), revisions + 1);
        let moved_first = footprint(&session, &first);
        let moved_second = footprint(&session, &second);
        assert_eq!(moved_first.value.as_ref(), "10k");
        assert_eq!(moved_second.value.as_ref(), "10k");
        assert_eq!(moved_first.reference.as_ref(), references.0);
        assert_eq!(moved_second.reference.as_ref(), references.1);
        assert_eq!(moved_first.position, crate::schematic::Point { x_nm: 1_000_000, y_nm: 0 });
        assert_eq!(moved_second.position, crate::schematic::Point { x_nm: 1_000_000, y_nm: 5_080_000 });
        assert_eq!((moved_first.rotation, moved_first.bottom), (90, true));
        assert_eq!((moved_second.rotation, moved_second.bottom), (90, true));
        session.apply("edit.undo", &json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &session.snapshot().unwrap()));
    }

    /// Duplicate references, unknown footprints and stale revisions refuse everything and leave
    /// the board, schematic values and history untouched.
    #[test]
    fn refused_rows_preserve_every_footprint_and_history() {
        let mut session = fixture();
        let before = session.snapshot().unwrap();
        let revision = session.revision();
        let ids: Vec<String> = session.project().unwrap().boards().next().unwrap().footprints().map(|footprint| footprint.id.clone()).collect();
        let duplicate = json!({"edits":[
            {"footprint":ids[0],"reference":"R9","value":"1k"},
            {"footprint":ids[1],"reference":"R9","value":"1k"}
        ],"expected_revision":revision});
        assert!(matches!(session.apply(SET_FOOTPRINTS, &duplicate), Err(CommandError::InvalidParams(_))));
        let unknown = json!({"edits":[{"footprint":ids[0],"value":"1k"},{"footprint":"footprint-99999","value":"1k"}],"expected_revision":revision});
        assert!(matches!(session.apply(SET_FOOTPRINTS, &unknown), Err(CommandError::NotFound(_))));
        let invalid = json!({"edits":[{"footprint":ids[0],"rotation":360}],"expected_revision":revision});
        assert!(session.apply(SET_FOOTPRINTS, &invalid).is_err());
        let stale = json!({"edits":[{"footprint":ids[0],"value":"1k"}],"expected_revision":revision - 1});
        assert!(matches!(session.apply(SET_FOOTPRINTS, &stale), Err(CommandError::StaleRevision { .. })));
        assert_eq!(session.revision(), revision);
        assert!(Arc::ptr_eq(&before, &session.snapshot().unwrap()));
    }
}
