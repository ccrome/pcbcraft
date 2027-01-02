//! Shared mixed-value fields for editing several selected objects as one property form.
use super::{escape_pending, label_cell, release_after_escape};
use egui::{Response, Ui};

/// A value shared by a selection, or `None` when the selected objects differ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mixed<T> {
    value: Option<T>,
}

impl<T> Mixed<T> {
    /// A value that differs across the selection; property fields render it as `Mixed`.
    pub const fn differing() -> Self {
        Self { value: None }
    }

    /// A value shared by every selected object.
    pub const fn common(value: T) -> Self {
        Self { value: Some(value) }
    }

    /// The common value, or `None` when the selection is mixed.
    pub fn as_common(&self) -> Option<&T> {
        self.value.as_ref()
    }

    /// Whether the selected objects have different values for this property.
    pub fn is_mixed(&self) -> bool {
        self.value.is_none()
    }

    /// Replace the aggregate with one value shared by every selected object.
    pub fn set(&mut self, value: T) {
        self.value = Some(value);
    }

    /// Return to the mixed state, preserving each selected object's value.
    pub fn clear(&mut self) {
        self.value = None;
    }

    /// Consume the aggregate and return its common value, if any.
    pub fn into_common(self) -> Option<T> {
        self.value
    }
}

impl<T: PartialEq> Mixed<T> {
    /// Aggregate the values of a nonempty selection. An empty selection is mixed because it has
    /// no common value to display.
    pub fn from_values(values: impl IntoIterator<Item = T>) -> Self {
        let mut values = values.into_iter();
        let Some(first) = values.next() else {
            return Self::differing();
        };
        if values.all(|value| value == first) { Self::common(first) } else { Self::differing() }
    }
}

/// A selection-wide property that remembers its original aggregate and the editable draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixedField<T> {
    original: Mixed<T>,
    draft: Mixed<T>,
}

impl<T> MixedField<T> {
    /// The aggregate as loaded from the selected objects.
    pub fn original(&self) -> &Mixed<T> {
        &self.original
    }

    /// The current aggregate after any user input.
    pub fn value(&self) -> &Mixed<T> {
        &self.draft
    }

    /// Edit the current aggregate from a shared property control.
    pub fn value_mut(&mut self) -> &mut Mixed<T> {
        &mut self.draft
    }
}

impl<T: Clone> MixedField<T> {
    /// Create a field whose draft and original start at the same aggregate.
    pub fn new(value: Mixed<T>) -> Self {
        Self { original: value.clone(), draft: value }
    }

    /// Return the draft to the aggregate loaded from the selection.
    pub fn reset(&mut self) {
        self.draft = self.original.clone();
    }
}

impl<T: Clone + PartialEq> MixedField<T> {
    /// Create an editable field from the selected objects' values.
    pub fn from_values(values: impl IntoIterator<Item = T>) -> Self {
        Self::new(Mixed::from_values(values))
    }

    /// Whether the user changed the aggregate in a way that must be written to every object.
    pub fn changed(&self) -> bool {
        self.draft != self.original
    }
}

/// A labelled text field for a mixed property. Mixed values show `Mixed`; focusing selects the
/// marker so typing replaces it, and the new value then applies to every selected object.
/// Leaving the field unchanged preserves the mixed state.
pub fn named_mixed_text(ui: &mut Ui, label: &str, value: &mut Mixed<String>, handle: impl Into<String>) -> Response {
    let handle = handle.into();
    let mixed = value.is_mixed();
    let mut shown = value.as_common().cloned().unwrap_or_else(|| "Mixed".to_owned());
    let response = ui
        .horizontal(|ui| {
            let label_response = label_cell(ui, label);
            let response = crate::controls::text(ui, &mut shown).labelled_by(label_response.id);
            crate::automation::publish(ui, &response, format!("field:{label}"));
            response
        })
        .inner;
    if response.gained_focus() && mixed {
        let mut state = egui::TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::select_all_str("Mixed")));
        state.store(ui.ctx(), response.id);
    }
    if response.changed() {
        if mixed && shown == "Mixed" {
            value.clear();
        } else {
            value.set(shown);
        }
    }
    crate::automation::publish(ui, &response, handle);
    response
}

/// A labelled multi-line text area for a mixed property. Mixed values show `Mixed`; focusing
/// selects the marker so typing replaces it, and the new value then applies to every selected
/// object. Leaving the field unchanged preserves the mixed state.
pub fn named_mixed_text_area(ui: &mut Ui, label: &str, value: &mut Mixed<String>, handle: impl Into<String>, rows: usize, limit: usize) -> Response {
    let handle = handle.into();
    let mixed = value.is_mixed();
    let id = ui.make_persistent_id(("named_mixed_text_area", label, handle.as_str()));
    let mut shown = value.as_common().cloned().unwrap_or_else(|| "Mixed".to_owned());
    let response = ui
        .horizontal_top(|ui| {
            let label_response = label_cell(ui, label);
            let response = crate::controls::text_area(ui, label, id, &mut shown, rows, limit).labelled_by(label_response.id);
            crate::automation::publish(ui, &response, format!("field:{label}"));
            response
        })
        .inner;
    if response.gained_focus() && mixed {
        let mut state = egui::TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::select_all_str("Mixed")));
        state.store(ui.ctx(), response.id);
    }
    if response.changed() {
        if mixed && shown == "Mixed" {
            value.clear();
        } else {
            value.set(shown);
        }
    }
    crate::automation::publish(ui, &response, handle);
    response
}

/// A labelled dropdown for a mixed property. Mixed values show `Mixed` in the trigger; opening the
/// dropdown lists the ordinary options without marking one selected, and choosing an option
/// makes it common to every selected object.
pub fn named_mixed_choice(
    ui: &mut Ui,
    label: &str,
    id: impl egui::AsIdSalt,
    value: &mut Mixed<String>,
    options: &[(&str, String)],
    handle: &str,
) -> Response {
    let mut picked = None;
    let response = ui
        .horizontal(|ui| {
            let label = label_cell(ui, label);
            let selected = value
                .as_common()
                .and_then(|current| options.iter().find(|(key, _)| key == &current.as_str()).map(|(_, text)| text.clone()))
                .unwrap_or_else(|| "Mixed".to_owned());
            let escape = escape_pending(ui);
            let response = solidcraft_ui_kit::dropdown_menu(ui, id, &selected, |ui| {
                for (key, text) in options {
                    let marked = value.as_common().is_some_and(|current| current.as_str() == *key);
                    let option = ui.selectable_label(marked, text);
                    crate::automation::publish(ui, &option, format!("{handle}:{key}"));
                    if option.clicked() {
                        picked = Some((*key).to_owned());
                    }
                }
            });
            release_after_escape(ui, &response, escape);
            crate::shell::keep_dropdown_above(ui, &response);
            crate::automation::publish(ui, &response, handle);
            response.labelled_by(label.id)
        })
        .inner;
    if let Some(key) = picked {
        value.set(key);
    }
    response
}

/// A quarter-turn dropdown for a mixed symbol rotation. Mixed values show `Mixed` and no angle is
/// marked until the user chooses the angle shared by every selected object.
pub fn named_mixed_rotation(ui: &mut Ui, degrees: &mut Mixed<u16>, handle: &str) -> Response {
    let mut picked = None;
    let response = ui
        .horizontal(|ui| {
            let label = label_cell(ui, "Rotation");
            let selected = degrees.as_common().map_or_else(|| "Mixed".to_owned(), |degrees| format!("{degrees}°"));
            let escape = escape_pending(ui);
            let response = solidcraft_ui_kit::dropdown_menu(ui, "property_rotation", &selected, |ui| {
                for rotation in [0, 90, 180, 270] {
                    let marked = degrees.as_common() == Some(&rotation);
                    let option = ui.selectable_label(marked, format!("{rotation}°"));
                    crate::automation::publish(ui, &option, format!("{handle}:{rotation}"));
                    if option.clicked() {
                        picked = Some(rotation);
                    }
                }
            });
            release_after_escape(ui, &response, escape);
            crate::shell::keep_dropdown_above(ui, &response);
            crate::automation::publish(ui, &response, handle);
            response.labelled_by(label.id)
        })
        .inner;
    if let Some(rotation) = picked {
        degrees.set(rotation);
    }
    response
}

/// A checkbox for a mixed boolean. Mixed values use the shared indeterminate checkbox and
/// activate to checked; a click then applies the resulting state to every selected object.
pub fn named_mixed_checkbox(ui: &mut Ui, label: &str, value: &mut Mixed<bool>, handle: impl Into<String>) -> Response {
    let mut checked = value.as_common().copied().unwrap_or(false);
    let response = solidcraft_ui_kit::checkbox_indeterminate(ui, label, &mut checked, value.is_mixed());
    if response.changed() {
        value.set(checked);
    }
    crate::automation::publish(ui, &response, handle);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_fields_distinguish_common_different_and_reset_values() {
        let mut field = MixedField::<String>::from_values(["5.1k".into(), "5.1k".into()]);
        assert_eq!(field.value().as_common().map(String::as_str), Some("5.1k"));
        assert!(!field.changed());
        field.value_mut().set("10k".into());
        assert!(field.changed());
        field.reset();
        assert_eq!(field.value().as_common().map(String::as_str), Some("5.1k"));

        let mut field = MixedField::<String>::from_values(["R1".into(), "R2".into()]);
        assert!(field.value().is_mixed());
        assert!(!field.changed());
        field.value_mut().set("R3".into());
        assert!(field.changed());
        assert_eq!(field.value().as_common().map(String::as_str), Some("R3"));
        field.reset();
        assert!(field.value().is_mixed());
        assert!(!field.changed());
    }

    #[test]
    fn empty_selection_has_no_common_value() {
        assert!(Mixed::<u16>::from_values([]).is_mixed());
        assert_eq!(Mixed::from_values([270]).as_common(), Some(&270));
        assert_eq!(Mixed::from_values([270, 270]).as_common(), Some(&270));
        assert!(Mixed::from_values([0, 270]).is_mixed());
    }
}
