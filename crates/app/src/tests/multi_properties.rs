//! Multi-object Properties: differing values show "Mixed", can be overwritten for every selected
//! object, and pulldowns open without marking an option until a shared value is chosen.
use super::{board_tracks::routable, *};
use pcbcraft_chrome::units::{self, Unit};
use pcbcraft_engine::{
    PLACE_SYMBOL, SET_FOOTPRINT_TRANSFORM, SET_SYMBOL_FIELDS,
    board::{
        setup::LayerPurpose,
        zones::{Connection, Options},
    },
    buses, hierarchy, net_labels,
    persistence::encode_documents,
    schematic::{
        GRID_NM as G,
        fields::{Field, Metadata},
    },
    sheet_graphics::{self as engine_graphics, LineStyle, Shape},
    sheet_text,
};

fn type_into(h: &mut Harness<'_, PcbApp>, label: &str, text: &str) {
    click(h, label);
    h.get_by_label(label).type_text(text);
    h.run();
}

/// Apply one engine command at the harness's current revision.
fn apply_engine(h: &mut Harness<'_, PcbApp>, command: &str, mut params: Value) {
    params["expected_revision"] = json!(h.state().session.revision());
    h.state_mut().session.apply(command, &params).unwrap();
}

/// A blank schematic with Properties visible and the side panels out of the way.
fn blank_properties() -> Harness<'static, PcbApp> {
    let mut h = harness();
    h.set_size(egui::vec2(1400., 900.));
    new_project(&mut h);
    h.state_mut().preferences.units = Unit::Mm;
    h.state_mut().properties_open = true;
    h.state_mut().parts.open = false;
    h.state_mut().browser.open = false;
    h.state_mut().views.active.filters_open = false;
    h.run();
    h
}

/// Replace a mixed text area through real keyboard input.
fn type_into_text_area(h: &mut Harness<'_, PcbApp>, label: &str, text: &str) {
    h.get_by_role_and_label(egui::Role::MultilineTextInput, label).click();
    h.run();
    h.get_by_role_and_label(egui::Role::MultilineTextInput, label).type_text(text);
    h.run();
}

/// Three placed resistors: R1 and R2 share value, rotation, Y and footprint-free fields, while
/// R3 differs. Metadata and designator locks give mixed attributes and checkboxes.
fn schematic_fixture() -> (Harness<'static, PcbApp>, Vec<String>) {
    let mut h = harness();
    resistor_at_origin(&mut h);
    for (x_nm, y_nm) in [(25_400_000, 0), (50_800_000, 12_700_000)] {
        let revision = h.state().session.revision();
        h.state_mut().session.apply(PLACE_SYMBOL, &json!({"definition":"resistor","x_nm":x_nm,"y_nm":y_nm,"expected_revision":revision})).unwrap();
    }
    let ids: Vec<String> = h.state().session.project().unwrap().symbols().iter().map(|symbol| symbol.id()).collect();
    let mut first = Metadata::default();
    first.fields.insert("description".into(), Field { name: "Description".into(), value: "One".into() });
    first.attributes.exclude_from_bom = true;
    let mut second = Metadata::default();
    second.fields.insert("description".into(), Field { name: "Description".into(), value: "Two".into() });
    for (index, id) in ids.iter().enumerate() {
        let revision = h.state().session.revision();
        let params = match index {
            0 => json!({"symbol":id,"value":"5.1k","rotation":270,"designator_locked":true,"metadata":first,"expected_revision":revision}),
            1 => json!({"symbol":id,"value":"5.1k","rotation":270,"metadata":second,"expected_revision":revision}),
            _ => json!({"symbol":id,"value":"10k","rotation":0,"expected_revision":revision}),
        };
        h.state_mut().session.apply(SET_SYMBOL_FIELDS, &params).unwrap();
    }
    h.state_mut().preferences.units = Unit::Mm;
    h.state_mut().properties_open = true;
    h.state_mut().parts.open = false;
    h.state_mut().views.active.filters_open = false;
    h.run();
    (h, ids)
}

/// R1 and R2 show "Mixed" for their different reference, X position, description, designator
/// lock and BOM exclusion; common Value, rotation and Y show their shared values. Overwriting
/// several mixed fields and applying distributes them in one undo step while untouched mixed
/// fields keep each component's own value.
#[test]
fn schematic_multi_properties_edit_common_and_mixed_fields() {
    let (mut h, ids) = schematic_fixture();
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.schematic.selection.symbols = ids[..2].iter().cloned().collect();
    h.run();
    assert_eq!(h.get_by_label("Reference").value().as_deref(), Some("Mixed"));
    assert!(h.get_by_label("Reference").accesskit_node().is_disabled(), "unique references stay read-only");
    assert_eq!(h.get_by_label("Value").value().as_deref(), Some("5.1k"));
    assert_eq!(h.get_by_label("Rotation").value().as_deref(), Some("270°"));
    assert_eq!(h.get_by_label("X").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_label("Y").value().as_deref(), Some(units::edit_label(0, Unit::Mm).as_str()));
    assert_eq!(h.get_by_label("Description").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_label("Lock designator").accesskit_node().toggled(), Some(egui::accesskit::Toggled::Mixed));
    assert_eq!(h.get_by_label("Exclude from bill of materials").accesskit_node().toggled(), Some(egui::accesskit::Toggled::Mixed));

    // Focusing the mixed X selects "Mixed" so typing directly replaces it.
    type_into(&mut h, "X", "2.54 mm");
    assert_eq!(h.get_by_label("X").value().as_deref(), Some("2.54 mm"));
    type_into(&mut h, "Description", "Shared");
    h.get_by_label("Exclude from bill of materials").click();
    h.run();

    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().session.revision(), revision + 1);
    assert_eq!(h.state().message, None);
    let project = h.state().session.project().unwrap();
    assert_eq!(project.symbols()[0].position.x_nm, 2_540_000);
    assert_eq!(project.symbols()[1].position.x_nm, 2_540_000);
    assert_eq!((project.symbols()[0].position.y_nm, project.symbols()[1].position.y_nm), (0, 0));
    assert_eq!((project.symbols()[0].turns(), project.symbols()[1].turns()), (3, 3));
    let first = project.component(&project.symbols()[0]).unwrap();
    let second = project.component(&project.symbols()[1]).unwrap();
    assert_eq!((first.value(), second.value()), ("5.1k", "5.1k"));
    assert_ne!(first.reference(), second.reference());
    assert_eq!(first.metadata.fields["description"].value, "Shared");
    assert_eq!(second.metadata.fields["description"].value, "Shared");
    assert!(first.metadata.attributes.exclude_from_bom && second.metadata.attributes.exclude_from_bom);
    assert!(first.designator_locked() && !second.designator_locked(), "untouched mixed lock stays per component");
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// A mixed pulldown shows "Mixed" in its trigger, opens with no option marked, and choosing an
/// option applies that shared value to every selected symbol.
#[test]
fn schematic_multi_rotation_pulldown_renders_mixed_and_applies_to_all() {
    let (mut h, ids) = schematic_fixture();
    h.state_mut().views.active.schematic.selection.symbols = [ids[0].clone(), ids[2].clone()].into();
    h.run();
    assert_eq!(h.get_by_label("Rotation").value().as_deref(), Some("Mixed"));
    h.get_by_label("Rotation").click();
    h.run();
    for angle in ["0°", "90°", "180°", "270°"] {
        if let Some(option) = h.query_by_label(angle) {
            assert_ne!(option.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "mixed rotation must not mark {angle} selected");
        }
    }
    h.get_by_label("90°").click();
    h.run();
    assert_eq!(h.get_by_label("Rotation").value().as_deref(), Some("90°"));
    assert_eq!(h.get_by_label("Value").value().as_deref(), Some("Mixed"));
    h.get_by_label("Value").click();
    h.run();
    h.get_by_label("Value").type_text("1k");
    h.run();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().message, None);
    let project = h.state().session.project().unwrap();
    assert_eq!((project.symbols()[0].turns(), project.symbols()[2].turns()), (1, 1));
    assert_eq!(project.component(&project.symbols()[0]).unwrap().value(), "1k");
    assert_eq!(project.component(&project.symbols()[2]).unwrap().value(), "1k");
}

/// Reset restores the mixed markers without advancing the project or revision.
#[test]
fn schematic_multi_reset_restores_mixed_markers() {
    let (mut h, ids) = schematic_fixture();
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    let revision = h.state().session.revision();
    h.state_mut().views.active.schematic.selection.symbols = ids[..2].iter().cloned().collect();
    h.run();
    type_into(&mut h, "X", "2.54 mm");
    click(&mut h, "Reset changes");
    assert_eq!(h.get_by_label("X").value().as_deref(), Some("Mixed"));
    assert_eq!(h.state().session.revision(), revision);
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// Changing the selection discards an unapplied draft with a notice instead of applying it to
/// different symbols.
#[test]
fn schematic_multi_selection_change_discards_unapplied_draft() {
    let (mut h, ids) = schematic_fixture();
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.schematic.selection.symbols = ids[..2].iter().cloned().collect();
    h.run();
    type_into(&mut h, "X", "2.54 mm");
    let revision = h.state().session.revision();
    h.state_mut().views.active.schematic.selection.symbols = [ids[0].clone()].into();
    h.run();
    assert_eq!(h.state().session.revision(), revision);
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
    assert!(h.state().message.as_ref().is_some_and(|message| message.contains("discarded")), "{:?}", h.state().message);
}

/// Two selected footprints show "Mixed" for differing values. Editing X or Value commits to
/// both; the Side pulldown shows "Mixed", opens unmarked and applies the chosen side to both.
#[test]
fn multi_footprint_properties_render_mixed_and_commit_fields() {
    let mut h = routable();
    h.state_mut().preferences.units = Unit::Mm;
    let ids: Vec<String> = h.state().session.project().unwrap().boards().next().unwrap().footprints().map(|f| f.id.clone()).collect();
    let symbols: Vec<String> = h.state().session.project().unwrap().symbols().iter().map(|s| s.id()).collect();
    let revision = h.state().session.revision();
    h.state_mut().session.apply(SET_SYMBOL_FIELDS, &json!({"symbol":symbols[0],"value":"5.1k","expected_revision":revision})).unwrap();
    let revision = h.state().session.revision();
    h.state_mut().session.apply(SET_SYMBOL_FIELDS, &json!({"symbol":symbols[1],"value":"10k","expected_revision":revision})).unwrap();
    let revision = h.state().session.revision();
    h.state_mut()
        .session
        .apply(
            SET_FOOTPRINT_TRANSFORM,
            &json!({"footprint":ids[1],"x_nm":10_160_000,"y_nm":0,"rotation":90,"side":"back","expected_revision":revision}),
        )
        .unwrap();
    h.state_mut().views.active.board.selection = ids.iter().cloned().collect();
    h.run();
    assert_eq!(h.get_by_label("Value").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_label("X").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_label("Y").value().as_deref(), Some(units::edit_label(0, Unit::Mm).as_str()));
    assert_eq!(h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Rotation").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_label("Side").value().as_deref(), Some("Mixed"));
    assert!(h.query_by_role_and_label(egui::accesskit::Role::TextInput, "Reference").is_none(), "unique references are shown read-only");

    // The mixed Side pulldown opens without marking either option.
    h.get_by_label("Side").click();
    h.run();
    for option in ["Top", "Bottom"] {
        assert_ne!(
            h.get_by_label(option).accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::True),
            "{option} must not be marked selected while mixed"
        );
    }
    h.get_by_label("Bottom").click();
    h.run();
    assert_eq!(h.get_by_label("Side").value().as_deref(), Some("Bottom"));
    assert!(h.state().session.project().unwrap().boards().next().unwrap().footprints().all(|footprint| footprint.bottom));

    type_into(&mut h, "Value", "4.7k");
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(h.state().message, None);
    assert!(h.state().session.project().unwrap().components().all(|component| component.value() == "4.7k"));
    type_into(&mut h, "X", "2 mm");
    h.key_press(Key::Enter);
    h.run();
    let project = h.state().session.project().unwrap();
    assert!(
        project.boards().next().unwrap().footprints().all(|footprint| footprint.position.x_nm == 2_000_000),
        "X commits to every selected footprint"
    );
}

/// Two selected text notes show common height and rotation, and "Mixed" for differing text,
/// alignment and X. Editing the mixed fields and alignment distributes them to both notes in one
/// undo step while untouched values stay per note.
#[test]
fn schematic_multi_text_properties_edit_common_and_mixed_fields() {
    let mut h = blank_properties();
    let sheet = h.state().session.project().unwrap().sheet_target();
    apply_engine(&mut h, sheet_text::ADD, json!({"sheet":sheet.id(),"text":"Alpha","x_nm":0,"y_nm":0}));
    apply_engine(&mut h, sheet_text::ADD, json!({"sheet":sheet.id(),"text":"Beta","x_nm":4 * G,"y_nm":0}));
    let ids: Vec<String> = h.state().session.project().unwrap().texts().iter().map(|text| text.object_id()).collect();
    apply_engine(
        &mut h,
        sheet_text::SET_TEXTS,
        json!({"sheet":sheet.id(),"edits":[
            {"id":ids[0],"height_nm":2_000_000,"rotation":90,"align":"start"},
            {"id":ids[1],"height_nm":2_000_000,"rotation":90,"align":"end"}
        ]}),
    );
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.schematic.selection.texts = ids.iter().cloned().collect();
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::MultilineTextInput, "Text").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Height").value().as_deref(), Some("2 mm"));
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Rotation").value().as_deref(), Some("90°"));
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Alignment").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "X").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Y").value().as_deref(), Some(units::edit_label(0, Unit::Mm).as_str()));

    h.get_by_role_and_label(egui::Role::ComboBox, "Alignment").click();
    h.run();
    for option in ["Start", "Middle", "End"] {
        if let Some(node) = h.query_by_label(option) {
            assert_ne!(node.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "{option} must not be marked while mixed");
        }
    }
    h.get_by_label("End").click();
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Alignment").value().as_deref(), Some("End"));
    type_into_text_area(&mut h, "Text", "Shared note");
    type_into(&mut h, "X", "2.54 mm");
    h.get_by_role_and_label(egui::Role::TextInput, "Height").click();
    h.run();
    clear_name(&mut h);
    h.get_by_role_and_label(egui::Role::TextInput, "Height").type_text("3 mm");
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::MultilineTextInput, "Text").value().as_deref(), Some("Shared note"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Height").value().as_deref(), Some("3 mm"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "X").value().as_deref(), Some("2.54 mm"));
    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().message, None, "Apply changes keeps its reason: {:?}", h.state().message);
    assert_eq!(h.state().session.revision(), revision + 1);
    let project = h.state().session.project().unwrap();
    let texts = project.texts();
    assert_eq!(texts.iter().map(|text| text.text.as_str()).collect::<Vec<_>>(), ["Shared note", "Shared note"]);
    assert_eq!(texts.iter().map(|text| text.height_nm).collect::<Vec<_>>(), [3_000_000, 3_000_000]);
    assert_eq!(texts.iter().map(|text| text.rotation).collect::<Vec<_>>(), [90, 90]);
    assert_eq!(texts.iter().map(|text| text.align).collect::<Vec<_>>(), [pcbcraft_engine::schematic::TextAlign::End; 2]);
    assert_eq!(texts.iter().map(|text| text.at.x_nm).collect::<Vec<_>>(), [2_540_000, 2_540_000]);
    assert_eq!(texts.iter().map(|text| text.at.y_nm).collect::<Vec<_>>(), [0, 0]);
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// Two selected line drawings show common X coordinates and "Mixed" for width, style, Y1 and
/// Y2. A mixed style pulldown opens unmarked, and editing width and Y1 applies to both in one
/// undo step while the untouched mixed Y2 stays per drawing.
#[test]
fn schematic_multi_graphic_properties_edit_common_and_mixed_fields() {
    let mut h = blank_properties();
    let sheet = h.state().session.project().unwrap().sheet_target();
    apply_engine(
        &mut h,
        engine_graphics::ADD,
        json!({"sheet":sheet.id(),"shape":{"kind":"line","points":[{"x_nm":0,"y_nm":0},{"x_nm":4 * G,"y_nm":0}]}}),
    );
    apply_engine(
        &mut h,
        engine_graphics::ADD,
        json!({"sheet":sheet.id(),"shape":{"kind":"line","points":[{"x_nm":0,"y_nm":4 * G},{"x_nm":4 * G,"y_nm":4 * G}]}}),
    );
    let ids: Vec<String> = h.state().session.project().unwrap().graphics().iter().map(|graphic| graphic.object_id()).collect();
    apply_engine(
        &mut h,
        engine_graphics::SET_GRAPHICS,
        json!({"sheet":sheet.id(),"edits":[{"id":ids[1],"stroke_width_nm":250_000,"style":"dotted"}]}),
    );
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.schematic.selection.graphics = ids.iter().cloned().collect();
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Width").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Style").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "X1").value().as_deref(), Some(units::edit_label(0, Unit::Mm).as_str()));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Y1").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "X2").value().as_deref(), Some(units::edit_label(4 * G, Unit::Mm).as_str()));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Y2").value().as_deref(), Some("Mixed"));

    h.get_by_role_and_label(egui::Role::ComboBox, "Style").click();
    h.run();
    for option in ["Solid", "Dashed", "Dotted"] {
        if let Some(node) = h.query_by_label(option) {
            assert_ne!(node.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "{option} must not be marked while mixed");
        }
    }
    h.get_by_label("Dashed").click();
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Style").value().as_deref(), Some("Dashed"));
    type_into(&mut h, "Width", "0.3 mm");
    type_into(&mut h, "Y1", "2 mm");
    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().session.revision(), revision + 1);
    assert_eq!(h.state().message, None);
    let project = h.state().session.project().unwrap();
    let graphics = project.graphics();
    assert!(graphics.iter().all(|graphic| graphic.stroke_width_nm == 300_000 && graphic.style == LineStyle::Dashed));
    assert!(matches!(graphics[0].shape, Shape::Line { ref points } if points[0].y_nm == 2_000_000 && points[1].y_nm == 0));
    assert!(matches!(graphics[1].shape, Shape::Line { ref points } if points[0].y_nm == 2_000_000 && points[1].y_nm == 4 * G));
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// Two selected contact net labels show "Mixed" for name, scope, rotation and position, while
/// the shared net appearance controls stay available below the form. Choosing a common scope,
/// name, rotation and X distributes them in one undo step and keeps each label's own Y.
#[test]
fn schematic_multi_net_label_properties_edit_common_and_mixed_fields() {
    let mut h = blank_properties();
    let sheet = h.state().session.project().unwrap().sheet_target();
    apply_engine(&mut h, net_labels::ADD, json!({"sheet":sheet.id(),"name":"A","style":"local","x_nm":0,"y_nm":0}));
    apply_engine(
        &mut h,
        net_labels::ADD,
        json!({"sheet":sheet.id(),"name":"B","style":"global","shape":"input","x_nm":4 * G,"y_nm":2 * G,"rotation":90}),
    );
    let ids: Vec<String> = h.state().session.project().unwrap().net_labels().iter().map(|label| label.object_id()).collect();
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.schematic.selection.net_labels = ids.iter().cloned().collect();
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Net name").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Scope").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Rotation").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "X").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Y").value().as_deref(), Some("Mixed"));
    assert!(h.query_by_label("Manage net classes…").is_some(), "shared net appearance remains available below net-label fields");
    assert!(h.query_by_label("Wire color").is_some(), "bulk net appearance fields remain available");

    h.get_by_role_and_label(egui::Role::ComboBox, "Scope").click();
    h.run();
    for option in ["Local", "Global", "Bus"] {
        if let Some(node) = h.query_by_label(option) {
            assert_ne!(node.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "{option} must not be marked while mixed");
        }
    }
    h.get_by_label("Local").click();
    h.run();
    h.get_by_role_and_label(egui::Role::ComboBox, "Rotation").click();
    h.run();
    h.get_by_label("270°").click();
    h.run();
    type_into(&mut h, "Net name", "SHARED");
    type_into(&mut h, "X", "2.54 mm");
    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().session.revision(), revision + 1);
    assert_eq!(h.state().message, None);
    let project = h.state().session.project().unwrap();
    let labels = project.net_labels();
    assert!(
        labels
            .iter()
            .all(|label| label.name == "SHARED" && label.style == net_labels::Style::Local && label.rotation == 270 && label.at.x_nm == 2_540_000)
    );
    assert_eq!(labels.iter().map(|label| label.at.y_nm).collect::<Vec<_>>(), [0, 2 * G]);
    assert!(labels.iter().all(|label| label.shape.is_none()), "leaving global scope drops the shape");
    h.run();
    assert!(h.query_by_label("Wire color").is_some(), "net appearance stays available after applying the label form");
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// Two selected vertical buses share their Y coordinates and show "Mixed" for X1 and X2.
/// Overwriting both X coordinates distributes the new position to both buses in one undo step.
#[test]
fn schematic_multi_bus_properties_edit_shared_points() {
    let mut h = blank_properties();
    let sheet = h.state().session.project().unwrap().sheet_target();
    for x_nm in [0, 4 * G] {
        apply_engine(&mut h, buses::DRAW, json!({"sheet":sheet.id(),"points":[{"x_nm":x_nm,"y_nm":0},{"x_nm":x_nm,"y_nm":4 * G}]}));
    }
    let ids: Vec<String> = h.state().session.project().unwrap().buses().iter().map(|bus| bus.object_id()).collect();
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.schematic.selection.buses = ids.iter().cloned().collect();
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "X1").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Y1").value().as_deref(), Some(units::edit_label(0, Unit::Mm).as_str()));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "X2").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Y2").value().as_deref(), Some(units::edit_label(4 * G, Unit::Mm).as_str()));
    type_into(&mut h, "X1", "8 mm");
    type_into(&mut h, "X2", "8 mm");
    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().session.revision(), revision + 1);
    assert_eq!(h.state().message, None);
    let project = h.state().session.project().unwrap();
    assert!(project.buses().iter().all(|bus| bus.points
        == [pcbcraft_engine::schematic::Point { x_nm: 8_000_000, y_nm: 0 }, pcbcraft_engine::schematic::Point { x_nm: 8_000_000, y_nm: 4 * G }]));
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// Two selected bus entries show "Mixed" for spokes on different coordinates and directions.
/// A mixed Direction pulldown opens unmarked, and moving X and turning both commits in one step.
#[test]
fn schematic_multi_bus_entry_properties_edit_common_and_mixed_fields() {
    let mut h = blank_properties();
    let sheet = h.state().session.project().unwrap().sheet_target();
    for (x_nm, y_nm, direction) in [(0, 0, "up_right"), (4 * G, 2 * G, "down_left")] {
        apply_engine(&mut h, buses::PLACE_ENTRY, json!({"sheet":sheet.id(),"x_nm":x_nm,"y_nm":y_nm,"direction":direction}));
    }
    let ids: Vec<String> = h.state().session.project().unwrap().bus_entries().iter().map(|entry| entry.object_id()).collect();
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.schematic.selection.bus_entries = ids.iter().cloned().collect();
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "X").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Y").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Direction").value().as_deref(), Some("Mixed"));
    h.get_by_role_and_label(egui::Role::ComboBox, "Direction").click();
    h.run();
    for option in ["Up right", "Down right", "Down left", "Up left"] {
        if let Some(node) = h.query_by_label(option) {
            assert_ne!(node.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "{option} must not be marked while mixed");
        }
    }
    h.get_by_label("Up left").click();
    h.run();
    type_into(&mut h, "X", "2 mm");
    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().session.revision(), revision + 1);
    assert_eq!(h.state().message, None);
    let project = h.state().session.project().unwrap();
    let entries = project.bus_entries();
    assert!(entries.iter().all(|entry| entry.direction == buses::Direction::UpLeft && entry.at.x_nm == 2_000_000));
    assert_eq!(entries.iter().map(|entry| entry.at.y_nm).collect::<Vec<_>>(), [0, 2 * G]);
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// Two selected sheet symbols share their default width and height while X and Y are "Mixed".
/// A common width and a mixed X overwrite both symbols in one undo step without touching Y.
#[test]
fn schematic_multi_sheet_symbol_properties_edit_common_and_mixed_fields() {
    let mut h = blank_properties();
    let sheet = h.state().session.project().unwrap().sheet_target();
    for (name, x_nm, y_nm) in [("One", 0, 0), ("Two", 20_320_000, 20_320_000)] {
        apply_engine(&mut h, hierarchy::CREATE_CHILD, json!({"sheet":sheet.id(),"name":name,"x_nm":x_nm,"y_nm":y_nm}));
    }
    let project = h.state().session.project().unwrap();
    let ids: Vec<String> = project.sheet_symbols().iter().map(|block| format!("sheet-symbol-{}", block.id)).collect();
    let default_size = project.sheet_symbol_size(&project.sheet_symbols()[0]);
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.schematic.selection.sheets = ids.iter().cloned().collect();
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "X").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Y").value().as_deref(), Some("Mixed"));
    assert_eq!(
        h.get_by_role_and_label(egui::Role::TextInput, "Width").value().as_deref(),
        Some(units::edit_label(default_size.x_nm, Unit::Mm).as_str())
    );
    assert_eq!(
        h.get_by_role_and_label(egui::Role::TextInput, "Height").value().as_deref(),
        Some(units::edit_label(default_size.y_nm, Unit::Mm).as_str())
    );
    h.get_by_role_and_label(egui::Role::TextInput, "Width").click();
    h.run();
    clear_name(&mut h);
    h.get_by_role_and_label(egui::Role::TextInput, "Width").type_text("25 mm");
    h.run();
    type_into(&mut h, "X", "2 mm");
    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().session.revision(), revision + 1);
    assert_eq!(h.state().message, None);
    let project = h.state().session.project().unwrap();
    let blocks = project.sheet_symbols();
    assert_eq!(blocks.iter().map(|block| block.at.x_nm).collect::<Vec<_>>(), [2_000_000, 2_000_000]);
    assert_eq!(blocks.iter().map(|block| block.at.y_nm).collect::<Vec<_>>(), [0, 20_320_000]);
    assert!(blocks.iter().all(|block| {
        let size = project.sheet_symbol_size(block);
        size.x_nm == 25_000_000 && size.y_nm == default_size.y_nm
    }));
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// Two selected hierarchical labels keep unique names read-only while a mixed direction,
/// orientation and X position can be overwritten for both in one undo step.
#[test]
fn schematic_multi_hierarchical_label_properties_edit_common_and_mixed_fields() {
    let mut h = blank_properties();
    let sheet = h.state().session.project().unwrap().sheet_target();
    for (name, direction, x_nm, y_nm) in [("A", "input", 0, 0), ("B", "output", 4 * G, 4 * G)] {
        apply_engine(&mut h, hierarchy::ADD_LABEL, json!({"sheet":sheet.id(),"name":name,"direction":direction,"x_nm":x_nm,"y_nm":y_nm}));
    }
    let ids: Vec<String> = h.state().session.project().unwrap().hierarchical_labels().iter().map(|label| format!("label-{}", label.id)).collect();
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.schematic.selection.hierarchical_labels = ids.iter().cloned().collect();
    h.run();
    let name = h.get_by_role_and_label(egui::Role::TextInput, "Name");
    assert_eq!(name.value().as_deref(), Some("Mixed"));
    assert!(name.accesskit_node().is_disabled(), "unique hierarchical label names stay read-only");
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Direction").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Orientation").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "X").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Y").value().as_deref(), Some("Mixed"));
    h.get_by_role_and_label(egui::Role::ComboBox, "Direction").click();
    h.run();
    h.get_by_label("Output").click();
    h.run();
    h.get_by_role_and_label(egui::Role::ComboBox, "Orientation").click();
    h.run();
    h.get_by_label("Down").click();
    h.run();
    type_into(&mut h, "X", "2 mm");
    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().session.revision(), revision + 1);
    assert_eq!(h.state().message, None);
    let project = h.state().session.project().unwrap();
    let labels = project.hierarchical_labels();
    assert!(labels.iter().all(|label| label.direction == hierarchy::Direction::Output
        && label.orientation() == pcbcraft_engine::schematic::PinOrientation::Down
        && label.at.x_nm == 2_000_000));
    assert_eq!(labels.iter().map(|label| label.name.as_str()).collect::<Vec<_>>(), ["A", "B"]);
    assert_eq!(labels.iter().map(|label| label.at.y_nm).collect::<Vec<_>>(), [0, 4 * G]);
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// Two selected board drawings share their layer, chain and vertex count while their differing
/// stroke widths show "Mixed"; overwriting the width applies to both in one undo step.
#[test]
fn board_multi_drawing_properties_edit_shared_width() {
    let mut h = routable();
    h.state_mut().views.active.board.properties_panel_hidden = false;
    let project = h.state().session.project().unwrap();
    let layer = project.boards().next().unwrap().layers().into_iter().find(|layer| layer.purpose == LayerPurpose::Silkscreen).unwrap().id;
    let layer_name = project.boards().next().unwrap().layers().into_iter().find(|candidate| candidate.id == layer).unwrap().name;
    for (x_nm, width) in [(-8_000_000, 200_000), (8_000_000, 300_000)] {
        apply_engine(
            &mut h,
            pcbcraft_engine::ADD_DRAWING,
            json!({"layer":layer,"points":[{"x_nm":x_nm,"y_nm":-4_000_000},{"x_nm":x_nm,"y_nm":4_000_000}],"closed":false,"stroke_nm":width}),
        );
    }
    let project = h.state().session.project().unwrap();
    let ids: Vec<uuid::Uuid> =
        project.boards().next().unwrap().drawings().into_iter().filter(|drawing| drawing.layer == layer).map(|drawing| drawing.id).collect();
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.board.drawing.select_many(ids.iter().copied().collect());
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Layer").value().as_deref(), Some(layer_name.as_str()));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Chain").value().as_deref(), Some("Open"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Vertices").value().as_deref(), Some("2"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Line width").value().as_deref(), Some("Mixed"));
    type_into(&mut h, "Line width", "0.4 mm");
    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().session.revision(), revision + 1);
    assert_eq!(h.state().message, None);
    assert!(
        h.state()
            .session
            .project()
            .unwrap()
            .boards()
            .next()
            .unwrap()
            .drawings()
            .into_iter()
            .filter(|drawing| ids.contains(&drawing.id))
            .all(|drawing| drawing.stroke_nm == Some(400_000))
    );
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// Two selected zones show common layer settings and "Mixed" for differing priority and
/// connection options. Overwriting both fields commits one shared `pcb.set_zones` edit for
/// every selected zone without changing its geometry.
#[test]
fn board_multi_zone_properties_edit_shared_options() {
    let mut h = routable();
    h.state_mut().views.active.board.properties_panel_hidden = false;
    let (copper_id, copper_name, target) = {
        let project = h.state().session.project().unwrap();
        let board = project.boards().next().unwrap();
        let copper = board.setup().unwrap().layers().iter().find(|layer| layer.purpose == LayerPurpose::Copper).unwrap();
        let nets = project.inspect_net_registry().unwrap();
        (copper.id, copper.name.clone(), json!({"kind":"derived","anchor":nets["nets"][0]["anchor"]}))
    };
    let rectangle = |x: i64| {
        json!([
            {"x_nm":x,"y_nm":0},
            {"x_nm":x + 6_000_000,"y_nm":0},
            {"x_nm":x + 6_000_000,"y_nm":6_000_000},
            {"x_nm":x,"y_nm":6_000_000}
        ])
    };
    apply_engine(
        &mut h,
        pcbcraft_engine::board::zones::ADD_ZONE,
        json!({"layer":copper_id,"points":rectangle(0),"target":target,"options":Options::default()}),
    );
    apply_engine(
        &mut h,
        pcbcraft_engine::board::zones::ADD_ZONE,
        json!({"layer":copper_id,"points":rectangle(10_000_000),"target":target,"options":Options { priority: 2, connection: Connection::Solid, ..Options::default() }}),
    );
    let ids: Vec<uuid::Uuid> = h.state().session.project().unwrap().boards().next().unwrap().zones().iter().map(|zone| zone.id).collect();
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.state_mut().views.active.board.zones.select_many(ids.iter().copied().collect());
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Priority").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Connection").value().as_deref(), Some("Mixed"));
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Fill").value().as_deref(), Some("Solid"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Layers").value().as_deref(), Some(copper_name.as_str()));
    h.get_by_role_and_label(egui::Role::ComboBox, "Connection").click();
    h.run();
    for option in ["Thermal", "Solid", "None"] {
        if let Some(node) = h.query_by_label(option) {
            assert_ne!(node.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "{option} must not be marked while mixed");
        }
    }
    h.get_by_label("Solid").click();
    h.run();
    type_into(&mut h, "Priority", "5");
    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().session.revision(), revision + 1);
    assert_eq!(h.state().message, None);
    let project = h.state().session.project().unwrap();
    assert!(project.boards().next().unwrap().zones().iter().all(|zone| zone.options.priority == 5 && zone.options.connection == Connection::Solid));
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}

/// Two inspected pads share shape, height, angle and copper while differing width shows
/// "Mixed"; overwriting width commits one `pcb.set_pads` edit for both.
#[test]
fn board_multi_pad_properties_edit_shared_geometry() {
    let mut h = routable();
    h.state_mut().preferences.units = Unit::Mm;
    h.state_mut().views.active.board.properties_panel_hidden = false;
    let board = h.state().session.project().unwrap().boards().next().unwrap();
    let board_target = board.target;
    let footprint = board.footprints().next().unwrap().id.clone();
    let mut raised = board.pad_properties(&footprint, "2").unwrap().effective.clone();
    raised.width_nm += 200_000;
    apply_engine(&mut h, pcbcraft_engine::board::padstack::SET_PAD_PROPERTIES, json!({"footprint":footprint,"pad":"2","properties":raised}));
    let board = h.state().session.project().unwrap().boards().next().unwrap();
    let one = board.pad_properties(&footprint, "1").unwrap().effective.clone();
    let inspect = |number: &str| {
        let pad = pcbcraft_engine::board::Pad::parse(&footprint, number).unwrap().on_board(board_target.board);
        pcbcraft_engine::board::correspondence::Source::Pad(pcbcraft_engine::board::correspondence::PadTarget { board: board_target, pad })
    };
    let view = h.state().views.active.id();
    h.state_mut().views.active.filters.pads = true;
    h.state_mut().select_inspection(view, vec![inspect("1"), inspect("2")], "replace").unwrap();
    let before = encode_documents(h.state().session.snapshot().unwrap()).unwrap();
    h.run();
    assert_eq!(h.get_by_role_and_label(egui::Role::ComboBox, "Shape").value().as_deref(), Some("Rounded rectangle"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Width").value().as_deref(), Some("Mixed"));
    assert_eq!(
        h.get_by_role_and_label(egui::Role::TextInput, "Height").value().as_deref(),
        Some(units::edit_label(one.height_nm, Unit::Mm).as_str())
    );
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Angle").value().as_deref(), Some("0"));
    assert_eq!(h.get_by_role_and_label(egui::Role::TextInput, "Copper").value().as_deref(), Some("Component side"));
    type_into(&mut h, "Width", "0.8 mm");
    let revision = h.state().session.revision();
    click(&mut h, "Apply changes");
    assert_eq!(h.state().session.revision(), revision + 1);
    assert_eq!(h.state().message, None);
    let project = h.state().session.project().unwrap();
    let board = project.boards().next().unwrap();
    assert!((1..=2).all(|number| board.pad_properties(&footprint, &number.to_string()).unwrap().effective.width_nm == 800_000));
    h.state_mut().run("edit.undo", &Value::Null);
    h.run();
    assert_eq!(encode_documents(h.state().session.snapshot().unwrap()).unwrap(), before);
}
