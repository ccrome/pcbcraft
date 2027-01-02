//! Multi-footprint Properties: common values show once and differing values show "Mixed".
use super::mark_property_edit;
use crate::properties::bulk::mixed_length;
use egui::Ui;
use pcbcraft_chrome::{
    properties::{self as chrome, Mixed},
    shell, units,
};
use pcbcraft_engine::board::view::FootprintView;
use serde_json::{Value, json};

/// A committed multi-footprint request; the caller adds the board and revision.
pub(super) type Commit = Value;

/// One text field's pending input for the selection and revision it started from.
#[derive(Clone, Debug)]
struct Draft {
    value: Mixed<String>,
    original: Mixed<String>,
    pass: u64,
    edited: bool,
    error: Option<String>,
}

/// Display a mixed display string or the shared value.
fn shown(value: &Mixed<String>) -> &str {
    value.as_common().map_or("Mixed", String::as_str)
}

/// Parse whole degrees from 0 through 359, with or without a degree sign.
fn degrees(text: &str) -> Result<u16, String> {
    text.trim().trim_end_matches('°').trim().parse::<u16>().ok().filter(|degrees| *degrees < 360).ok_or_else(|| "Enter 0 to 359°.".to_owned())
}

/// One `pcb.set_footprints` row per selected footprint setting only `key`.
fn rows(footprints: &[FootprintView<'_>], key: &str, value: Value) -> Commit {
    let edits: Vec<Value> = footprints
        .iter()
        .map(|footprint| {
            let mut row = serde_json::Map::new();
            row.insert("footprint".into(), json!(footprint.id));
            row.insert(key.into(), value.clone());
            Value::Object(row)
        })
        .collect();
    json!({"edits": edits})
}

/// A text field showing the shared value or "Mixed". A typed value commits on Enter or when focus
/// leaves; untouched mixed fields send nothing, Escape restores the shown value, and invalid text
/// stays editable with its error. Live targets are `handle` and `field:{label}`.
fn committed<T>(
    ui: &mut Ui,
    label: &str,
    handle: &str,
    salt: impl std::hash::Hash + std::fmt::Debug,
    shown: Mixed<String>,
    parse: impl FnOnce(&str) -> Result<T, String>,
) -> Option<T> {
    let id = ui.scope_id().with((label, salt));
    let pass = ui.ctx().cumulative_pass_nr();
    let fresh = || Draft { value: shown.clone(), original: shown.clone(), pass, edited: false, error: None };
    let mut draft =
        ui.data(|data| data.get_temp::<Draft>(id)).filter(|draft| draft.pass + 1 >= pass && draft.original == shown).unwrap_or_else(fresh);
    draft.pass = pass;
    let mut committed = None;
    ui.vertical(|ui| {
        let response = chrome::named_mixed_text(ui, label, &mut draft.value, handle);
        if response.gained_focus() {
            let text = draft.value.as_common().cloned().unwrap_or_else(|| "Mixed".to_owned());
            let mut state = egui::TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::select_all_str(&text)));
            state.store(ui.ctx(), response.id);
        }
        if response.changed() {
            draft.edited = true;
            draft.error = None;
        }
        let escaped = response.has_focus() && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if response.has_focus() && !escaped {
            let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, escape: true, ..Default::default() };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
        }
        if escaped {
            response.surrender_focus();
            draft = fresh();
        } else if response.lost_focus() {
            if draft.edited && draft.value != shown {
                if let Some(text) = draft.value.as_common() {
                    match parse(text) {
                        Ok(value) => {
                            committed = Some(value);
                            draft = fresh();
                        }
                        Err(error) => draft.error = Some(error),
                    }
                } else {
                    draft = fresh();
                }
            } else {
                draft = fresh();
            }
        }
        if let Some(error) = &draft.error {
            ui.label(shell::error(error.as_str()));
        }
        if response.has_focus() && draft.edited && draft.value != shown {
            mark_property_edit(ui);
        }
        if response.has_focus() || draft.edited || draft.error.is_some() {
            ui.data_mut(|data| data.insert_temp(id, draft.clone()));
        } else {
            ui.data_mut(|data| data.remove::<Draft>(id));
        }
    });
    committed
}

/// Draw the shared multi-footprint form. Returns at most one `pcb.set_footprints` request for a
/// field committed this frame. Live targets use `properties:<view>:footprints`.
pub(super) fn show(
    ui: &mut Ui,
    footprints: &[FootprintView<'_>],
    unit: units::Unit,
    view: crate::editor_view::ViewId,
    revision: u64,
) -> Option<Commit> {
    let handle = format!("properties:{}:footprints", view.0);
    let ids: Vec<&str> = footprints.iter().map(|footprint| footprint.id.as_str()).collect();
    let salt = (view, revision, format!("{unit:?}"), &ids);
    let limit = pcbcraft_engine::schematic::MAX_CENTER_NM as u64;
    let mut commit: Option<Commit> = None;
    chrome::label_column(ui, ui.available_width() * 0.45, |ui| {
        let references = Mixed::from_values(footprints.iter().map(|footprint| footprint.reference.clone().into_owned()));
        chrome::field(ui, "Reference", |ui| {
            ui.label(shown(&references)).on_hover_text("References are unique to each component. Edit them individually or use annotation.");
        });

        let values = Mixed::from_values(footprints.iter().map(|footprint| footprint.value.clone().into_owned()));
        if footprints.iter().all(|footprint| !footprint.component.is_empty()) {
            if let Some(value) = committed(ui, "Value", &format!("{handle}:value"), &salt, values.clone(), |text| {
                let text = text.trim();
                if text.is_empty() { Err("Enter a value.".into()) } else { Ok(text.to_owned()) }
            }) {
                commit = Some(rows(footprints, "value", json!(value)));
            }
        } else {
            let mut disabled = values;
            ui.add_enabled_ui(false, |ui| {
                chrome::named_mixed_text(ui, "Value", &mut disabled, format!("{handle}:value"))
                    .on_disabled_hover_text("Board-only placements have no schematic component value.");
            });
        }

        let x = mixed_length(footprints.iter().map(|footprint| footprint.position.x_nm), unit);
        if let Some(value) = committed(ui, "X", &format!("{handle}:x"), &salt, x, |text| {
            let nm = units::parse_length(text, unit).map_err(|error| error.to_string())?;
            if nm.unsigned_abs() > limit { Err("Enter a position within the board.".into()) } else { Ok(nm) }
        }) {
            commit = Some(rows(footprints, "x_nm", json!(value)));
        }
        let y = mixed_length(footprints.iter().map(|footprint| footprint.position.y_nm), unit);
        if let Some(value) = committed(ui, "Y", &format!("{handle}:y"), &salt, y, |text| {
            let nm = units::parse_length(text, unit).map_err(|error| error.to_string())?;
            if nm.unsigned_abs() > limit { Err("Enter a position within the board.".into()) } else { Ok(nm) }
        }) {
            commit = Some(rows(footprints, "y_nm", json!(value)));
        }
        let rotation = Mixed::from_values(footprints.iter().map(|footprint| format!("{}°", footprint.rotation)));
        if let Some(value) = committed(ui, "Rotation", &format!("{handle}:rotation"), &salt, rotation, degrees) {
            commit = Some(rows(footprints, "rotation", json!(value)));
        }

        let mut side = Mixed::from_values(footprints.iter().map(|footprint| if footprint.bottom { "back" } else { "front" }.to_owned()));
        let before = side.clone();
        chrome::named_mixed_choice(
            ui,
            "Side",
            ("multi_footprint_side", view.0),
            &mut side,
            &[("front", "Top".to_owned()), ("back", "Bottom".to_owned())],
            &format!("{handle}:side"),
        );
        if side != before
            && let Some(choice) = side.as_common()
        {
            commit = Some(rows(footprints, "side", json!(choice)));
        }
    });
    commit
}
