//! Multi-zone Properties for selected board copper zones.
use crate::{
    ViewInput,
    board_net_choice::net_choices,
    properties::bulk::{BulkDraft, BulkField},
};
use pcbcraft_chrome::units::{self, Unit, format_fixed_u64, parse_fixed_u64};
use pcbcraft_engine::board::{
    track::{MAX_WIDTH_NM, MIN_WIDTH_NM},
    view::BoardView,
    zones::{Connection, Hatch, MAX_ISLAND_AREA_NM2, Options},
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

const AREA_PLACES: u32 = 12;
const MAX_AREA_TEXT: &str = "0 to 1000000 square millimetres";

#[derive(Clone, Debug)]
struct ZoneSnapshot {
    options: Options,
}

/// One selection-wide draft over two or more copper zones.
#[derive(Debug)]
pub(crate) struct Edit {
    draft: BulkDraft,
    ids: Vec<String>,
    zones: Vec<ZoneSnapshot>,
    net_targets: BTreeMap<String, Value>,
    board_min_nm: i64,
}

fn area_text(area: u64) -> String {
    format_fixed_u64(area, AREA_PLACES).unwrap_or_else(|| area.to_string())
}

fn connection_key(connection: Connection) -> &'static str {
    match connection {
        Connection::Thermal => "thermal",
        Connection::Solid => "solid",
        Connection::None => "none",
    }
}

impl Edit {
    /// Capture the shared display fields from the selected zones. Returns `None` when a selected
    /// zone no longer exists on the addressed board.
    pub(crate) fn read(source: ViewInput, unit: Unit, target: BoardView<'_>, selection: &BTreeSet<Uuid>) -> Option<Self> {
        let ids: Vec<String> = selection.iter().map(Uuid::to_string).collect();
        let zones = ids.iter().map(|id| target.zones().iter().find(|zone| zone.id.to_string() == *id).cloned()).collect::<Option<Vec<_>>>()?;
        if zones.len() != selection.len() {
            return None;
        }
        let net_rows = target.inspect_zone_nets().ok()?;
        let choices = net_choices(&net_rows);
        let mut keys: Vec<String> = choices.iter().map(|choice| choice.key().to_owned()).collect();
        let mut labels: Vec<String> = choices.iter().map(|choice| choice.label.clone()).collect();
        let net_targets: BTreeMap<String, Value> =
            choices.iter().filter_map(|choice| serde_json::to_value(&choice.target).ok().map(|value| (choice.key().to_owned(), value))).collect();
        let mut net_values = Vec::with_capacity(zones.len());
        for zone in &zones {
            if let Some(choice) = choices.iter().find(|choice| choice.id == Some(zone.net)) {
                net_values.push(choice.key().to_owned());
            } else {
                let key = zone.net.to_string();
                if !keys.contains(&key) {
                    keys.push(key.clone());
                    labels.push(format!("Missing net {key}"));
                }
                net_values.push(key);
            }
        }
        let net_options: Vec<(&str, &str)> = keys.iter().zip(&labels).map(|(key, label)| (key.as_str(), label.as_str())).collect();
        let layer_names: Vec<String> = zones
            .iter()
            .map(|zone| {
                target.layers().into_iter().filter(|layer| zone.layers.contains(&layer.id)).map(|layer| layer.name).collect::<Vec<_>>().join(", ")
            })
            .collect();
        let fields =
            vec![
                BulkField::choice("net", "Net", net_values, &net_options),
                BulkField::text("layers", "Layers", layer_names)
                    .read_only()
                    .tooltip("Zones keep their own copper layers here; edit layers individually."),
                BulkField::text("priority", "Priority", zones.iter().map(|zone| zone.options.priority.to_string())),
                BulkField::choice(
                    "connection",
                    "Connection",
                    zones.iter().map(|zone| connection_key(zone.options.connection).to_owned()),
                    &[("thermal", "Thermal"), ("solid", "Solid"), ("none", "None")],
                ),
                BulkField::text(
                    "clearance",
                    "Clearance",
                    zones.iter().map(|zone| zone.options.clearance_nm.map_or_else(|| "Board default".to_owned(), |nm| units::edit_label(nm, unit))),
                ),
                BulkField::length("thermal_gap", "Thermal gap", zones.iter().map(|zone| zone.options.thermal_gap_nm), unit),
                BulkField::length("spoke_width", "Spoke width", zones.iter().map(|zone| zone.options.spoke_width_nm), unit),
                BulkField::text("min_island_area", "Minimum island area", zones.iter().map(|zone| area_text(zone.options.min_island_area_nm2))),
                BulkField::checkbox("remove_islands", "Remove unconnected islands", zones.iter().map(|zone| zone.options.remove_unconnected_islands)),
                BulkField::text(
                    "unconnected_area",
                    "Unconnected island area limit",
                    zones.iter().map(|zone| area_text(zone.options.min_unconnected_island_area_nm2)),
                ),
                BulkField::text(
                    "min_width",
                    "Minimum copper width",
                    zones.iter().map(|zone| {
                        if zone.options.min_width_nm == 0 { "Off".to_owned() } else { units::edit_label(zone.options.min_width_nm, unit) }
                    }),
                ),
                BulkField::choice(
                    "fill",
                    "Fill",
                    zones.iter().map(|zone| if zone.options.hatch.is_some() { "hatched" } else { "solid" }.to_owned()),
                    &[("solid", "Solid"), ("hatched", "Hatched")],
                ),
            ];
        let snapshots = zones.iter().map(|zone| ZoneSnapshot { options: zone.options.clone() }).collect();
        let board_min_nm = target.effective_rules().values.min_track_width_nm;
        Some(Self { draft: BulkDraft::new(source, ids.clone(), unit, fields), ids, zones: snapshots, net_targets, board_min_nm })
    }

    /// Whether this draft still belongs to the same view/revision and zone selection.
    pub(crate) fn matches(&self, source: ViewInput, selection: &BTreeSet<Uuid>) -> bool {
        let ids: Vec<String> = selection.iter().map(Uuid::to_string).collect();
        self.draft.matches(source, &ids)
    }

    /// Reformat length drafts when the display unit changes.
    pub(crate) fn set_units(&mut self, unit: Unit) {
        self.draft.set_units(unit);
    }

    /// Draw the shared multi-zone form and return whether Apply was clicked.
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, view: crate::editor_view::ViewId, enabled: bool, max_height: f32) -> bool {
        let heading = format!("{} zones", self.ids.len());
        let scope = format!("properties:{}:zones", view.0);
        self.draft.show_with(ui, &heading, &scope, enabled, max_height, |_| {})
    }

    fn parse_length(&self, text: &str, label: &str) -> Result<i64, String> {
        let nm = units::parse_length(text, self.draft.units()).map_err(|error| format!("{label}: {error}"))?;
        if !(MIN_WIDTH_NM..=MAX_WIDTH_NM).contains(&nm) {
            return Err(format!(
                "{label}: enter {} to {}",
                units::label(MIN_WIDTH_NM, self.draft.units()),
                units::label(MAX_WIDTH_NM, self.draft.units())
            ));
        }
        Ok(nm)
    }

    fn parse_area(text: &str, label: &str) -> Result<u64, String> {
        parse_fixed_u64(text.trim(), AREA_PLACES)
            .filter(|area| *area <= MAX_ISLAND_AREA_NM2)
            .ok_or_else(|| format!("{label}: enter an area from {MAX_AREA_TEXT}."))
    }

    /// Build the `pcb.set_zones` request, or `Null` when nothing changed.
    pub(crate) fn params(&self) -> Result<Value, String> {
        let net = self.draft.choice_change("net", "Net")?;
        let priority = self
            .draft
            .text_change("priority", "Priority")?
            .map(|text| {
                text.trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|priority| *priority <= 1000)
                    .ok_or_else(|| "Priority: enter a whole number from 0 to 1000.".to_owned())
            })
            .transpose()?;
        let connection = self.draft.choice_change("connection", "Connection")?.map(|choice| match choice.as_str() {
            "thermal" => Connection::Thermal,
            "solid" => Connection::Solid,
            "none" => Connection::None,
            _ => Connection::Thermal,
        });
        let clearance = self
            .draft
            .text_change("clearance", "Clearance")?
            .map(|text| if text.trim().eq_ignore_ascii_case("board default") { Ok(None) } else { self.parse_length(&text, "Clearance").map(Some) })
            .transpose()?;
        let thermal_gap = self.draft.length_change("thermal_gap", "Thermal gap", MIN_WIDTH_NM..=MAX_WIDTH_NM)?;
        let spoke_width = self.draft.length_change("spoke_width", "Spoke width", MIN_WIDTH_NM..=MAX_WIDTH_NM)?;
        let min_island_area = self
            .draft
            .text_change("min_island_area", "Minimum island area")?
            .map(|text| Self::parse_area(&text, "Minimum island area"))
            .transpose()?;
        let remove_islands = self.draft.bool_change("remove_islands", "Remove unconnected islands")?;
        let unconnected_area = self
            .draft
            .text_change("unconnected_area", "Unconnected island area limit")?
            .map(|text| Self::parse_area(&text, "Unconnected island area limit"))
            .transpose()?;
        let min_width = self
            .draft
            .text_change("min_width", "Minimum copper width")?
            .map(|text| if text.trim().eq_ignore_ascii_case("off") { Ok(0) } else { self.parse_length(&text, "Minimum copper width") })
            .transpose()?;
        let fill = self.draft.choice_change("fill", "Fill")?;
        let target = match &net {
            Some(key) => Some(self.net_targets.get(key).cloned().ok_or_else(|| "Net: choose a current board net.".to_owned())?),
            None => None,
        };
        let any = net.is_some()
            || priority.is_some()
            || connection.is_some()
            || clearance.is_some()
            || thermal_gap.is_some()
            || spoke_width.is_some()
            || min_island_area.is_some()
            || remove_islands.is_some()
            || unconnected_area.is_some()
            || min_width.is_some()
            || fill.is_some();
        if !any {
            return Ok(Value::Null);
        }
        let edits: Vec<Value> = self
            .ids
            .iter()
            .zip(&self.zones)
            .map(|(id, snapshot)| {
                let mut options = snapshot.options.clone();
                let mut options_changed = false;
                if let Some(priority) = priority {
                    options.priority = priority;
                    options_changed = true;
                }
                if let Some(connection) = connection {
                    options.connection = connection;
                    options_changed = true;
                }
                if let Some(clearance) = clearance {
                    options.clearance_nm = clearance;
                    options_changed = true;
                }
                if let Some(thermal_gap) = thermal_gap {
                    options.thermal_gap_nm = thermal_gap;
                    options_changed = true;
                }
                if let Some(spoke_width) = spoke_width {
                    options.spoke_width_nm = spoke_width;
                    options_changed = true;
                }
                if let Some(area) = min_island_area {
                    options.min_island_area_nm2 = area;
                    options_changed = true;
                }
                if let Some(remove) = remove_islands {
                    options.remove_unconnected_islands = remove;
                    if remove {
                        options.min_unconnected_island_area_nm2 = 0;
                    }
                    options_changed = true;
                }
                if let Some(area) = unconnected_area {
                    options.min_unconnected_island_area_nm2 = area;
                    options_changed = true;
                }
                if let Some(width) = min_width {
                    options.min_width_nm = width;
                    options_changed = true;
                }
                if let Some(fill) = &fill {
                    match fill.as_str() {
                        "hatched" if options.hatch.is_none() => {
                            options.hatch = Some(Hatch {
                                line_width_nm: options.min_width_nm.max(self.board_min_nm).max(250_000),
                                gap_nm: 500_000,
                                angle_mdeg: 0,
                            });
                        }
                        "solid" => options.hatch = None,
                        _ => {}
                    }
                    options_changed = true;
                }
                let mut row = Map::new();
                row.insert("zone".into(), json!(id));
                if let Some(target) = &target {
                    row.insert("target".into(), target.clone());
                }
                if options_changed {
                    row.insert("options".into(), json!(options));
                }
                Value::Object(row)
            })
            .collect();
        Ok(json!({"edits": edits}))
    }

    /// Keep a refusal visible without discarding the draft.
    pub(crate) fn refuse(&mut self, error: String) {
        self.draft.refuse(error);
    }
}
