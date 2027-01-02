//! Shared mixed-value form state and rendering for editing several same-type objects at once.
use crate::ViewInput;
use pcbcraft_chrome::{
    controls,
    properties::{self as chrome, Mixed, MixedField},
    shell,
    units::{self, Unit},
};
use std::ops::RangeInclusive;

/// A common length shown in the active unit, or mixed when the values differ in nanometres.
pub(crate) fn mixed_length(values: impl IntoIterator<Item = i64>, unit: Unit) -> Mixed<String> {
    let mut values = values.into_iter();
    let Some(first) = values.next() else { return Mixed::differing() };
    if values.all(|value| value == first) { Mixed::common(units::edit_label(first, unit)) } else { Mixed::differing() }
}

/// How a shared field is presented and edited.
#[derive(Clone, Debug)]
pub(crate) enum BulkKind {
    /// Single-line text, parsed by the caller.
    Text,
    /// Multi-line text with its visible row count and character limit.
    TextArea { rows: usize, limit: usize },
    /// Length text shown in the draft's unit and parsed to nanometres on apply.
    Length,
    /// Quarter-turn dropdown.
    Turn,
    /// Dropdown over `(stored key, display label)` options.
    Choice(Vec<(String, String)>),
    /// Indeterminate-capable checkbox.
    Checkbox,
}

/// The typed draft aggregate of one field.
#[derive(Clone, Debug)]
enum BulkValue {
    Text(MixedField<String>),
    Turn(MixedField<u16>),
    Bool(MixedField<bool>),
}

/// One property row in a shared bulk form.
#[derive(Clone, Debug)]
pub(crate) struct BulkField {
    key: String,
    label: String,
    kind: BulkKind,
    value: BulkValue,
    /// Original nanometres for [`BulkKind::Length`], so display-unit changes reformat them.
    original_nm: Option<Vec<i64>>,
    read_only: bool,
    read_only_when_mixed: bool,
    tooltip: Option<String>,
    section: Option<String>,
}

impl BulkField {
    fn text_field(key: impl Into<String>, label: impl Into<String>, kind: BulkKind, values: impl IntoIterator<Item = String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            kind,
            value: BulkValue::Text(MixedField::from_values(values)),
            original_nm: None,
            read_only: false,
            read_only_when_mixed: false,
            tooltip: None,
            section: None,
        }
    }

    /// Editable single-line text.
    pub(crate) fn text(key: impl Into<String>, label: impl Into<String>, values: impl IntoIterator<Item = String>) -> Self {
        Self::text_field(key, label, BulkKind::Text, values)
    }

    /// Editable multi-line text.
    pub(crate) fn text_area(
        key: impl Into<String>,
        label: impl Into<String>,
        values: impl IntoIterator<Item = String>,
        rows: usize,
        limit: usize,
    ) -> Self {
        Self::text_field(key, label, BulkKind::TextArea { rows, limit }, values)
    }

    /// Unit-aware length field.
    pub(crate) fn length(key: impl Into<String>, label: impl Into<String>, values: impl IntoIterator<Item = i64>, unit: Unit) -> Self {
        let values: Vec<i64> = values.into_iter().collect();
        let original = mixed_length(values.iter().copied(), unit);
        Self {
            key: key.into(),
            label: label.into(),
            kind: BulkKind::Length,
            value: BulkValue::Text(MixedField::new(original)),
            original_nm: Some(values),
            read_only: false,
            read_only_when_mixed: false,
            tooltip: None,
            section: None,
        }
    }

    /// Quarter-turn rotation field.
    pub(crate) fn turn(key: impl Into<String>, label: impl Into<String>, values: impl IntoIterator<Item = u16>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            kind: BulkKind::Turn,
            value: BulkValue::Turn(MixedField::from_values(values)),
            original_nm: None,
            read_only: false,
            read_only_when_mixed: false,
            tooltip: None,
            section: None,
        }
    }

    /// Dropdown whose stored values are option keys.
    pub(crate) fn choice(
        key: impl Into<String>,
        label: impl Into<String>,
        values: impl IntoIterator<Item = String>,
        options: &[(&str, &str)],
    ) -> Self {
        let options = options.iter().map(|(key, label)| ((*key).to_owned(), (*label).to_owned())).collect();
        Self::text_field(key, label, BulkKind::Choice(options), values)
    }

    /// Shared boolean checkbox.
    pub(crate) fn checkbox(key: impl Into<String>, label: impl Into<String>, values: impl IntoIterator<Item = bool>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            kind: BulkKind::Checkbox,
            value: BulkValue::Bool(MixedField::from_values(values)),
            original_nm: None,
            read_only: false,
            read_only_when_mixed: false,
            tooltip: None,
            section: None,
        }
    }

    /// Keep a text field editable only when its value is common; a mixed value shows disabled
    /// `Mixed` with the tooltip explaining why.
    pub(crate) fn read_only_when_mixed(mut self) -> Self {
        self.read_only_when_mixed = true;
        self
    }

    /// Show this property as a disabled value, even when every selected object agrees.
    pub(crate) fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Attach hover help to the field.
    pub(crate) fn tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// Place this field in a titled group with the contiguous fields sharing its section.
    pub(crate) fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    /// Whether the draft differs from the loaded aggregate.
    pub(crate) fn changed(&self) -> bool {
        match &self.value {
            BulkValue::Text(field) => field.changed(),
            BulkValue::Turn(field) => field.changed(),
            BulkValue::Bool(field) => field.changed(),
        }
    }

    /// Return the draft to the loaded aggregate.
    pub(crate) fn reset(&mut self) {
        match &mut self.value {
            BulkValue::Text(field) => field.reset(),
            BulkValue::Turn(field) => field.reset(),
            BulkValue::Bool(field) => field.reset(),
        }
    }

    /// Reformat a length field when the display unit changes without losing invalid input.
    fn set_units(&mut self, from: Unit, to: Unit) {
        let (BulkKind::Length, Some(values), BulkValue::Text(field)) = (&self.kind, &self.original_nm, &mut self.value) else { return };
        if !field.changed() {
            *field = MixedField::new(mixed_length(values.iter().copied(), to));
        } else if let Some(text) = field.value().as_common()
            && let Ok(nm) = units::parse_length(text, from)
        {
            field.value_mut().set(units::edit_label(nm, to));
        }
    }

    fn is_mixed(&self) -> bool {
        match &self.value {
            BulkValue::Text(field) => field.value().is_mixed(),
            BulkValue::Turn(field) => field.value().is_mixed(),
            BulkValue::Bool(field) => field.value().is_mixed(),
        }
    }

    fn draft_text(&self) -> Option<&str> {
        match &self.value {
            BulkValue::Text(field) => field.value().as_common().map(String::as_str),
            _ => None,
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, scope: &str) -> egui::Response {
        let handle = format!("{scope}:{}", self.key);
        let mixed = self.is_mixed();
        let read_only = self.read_only || (self.read_only_when_mixed && mixed);
        let tooltip = self.tooltip.clone();
        match (&mut self.kind, &mut self.value) {
            (BulkKind::Text, BulkValue::Text(field)) | (BulkKind::Length, BulkValue::Text(field)) => {
                if read_only {
                    let response = ui.add_enabled_ui(false, |ui| chrome::named_mixed_text(ui, &self.label, field.value_mut(), handle)).inner;
                    if let Some(tooltip) = tooltip { response.on_disabled_hover_text(tooltip) } else { response }
                } else {
                    let response = chrome::named_mixed_text(ui, &self.label, field.value_mut(), handle);
                    if let Some(tooltip) = tooltip { response.on_hover_text(tooltip) } else { response }
                }
            }
            (BulkKind::TextArea { rows, limit }, BulkValue::Text(field)) => {
                if read_only {
                    ui.add_enabled_ui(false, |ui| chrome::named_mixed_text_area(ui, &self.label, field.value_mut(), handle, *rows, *limit)).inner
                } else {
                    chrome::named_mixed_text_area(ui, &self.label, field.value_mut(), handle, *rows, *limit)
                }
            }
            (BulkKind::Choice(options), BulkValue::Text(field)) => {
                let choices: Vec<(&str, String)> = options.iter().map(|(key, label)| (key.as_str(), label.clone())).collect();
                let response = chrome::named_mixed_choice(ui, &self.label, (scope, self.key.as_str()), field.value_mut(), &choices, &handle);
                if let Some(tooltip) = tooltip { response.on_hover_text(tooltip) } else { response }
            }
            (BulkKind::Turn, BulkValue::Turn(field)) => chrome::named_mixed_rotation(ui, field.value_mut(), &handle),
            (BulkKind::Checkbox, BulkValue::Bool(field)) => {
                let response = chrome::named_mixed_checkbox(ui, &self.label, field.value_mut(), handle);
                if let Some(tooltip) = tooltip { response.on_hover_text(tooltip) } else { response }
            }
            _ => ui.label(""),
        }
    }
}

/// Shared state for a multi-object Properties form: selection identity, mixed fields, units and
/// the last refusal. Object modules build fields and turn changed drafts into their command.
#[derive(Clone, Debug)]
pub(crate) struct BulkDraft {
    source: ViewInput,
    selection: Vec<String>,
    fields: Vec<BulkField>,
    units: Unit,
    error: Option<String>,
}

impl BulkDraft {
    /// Create a draft bound to one source and sorted object-ID selection.
    pub(crate) fn new(source: ViewInput, selection: Vec<String>, units: Unit, fields: Vec<BulkField>) -> Self {
        Self { source, selection, fields, units, error: None }
    }

    /// The captured view input and revision.
    pub(crate) fn source(&self) -> ViewInput {
        self.source
    }

    /// The display unit used by length fields and parsing.
    pub(crate) fn units(&self) -> Unit {
        self.units
    }

    /// Whether this draft still belongs to the exact source and selection.
    pub(crate) fn matches(&self, source: ViewInput, selection: &[String]) -> bool {
        self.source == source && self.selection == selection
    }

    /// Whether any field holds an unapplied change.
    pub(crate) fn changed(&self) -> bool {
        self.fields.iter().any(BulkField::changed)
    }

    /// Discard every draft value and return to the loaded aggregates.
    pub(crate) fn reset(&mut self) {
        for field in &mut self.fields {
            field.reset();
        }
        self.error = None;
    }

    /// Reformat length drafts when the display unit changes.
    pub(crate) fn set_units(&mut self, unit: Unit) {
        if self.units == unit {
            return;
        }
        for field in &mut self.fields {
            field.set_units(self.units, unit);
        }
        self.units = unit;
    }

    /// Keep a refusal visible without discarding the draft.
    pub(crate) fn refuse(&mut self, error: String) {
        self.error = Some(error);
    }

    fn field(&self, key: &str) -> Option<&BulkField> {
        self.fields.iter().find(|field| field.key == key)
    }

    fn changed_field(&self, key: &str, label: &str) -> Result<Option<&BulkField>, String> {
        let field = self.field(key).ok_or_else(|| format!("Missing property {key}."))?;
        if !field.changed() {
            return Ok(None);
        }
        if field.is_mixed() {
            return Err(format!("{label}: enter a value or reset the field."));
        }
        Ok(Some(field))
    }

    /// A changed text value, or `None` when untouched.
    pub(crate) fn text_change(&self, key: &str, label: &str) -> Result<Option<String>, String> {
        Ok(self.changed_field(key, label)?.and_then(|field| field.draft_text().map(str::to_owned)))
    }

    /// A changed choice key, or `None` when untouched.
    pub(crate) fn choice_change(&self, key: &str, label: &str) -> Result<Option<String>, String> {
        self.text_change(key, label)
    }

    /// A changed unit-aware length parsed to nanometres and checked against `range`.
    pub(crate) fn length_change(&self, key: &str, label: &str, range: RangeInclusive<i64>) -> Result<Option<i64>, String> {
        let Some(text) = self.text_change(key, label)? else { return Ok(None) };
        let nm = units::parse_length(&text, self.units).map_err(|error| format!("{label}: {error}"))?;
        if !range.contains(&nm) {
            return Err(format!("{label}: enter {} to {}", units::label(*range.start(), self.units), units::label(*range.end(), self.units)));
        }
        Ok(Some(nm))
    }

    /// A changed quarter-turn rotation, or `None` when untouched.
    pub(crate) fn turn_change(&self, key: &str) -> Result<Option<u16>, String> {
        let Some(field) = self.changed_field(key, "Rotation")? else { return Ok(None) };
        match &field.value {
            BulkValue::Turn(value) => Ok(value.value().as_common().copied()),
            _ => Err("Rotation: reset the field.".into()),
        }
    }

    /// A changed boolean, or `None` when untouched.
    pub(crate) fn bool_change(&self, key: &str, label: &str) -> Result<Option<bool>, String> {
        let Some(field) = self.changed_field(key, label)? else { return Ok(None) };
        match &field.value {
            BulkValue::Bool(value) => Ok(value.value().as_common().copied()),
            _ => Err(format!("{label}: reset the field.")),
        }
    }

    fn render_fields(&mut self, ui: &mut egui::Ui, scope: &str) {
        let mut index = 0;
        while index < self.fields.len() {
            if let Some(section) = self.fields[index].section.clone() {
                let end = self.fields[index..]
                    .iter()
                    .position(|field| field.section.as_deref() != Some(section.as_str()))
                    .map_or(self.fields.len(), |offset| index + offset);
                chrome::group(ui, &section, |ui| {
                    for field in &mut self.fields[index..end] {
                        field.show(ui, scope);
                    }
                });
                index = end;
            } else {
                self.fields[index].show(ui, scope);
                index += 1;
            }
        }
    }

    /// Draw the shared form in a bounded scroll area, with optional type-specific controls drawn
    /// below the shared fields in the same scroll area, such as net appearance for selected net
    /// labels. Returns whether Apply was clicked; refusals stay in the draft for the next frame.
    pub(crate) fn show_with(
        &mut self,
        ui: &mut egui::Ui,
        heading: &str,
        scope: &str,
        enabled: bool,
        max_height: f32,
        extra: impl FnOnce(&mut egui::Ui),
    ) -> bool {
        chrome::inspector_body(ui);
        chrome::identity(ui, heading, "");
        if !enabled {
            return false;
        }
        egui::ScrollArea::vertical()
            .id_salt(("bulk_properties", scope))
            .max_height(max_height)
            .show(ui, |ui| {
                if let Some(error) = &self.error {
                    ui.label(shell::error(error.as_str()));
                }
                let apply = chrome::label_column(ui, ui.available_width() * 0.45, |ui| {
                    self.render_fields(ui, scope);
                    if self.changed() {
                        ui.add_space(pcbcraft_chrome::Tokens::get().space_8);
                        let mut apply = false;
                        let mut reset = false;
                        ui.horizontal(|ui| {
                            apply = controls::named_button(ui, true, "Apply changes", format!("{scope}:apply")).clicked();
                            reset = controls::named_button(ui, true, "Reset changes", format!("{scope}:reset")).clicked();
                        });
                        if reset {
                            self.reset();
                        }
                        apply
                    } else {
                        false
                    }
                });
                extra(ui);
                apply
            })
            .inner
    }
}
