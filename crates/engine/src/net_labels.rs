//! Named electrical anchors and shared revision-checked editing commands.
use crate::bulk::Row;
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Place a local, global or bus text label.
pub const ADD: &str = "schematic.place_net_label";
/// Change a named anchor's properties, orientation or position.
pub const SET: &str = "schematic.set_net_label";
/// Change name, scope, shape, orientation or position of several named anchors in one undo step.
pub const SET_NET_LABELS: &str = "schematic.set_net_labels";
/// Remove a named anchor and wires directly attached to its identity.
pub const DELETE: &str = "schematic.delete_net_label";
/// Per-sheet limit independent of component and wire counts.
pub const MAX_LABELS: usize = 256;
/// Refusal for a shape on a local or bus label, from commands and stored documents alike.
const SHAPE_NEEDS_GLOBAL: &str = "only a global label has a shape";
/// Refusal returned whenever a command or document tries to end a wire on a bus label.
pub(crate) const BUS_WIRE_ENDPOINT_REFUSAL: &str = "a bus label cannot end a wire; connect its members through ordinary labels";

/// Discoverable through the ordinary engine catalog by GUI and MCP clients.
pub(crate) const COMMAND: Command = Command {
    id: SET_NET_LABELS,
    title: "Edit Multiple Net Labels",
    summary: "Edit name, scope, shape, orientation and position on several net labels in one undo step. Each row addresses one label; omitted members keep their current values. With keep_connected, moving contact labels carries touching wires. The whole edit is validated first; one refused row changes nothing. Undoable.",
    params: &[
        Param {
            required: true,
            name: "edits",
            summary: "One row per net-label ID: optional name, style, shape, rotation, x_nm and y_nm. Omitted members keep their current values",
            kind: ParamKind::NetLabelEdits,
        },
        Param {
            required: false,
            name: "keep_connected",
            summary: "Carry touching wires when moving contact labels, independent of placement order; default false",
            kind: ParamKind::KeepConnected,
        },
        crate::AUTO_HEAL,
        crate::EXPECTED_REVISION,
    ],
};

/// One net label's requested changes. Omitted members keep their current state.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelEdit {
    id: String,
    name: Option<String>,
    style: Option<Style>,
    #[serde(default, deserialize_with = "some_value")]
    shape: Option<Value>,
    rotation: Option<u16>,
    x_nm: Option<i64>,
    y_nm: Option<i64>,
}

/// Distinguish an omitted `shape` from an explicit `null` that clears a global label's shape.
fn some_value<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

/// Publish the row shape for the command catalog and generated contracts.
pub(crate) fn edits_schema() -> Value {
    bulk::edits_schema(
        MAX_LABELS,
        ("id", ParamKind::NetLabelId.schema()),
        &[
            ("name", json!({"type": "string"})),
            ("style", ParamKind::NetLabelStyle.schema()),
            ("shape", ParamKind::LabelShape.schema()),
            ("rotation", ParamKind::Rotation.schema()),
            ("x_nm", ParamKind::Coordinate.schema()),
            ("y_nm", ParamKind::Coordinate.schema()),
        ],
    )
}

impl bulk::Row for LabelEdit {
    type Id = u64;

    fn identity(&self) -> Option<Self::Id> {
        schematic::wiring::parse_id(&self.id, "net-label-")
    }

    fn label(&self) -> &str {
        &self.id
    }
}

/// Parse the bounded row list. Explicit nulls are refused except for `shape`, which clears a
/// global label's shape, and IDs must use the canonical `net-label-N` form.
fn parse_edits(value: &Value) -> Result<Vec<LabelEdit>, &'static str> {
    let edits = bulk::parse_edits::<LabelEdit>(value, MAX_LABELS, &["shape"], "rows take id, name, style, shape, rotation, x_nm and y_nm")?;
    for edit in &edits {
        if schematic::wiring::parse_id(&edit.id, "net-label-").is_none() {
            return Err("rows name a net label as net-label-N");
        }
        if edit.rotation.is_some_and(|degrees| !matches!(degrees, 0 | 90 | 180 | 270)) {
            return Err("rotation must be 0, 90, 180 or 270 degrees");
        }
        if edit.x_nm.is_some_and(|nm| nm.unsigned_abs() > schematic::MAX_CENTER_NM as u64)
            || edit.y_nm.is_some_and(|nm| nm.unsigned_abs() > schematic::MAX_CENTER_NM as u64)
        {
            return Err("coordinates must be within the schematic bounds");
        }
        if let Some(shape) = &edit.shape
            && !shape.is_null()
            && shape.as_str().and_then(parse_shape).is_none()
        {
            return Err("shape must be input, output, bidirectional, tri_state, passive or null");
        }
    }
    Ok(edits)
}

/// Check the row list for catalog validation.
pub(crate) fn validate_edits(value: &Value) -> Result<(), &'static str> {
    parse_edits(value).map(|_| ())
}

pub mod bus;
pub mod name_loss;

/// Text labels are sheet-scoped, global or a sheet-scoped vector bus; power symbols use
/// native definitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    Local,
    Global,
    /// Names a range of member nets (see [`bus`]); each member joins the same-sheet net of
    /// that member name.
    Bus,
}
impl Style {
    /// Whether matching names connect outside this sheet.
    pub fn global(self) -> bool {
        self == Self::Global
    }
    /// Whether the label is a single-net contact at its anchor. A bus label stands for several
    /// nets, so it touches no pin or wire and cannot end a wire.
    pub fn contact(self) -> bool {
        self != Self::Bus
    }
}

/// A named electrical anchor, without a component reference, footprint or hidden supply pin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Label {
    pub id: u64,
    pub name: String,
    pub style: Style,
    /// Signal direction drawn by a global label's outline. Only global labels carry one; it
    /// changes the drawing, never which names connect. Absent means the plain global tag.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "shape")]
    pub shape: Option<Shape>,
    pub at: Point,
    pub rotation: u16,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "text_layout")]
    pub text: Option<schematic::fields::Layout>,
}
/// Global-label shapes share the five hierarchical interface directions and spellings.
pub type Shape = crate::hierarchy::Direction;
/// Omission means no shape; an explicit null in a stored record is refused like `text`. Only
/// one of the five strings is accepted, never serde's map form such as `{"input": null}`.
fn shape<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Shape>, D::Error> {
    let spelling = String::deserialize(d)?;
    parse_shape(&spelling).map(Some).ok_or_else(|| serde::de::Error::custom(format!("unknown global label shape {spelling:?}")))
}
/// The shape a stored or command spelling names, or `None` for any other text.
pub(crate) fn parse_shape(spelling: &str) -> Option<Shape> {
    Shape::ALL.into_iter().find(|shape| shape.as_str() == spelling)
}
/// Omission preserves legacy text; explicit null cannot erase an authored appearance.
fn text_layout<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<schematic::fields::Layout>, D::Error> {
    schematic::fields::Layout::deserialize(d).map(Some)
}
impl Label {
    /// Stable command identity independent of the displayed name.
    pub fn object_id(&self) -> String {
        format!("net-label-{}", self.id)
    }
    /// Editable properties and, for a single-net label, the endpoint accepted by draw-wire
    /// commands.
    pub fn inspect(&self) -> Value {
        let mut value = json!({"id":self.object_id(),"name":self.name,"style":self.style,"at":self.at,"rotation":self.rotation});
        if self.style.contact() {
            value["endpoint"] = WireEndpoint::NetLabel(self.id).inspect();
        }
        if let Some(shape) = self.shape {
            value["shape"] = json!(shape);
        }
        if let Some(text) = &self.text {
            value["text"] = json!(text);
        }
        value
    }
}
impl Project {
    /// Resolve scalar name variables for connectivity and presentation without rewriting the
    /// authored label. Unknowns or values outside native net-name limits keep the literal name.
    /// Formatting markers remain part of the net identity; this never strips an overbar.
    pub fn resolved_net_name<'a>(&self, name: &'a str) -> std::borrow::Cow<'a, str> {
        self.resolved_net_name_on_page(name, None)
    }

    /// Resolve electrical identity with an optional source instance page for a flat clipboard.
    pub(crate) fn resolved_net_name_on_page<'a>(&self, name: &'a str, page: Option<(usize, usize)>) -> std::borrow::Cow<'a, str> {
        if !name.contains("${") {
            return std::borrow::Cow::Borrowed(name);
        }
        let sheet = self.sheet_target();
        let resolved = match page {
            Some((number, total)) => self.resolve_text_for_output_page(sheet, name, number, total),
            None => self.resolve_text(Some(sheet), name),
        };
        if !resolved.unknown.is_empty()
            || resolved.text.trim().is_empty()
            || resolved.text.trim() != resolved.text
            || resolved.text.chars().count() > MAX_NAME
            || resolved.text.chars().any(char::is_control)
        {
            return std::borrow::Cow::Borrowed(name);
        }
        std::borrow::Cow::Owned(resolved.text)
    }

    /// Resolve a pin label in the child sheet that owns it.
    pub fn resolved_sheet_pin_name<'a>(&self, block: &crate::hierarchy::SheetSymbol, name: &'a str) -> std::borrow::Cow<'a, str> {
        if !name.contains("${") {
            return std::borrow::Cow::Borrowed(name);
        }
        self.for_sheet(crate::SheetTarget { project: self.id, sheet: block.child })
            .map_or(std::borrow::Cow::Borrowed(name), |child| child.resolved_net_name(name))
    }

    /// Compare variable-based electrical names before and after a metadata change.
    /// Literal-only sheets need no projection or resolution.
    pub(crate) fn electrical_names_change(&self, next: &Self) -> bool {
        self.sheets().enumerate().any(|(index, info)| {
            let sheet = &self.sheets[index];
            let mut names = sheet
                .net_labels
                .iter()
                .filter(|label| label.style.contact())
                .map(|label| label.name.as_str())
                .chain(sheet.labels.iter().map(|label| label.name.as_str()))
                .chain(
                    sheet
                        .symbols
                        .iter()
                        .filter(|symbol| symbol.definition.power_terminal().is_some())
                        .filter_map(|symbol| self.components.get(&symbol.component).map(|part| part.value())),
                )
                .filter(|name| name.contains("${"));
            let Some(first) = names.next() else { return false };
            let Some(before) = self.for_sheet(info.target) else { return false };
            let Some(after) = next.for_sheet(info.target) else { return true };
            std::iter::once(first).chain(names).any(|name| before.resolved_net_name(name) != after.resolved_net_name(name))
        })
    }

    /// Whether names, hierarchy or multi-unit parts require project-wide electrical resolution.
    pub(crate) fn requires_project_graph(&self) -> bool {
        self.sheets.iter().any(|sheet| {
            sheet.symbols.iter().any(|symbol| symbol.definition.units.len() > 1)
                || !sheet.net_labels.is_empty()
                || !sheet.labels.is_empty()
                || sheet.symbols.iter().any(|s| s.definition.power_terminal().is_some())
        })
    }
    /// Explicit definition roles name ordinary terminals from the owning component's Value.
    /// Library IDs and drawings never participate in electrical interpretation.
    pub fn power_terminals(&self) -> impl Iterator<Item = (WireEndpoint, &str, Point)> {
        self.symbols().iter().filter_map(|symbol| {
            let number = symbol.definition.power_terminal()?;
            let index = symbol.unit_definition().pin_index(number)?;
            let component = self.component(symbol)?;
            Some((WireEndpoint::Terminal(symbol.terminals()[index]), component.value(), symbol.pins()[index]))
        })
    }

    /// Named anchors on the addressed schematic sheet.
    pub fn net_labels(&self) -> &[Label] {
        &self.net_labels
    }
    /// Preview an existing marker's geometry without changing its identity or history. Attached
    /// wire endpoints use the preview position; unknown IDs or invalid geometry are rejected.
    pub fn preview_net_label(&self, id: u64, at: Point, rotation: u16) -> Result<Self, CommandError> {
        let mut next = self.clone();
        let index = self
            .net_labels
            .iter()
            .position(|label| label.id == id)
            .ok_or_else(|| CommandError::NotFound("unknown net label on this sheet".into()))?;
        let label = &mut Arc::make_mut(&mut next.sheet_mut().net_labels)[index];
        label.at = at;
        label.rotation = rotation;
        next.validate_net_labels().map_err(CommandError::InvalidParams)?;
        next.sheet_mut().connectivity = Arc::default();
        next.named_graph = Arc::default();
        Ok(next)
    }

    /// Validate records before adoption; codecs also check IDs against every other object type.
    pub(crate) fn validate_net_labels(&self) -> Result<(), String> {
        let mut ids = BTreeSet::new();
        for sheet in self.sheets.iter() {
            crate::limits::check("net_labels", MAX_LABELS, sheet.net_labels.len())?;
            for label in sheet.net_labels.iter() {
                persistence::validate_id(&mut ids, label.id)?;
                if label.name.is_empty()
                    || label.name.trim() != label.name
                    || label.name.chars().count() > MAX_NAME
                    || label.name.chars().any(char::is_control)
                {
                    return Err("net name must contain 1–200 characters without surrounding whitespace or control characters".into());
                }
                if label.shape.is_some() && !label.style.global() {
                    return Err(SHAPE_NEEDS_GLOBAL.into());
                }
                if label.style == Style::Bus {
                    bus::members(&label.name)?;
                    if sheet.wires.iter().any(|wire| wire.endpoints.contains(&WireEndpoint::NetLabel(label.id))) {
                        return Err(BUS_WIRE_ENDPOINT_REFUSAL.into());
                    }
                }
                if let Some(text) = &label.text {
                    schematic::fields::validate_layouts(&BTreeMap::from([("value".into(), text.clone())]), &schematic::fields::Metadata::default())?;
                }
                if !wire::valid_point(&label.at) || !matches!(label.rotation, 0 | 90 | 180 | 270) {
                    return Err("invalid named-label position or quarter-turn rotation".into());
                }
            }
        }
        Ok(())
    }
    /// Resolve names and hierarchy project-wide before projecting back to a sheet. All
    /// aliases remain visible; display primary uses UTF-8 byte ordering.
    pub(crate) fn named_connectivity(&self, whole_project: bool) -> Connectivity {
        let graph = self.named_graph.get_or_init(|| self.build_named_graph(None));
        let mut graph = crate::phase_timing::timed("graph_clone", || graph.clone());
        if !whole_project {
            crate::phase_timing::timed("retain_sheet", || {
                let own: BTreeSet<_> = self
                    .symbols()
                    .iter()
                    .flat_map(|s| s.terminals().into_iter().map(WireEndpoint::Terminal))
                    .chain(self.hierarchy_endpoints().map(|(end, _)| end))
                    .chain(self.junctions().map(|(id, _)| WireEndpoint::Junction(id)))
                    .collect();
                graph.retain_endpoints(&own);
            });
        }
        graph
    }

    /// Borrow the authoritative whole-project graph for bounded read-only report preparation.
    /// The cache remains attached to this immutable project; no second graph store is created.
    pub fn borrowed_electrical_connectivity(&self) -> &Connectivity {
        self.named_graph.get_or_init(|| self.build_named_graph(None))
    }

    /// Anchors that electrically join every wire through their point on this sheet.
    /// Keep the same contact set when simplifying routes or checking a moved wire.
    pub(crate) fn wire_markers(&self) -> impl Iterator<Item = (WireEndpoint, &str, Point, bool)> {
        self.hierarchical_labels()
            .iter()
            .map(|label| (WireEndpoint::Label(label.id), label.name.as_str(), label.at, false))
            .chain(
                self.net_labels()
                    .iter()
                    .filter(|label| label.style.contact())
                    .map(|label| (WireEndpoint::NetLabel(label.id), label.name.as_str(), label.at, label.style.global())),
            )
            .chain(self.power_terminals().map(|(end, name, at)| (end, name, at, true)))
    }

    /// Endpoints an ordinary named marker can join by exact coincidence on this sheet.
    pub(crate) fn named_contact_endpoints(&self) -> impl Iterator<Item = (WireEndpoint, Point)> + '_ {
        self.symbols()
            .iter()
            .flat_map(|symbol| symbol.terminals().into_iter().map(WireEndpoint::Terminal).zip(symbol.pins()))
            .chain(self.hierarchy_endpoints())
    }

    /// Build the full graph once per immutable snapshot. Cache pin positions and routes once
    /// per sheet rather than resolving each wire's geometry again for every label. A flat
    /// clipboard may supply its source page instead of using the fragment's page order.
    pub(crate) fn build_named_graph(&self, source_page: Option<(usize, usize)>) -> Connectivity {
        crate::phase_timing::timed("named_graph", || {
            let mut graph = self.build_net_topology(source_page);
            crate::phase_timing::timed("display", || crate::nets::display::assign(self, &mut graph));
            graph
        })
    }

    /// The groups and authored names of [`Self::build_named_graph`], before display names are
    /// assigned: the local graph alone when no sheet needs project-wide resolution, otherwise
    /// names and hierarchy joined across sheets. The net registry is not an input, so the result
    /// stays valid when only the registry changes.
    pub(crate) fn build_net_topology(&self, source_page: Option<(usize, usize)>) -> Connectivity {
        self.build_topology(source_page, None)
    }

    /// Placement trials must filter individual contacts, even at coincident markers.
    pub(crate) fn topology_with_contacts(
        &self,
        source_page: Option<(usize, usize)>,
        mut include: impl FnMut(WireEndpoint, WireEndpoint) -> bool,
    ) -> Connectivity {
        self.build_topology(source_page, Some(&mut include))
    }

    fn build_topology(
        &self,
        source_page: Option<(usize, usize)>,
        mut filter: Option<&mut dyn FnMut(WireEndpoint, WireEndpoint) -> bool>,
    ) -> Connectivity {
        let (symbols, wires) = crate::phase_timing::timed("inputs", || {
            let symbols: Vec<_> = self.all_symbols().cloned().collect();
            let wires: Vec<_> = self.sheets.iter().flat_map(|s| s.wires.iter().cloned()).collect();
            (symbols, wires)
        });
        if !crate::phase_timing::timed("requires_project_graph", || self.requires_project_graph()) {
            return crate::phase_timing::timed("build", || Connectivity::build(&symbols, &wires));
        }
        let mut links = Vec::new();
        let mut names = BTreeMap::new();
        let mut globals = BTreeMap::new();
        for sheet in self.sheets() {
            let Some(project) = self.for_sheet(sheet.target) else {
                continue;
            };
            for block in project.sheet_symbols() {
                links.extend(project.sheet_pins(block).map(|pin| [WireEndpoint::SheetPin(pin.label.id), WireEndpoint::Label(pin.label.id)]));
            }
            project.collect_sheet_named_links(source_page, &mut links, &mut filter, |end, name, global| {
                names.insert(end, (u8::from(!global), name.to_owned()));
                if global { globals.insert(name.to_owned(), end) } else { None }
            });
        }
        let mut graph = Connectivity::build_linked(&symbols, &wires, links);
        graph.assign_names(&names);
        graph
    }

    /// Electrical membership on this sheet alone, before cross-sheet hierarchy, global names
    /// and logical pin aliases on other sheets can join otherwise separate local groups.
    pub(crate) fn sheet_local_named_connectivity(&self) -> Connectivity {
        let mut links = Vec::new();
        self.collect_sheet_named_links(None, &mut links, &mut None, |_, _, _| None);
        Connectivity::build_linked(self.symbols(), self.wires(), links)
    }

    /// Collect name joins and marker contacts. The whole-project builder may return an extra
    /// edge via the naming callback (the previous global marker); local builds omit that edge.
    fn collect_sheet_named_links(
        &self,
        source_page: Option<(usize, usize)>,
        links: &mut Vec<[WireEndpoint; 2]>,
        filter: &mut Option<&mut dyn FnMut(WireEndpoint, WireEndpoint) -> bool>,
        mut named: impl FnMut(WireEndpoint, &str, bool) -> Option<WireEndpoint>,
    ) {
        let mut contacts: BTreeMap<(i64, i64), Vec<WireEndpoint>> = BTreeMap::new();
        for (end, at) in self.named_contact_endpoints() {
            contacts.entry((at.x_nm, at.y_nm)).or_default().push(end);
        }
        // A filtered placement trial cannot collapse coincident markers: they may lie on
        // opposite sides of the paste boundary. Only that trial needs the full per-marker scan.
        let routes = filter.as_ref().map(|_| self.wires().iter().map(|wire| (wire.endpoints()[0], self.wire_path(wire))).collect::<Vec<_>>());
        // One representative marker per coordinate is enough: coincident markers join it below.
        let mut by_xy = BTreeMap::new();
        let mut by_yx = BTreeMap::new();
        let mut contacts_joined = BTreeSet::new();
        let mut unjoined: BTreeMap<WireEndpoint, Vec<WireEndpoint>> = BTreeMap::new();
        let mut local = BTreeMap::new();
        // Bus labels make no contact of their own: their members take the nets of the
        // ordinary same-sheet anchors named here.
        for (end, name, at, global) in self.wire_markers() {
            let name = self.resolved_net_name_on_page(name, source_page);
            links.push([end, end]);
            if let Some(previous) = named(end, name.as_ref(), global) {
                links.push([previous, end]);
            }
            if let Some(previous) = local.insert(name, end) {
                links.push([previous, end]);
            }
            let coord = (at.x_nm, at.y_nm);
            if let (Some(include), Some(routes)) = (filter.as_mut(), &routes) {
                if let Some(ends) = contacts.get(&coord) {
                    let reached = ends.iter().copied().filter(|other| *other != end && port_contact(end, *other));
                    links.extend(reached.filter(|other| include(end, *other)).map(|other| [end, other]));
                }
                for (target, path) in routes {
                    if wire::path_contains_point(path, at) && include(end, *target) {
                        links.push([end, *target]);
                    }
                }
                continue;
            }
            let representative = *by_xy.entry(coord).or_insert_with(|| {
                by_yx.insert((at.y_nm, at.x_nm), end);
                end
            });
            // A child port connects the pins it sits on, as a text label does, but placing it
            // on a different port or sheet pin does not join the two interfaces.
            if !matches!(end, WireEndpoint::Label(_)) {
                if contacts_joined.insert(coord) {
                    unjoined.remove(&representative);
                    if let Some(ends) = contacts.get(&coord) {
                        links.extend(ends.iter().copied().filter(|other| *other != end).map(|other| [end, other]));
                    }
                }
            } else {
                if let Some(ends) = contacts.get(&coord) {
                    links.extend(ends.iter().copied().filter(|other| port_contact(end, *other)).map(|other| [end, other]));
                }
                if representative != end && !contacts_joined.contains(&coord) {
                    unjoined.entry(representative).or_default().push(end);
                }
            }
        }
        if by_xy.is_empty() {
            return;
        }
        let mut join_route = |end, target| {
            links.push([end, target]);
            if let Some(others) = unjoined.remove(&end) {
                links.extend(others.into_iter().map(|other| [end, other]));
            }
        };
        for wire in self.wires() {
            let route = self.wire_path(wire);
            let target = wire.endpoints()[0];
            if let Some(first) = route.first()
                && let Some(&end) = by_xy.get(&(first.x_nm, first.y_nm))
            {
                join_route(end, target);
            }
            for segment in route.windows(2) {
                let (a, b) = (segment[0], segment[1]);
                let (index, line, lo, hi) = if a.x_nm == b.x_nm {
                    (&by_xy, a.x_nm, a.y_nm.min(b.y_nm), a.y_nm.max(b.y_nm))
                } else if a.y_nm == b.y_nm {
                    (&by_yx, a.y_nm, a.x_nm.min(b.x_nm), a.x_nm.max(b.x_nm))
                } else {
                    continue;
                };
                for (_, &end) in index.range((line, lo)..=(line, hi)) {
                    join_route(end, target);
                }
            }
        }
    }
}

/// Whether `marker` contacts `other`, an endpoint at its exact point. Text labels and power
/// terminals contact every coincident endpoint; a hierarchical label only contacts pins, so a
/// port placed on another port or sheet pin does not join the two interfaces.
fn port_contact(marker: WireEndpoint, other: WireEndpoint) -> bool {
    !matches!(marker, WireEndpoint::Label(_)) || matches!(other, WireEndpoint::Terminal(_))
}

impl Session {
    /// Apply every row to a candidate, validate the complete result, then publish it as one undo
    /// step. A refused row refuses all rows; an unchanged request publishes nothing. Moving
    /// contact labels with `keep_connected` carries their touching wires one label at a time in
    /// label-ID order; any refused contact rejects the whole batch.
    pub(crate) fn set_net_labels(&mut self, params: &Value) -> Result<(), CommandError> {
        bulk::apply_edits::<LabelEdit>(
            self,
            params,
            MAX_LABELS,
            &["shape"],
            "rows take id, name, style, shape, rotation, x_nm and y_nm",
            |project, edits, revision| {
                let mut project = project.clone();
                let mut finals: Vec<(u64, usize, Label, Label)> = Vec::with_capacity(edits.len());
                for edit in edits {
                    let id = edit.identity().ok_or_else(|| CommandError::InvalidParams(format!("{}: invalid net-label ID", edit.id)))?;
                    let index = project
                        .net_labels
                        .iter()
                        .position(|label| label.id == id)
                        .ok_or_else(|| CommandError::NotFound(format!("{}: unknown net label on this sheet", edit.id)))?;
                    let current = project.net_labels[index].clone();
                    let style = edit.style.unwrap_or(current.style);
                    let mut shape_params = serde_json::Map::new();
                    if let Some(shape) = &edit.shape {
                        shape_params.insert("shape".into(), shape.clone());
                    }
                    let shape = requested_shape(&Value::Object(shape_params), style, current.shape)?;
                    let label = Label {
                        id: current.id,
                        name: edit.name.clone().unwrap_or_else(|| current.name.clone()),
                        style,
                        shape,
                        at: Point { x_nm: edit.x_nm.unwrap_or(current.at.x_nm), y_nm: edit.y_nm.unwrap_or(current.at.y_nm) },
                        rotation: edit.rotation.unwrap_or(current.rotation),
                        text: current.text.clone(),
                    };
                    finals.push((id, index, current, label));
                }
                for (_, _, current, label) in &finals {
                    if current.style.contact() && label.style == Style::Bus {
                        let endpoint = WireEndpoint::NetLabel(current.id);
                        if project.wires().iter().any(|wire| wire.endpoints().contains(&endpoint)) {
                            return Err(CommandError::InvalidParams(BUS_WIRE_ENDPOINT_REFUSAL.into()));
                        }
                        if project.named_contact_endpoints().any(|(other, at)| other != endpoint && at == current.at)
                            || project.wires().iter().any(|wire| wire::path_contains_point(&project.wire_path(wire), current.at))
                        {
                            return Err(CommandError::InvalidParams(
                                "a label touching a pin, wire, or another contact cannot become a bus label".into(),
                            ));
                        }
                    }
                }
                let changed = finals.iter().any(|(_, _, current, label)| current != label);
                if !changed {
                    return Ok(None);
                }
                let keep_connected = params["keep_connected"].as_bool().unwrap_or(false);
                let auto_heal = wire::auto_heal(params);
                let mut order: Vec<usize> = (0..finals.len()).collect();
                order.sort_by_key(|&index| finals[index].0);
                for index in order {
                    let (id, _, current, label) = &finals[index];
                    if current.style.contact() && label.style.contact() && keep_connected && current.at != label.at {
                        project = project.dragged_net_label(*id, label.at, label.rotation, revision, auto_heal)?;
                    }
                }
                for (_, index, _, label) in &finals {
                    if project.net_labels[*index] != *label {
                        Arc::make_mut(&mut project.sheet_mut().net_labels)[*index] = label.clone();
                    }
                }
                project.validate_net_labels().map_err(CommandError::InvalidParams)?;
                project.sheet_mut().connectivity = Arc::default();
                Ok(Some(project))
            },
        )
    }

    /// Validate an isolated candidate before publishing one undoable edit. Unknown/foreign
    /// IDs and stale revisions leave state intact; unchanged properties do not advance history.
    /// A marker touching a pin, wire, or another contact cannot become a bus, even if it moves.
    /// With keep_connected, moving captures the old marker's wire/pin contacts before updating
    /// metadata, committing the connected geometry and properties in one undo step.
    pub(crate) fn edit_net_label(&mut self, command: &str, params: &Value) -> Result<(), CommandError> {
        self.check_revision(params)?;
        let mut project = self.open_project()?.clone();
        let index = if command == ADD {
            None
        } else {
            let id = params["id"].as_str().and_then(|s| schematic::wiring::parse_id(s, "net-label-"));
            Some(
                project
                    .net_labels
                    .iter()
                    .position(|l| Some(l.id) == id)
                    .ok_or_else(|| CommandError::NotFound("unknown net label on this sheet".into()))?,
            )
        };
        if command == DELETE {
            if let Some(index) = index {
                let id = Arc::make_mut(&mut project.sheet_mut().net_labels).remove(index).id;
                Arc::make_mut(&mut project.sheet_mut().wires).retain(|w| !w.endpoints.contains(&WireEndpoint::NetLabel(id)));
                project.prune_junctions();
            }
        } else {
            if index.is_none() {
                crate::limits::check("net_labels", MAX_LABELS, project.net_labels.len() + 1).map_err(CommandError::CapExceeded)?;
            }
            let id = match index {
                Some(index) => project.net_labels[index].id,
                None => self.next_object_id()?,
            };
            let style: Style =
                serde_json::from_value(params["style"].clone()).map_err(|_| CommandError::InvalidParams("unknown label style".into()))?;
            let label = Label {
                id,
                name: params["name"].as_str().unwrap_or_default().into(),
                style,
                shape: requested_shape(params, style, index.and_then(|i| project.net_labels[i].shape))?,
                at: Point { x_nm: params["x_nm"].as_i64().unwrap_or_default(), y_nm: params["y_nm"].as_i64().unwrap_or_default() },
                rotation: params["rotation"].as_u64().unwrap_or(0) as u16,
                text: params
                    .get("text")
                    .map(|v| serde_json::from_value(v.clone()))
                    .transpose()
                    .map_err(|e| CommandError::InvalidParams(format!("invalid text appearance: {e}")))?
                    .or_else(|| index.and_then(|i| project.net_labels[i].text.clone())),
            };
            match index {
                Some(index) if project.net_labels[index] == label => return Ok(()),
                Some(index) => {
                    let old = &project.net_labels[index];
                    if old.style.contact() && label.style == Style::Bus {
                        let endpoint = WireEndpoint::NetLabel(old.id);
                        if project.wires().iter().any(|wire| wire.endpoints().contains(&endpoint)) {
                            return Err(CommandError::InvalidParams(BUS_WIRE_ENDPOINT_REFUSAL.into()));
                        }
                        // The named graph links the old anchor to other coincident endpoints
                        // and to every wire route through it, even without a wire endpoint there.
                        if project.named_contact_endpoints().any(|(other, at)| other != endpoint && at == old.at)
                            || project.wires().iter().any(|wire| wire::path_contains_point(&project.wire_path(wire), old.at))
                        {
                            return Err(CommandError::InvalidParams(
                                "a label touching a pin, wire, or another contact cannot become a bus label".into(),
                            ));
                        }
                    }
                    // A bus label holds no contacts, so there is nothing to carry along.
                    let contact = old.style.contact() && label.style.contact();
                    if contact && params["keep_connected"].as_bool().unwrap_or(false) && old.at != label.at {
                        project = project.dragged_net_label(label.id, label.at, label.rotation, self.revision(), wire::auto_heal(params))?;
                    }
                    Arc::make_mut(&mut project.sheet_mut().net_labels)[index] = label;
                }
                None => Arc::make_mut(&mut project.sheet_mut().net_labels).push(label),
            }
            project.validate_net_labels().map_err(CommandError::InvalidParams)?;
        }
        project.sheet_mut().connectivity = Arc::default();
        self.change(project)?;
        Ok(())
    }
}
/// The shape a placed or edited label keeps. An explicit `shape` sets it and `null` clears it.
/// Omitting it keeps the edited label's shape while the label stays global, so callers that do
/// not know about shapes leave them alone; a label that stops being global loses its shape.
/// A shape requested for a local or bus label, or an unknown spelling, is refused.
fn requested_shape(params: &Value, style: Style, existing: Option<Shape>) -> Result<Option<Shape>, CommandError> {
    let shape = match params.get("shape") {
        None => return Ok(existing.filter(|_| style.global())),
        Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_str()
                .and_then(parse_shape)
                .ok_or_else(|| CommandError::InvalidParams("shape must be input, output, bidirectional, tri_state, passive or null".into()))?,
        ),
    };
    if shape.is_some() && !style.global() {
        return Err(CommandError::InvalidParams(SHAPE_NEEDS_GLOBAL.into()));
    }
    Ok(shape)
}
#[cfg(test)]
mod tests;
