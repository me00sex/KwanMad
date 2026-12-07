#![cfg(windows)]

use std::collections::HashSet;

use co_gui::{dispatch, GuiValue, BUILTINS, WIDGETS};

fn call(name: &str, args: &[GuiValue]) -> Result<GuiValue, String> {
    dispatch(name, args)
}

fn int(name: &str, args: &[GuiValue]) -> i64 {
    match call(name, args) {
        Ok(GuiValue::Int(value)) => value,
        other => panic!("{name}{args:?} did not return an int: {other:?}"),
    }
}

fn set(id: i64, property: &str, value: GuiValue) {
    call(
        "gui_set",
        &[GuiValue::Int(id), GuiValue::Str(property.into()), value],
    )
    .unwrap_or_else(|err| panic!("set {property}: {err}"));
}

fn get(id: i64, property: &str) -> GuiValue {
    call(
        "gui_get",
        &[GuiValue::Int(id), GuiValue::Str(property.into())],
    )
    .unwrap_or_else(|err| panic!("get {property}: {err}"))
}

fn add(id: i64, value: &str) -> i64 {
    int(
        "gui_add_item",
        &[GuiValue::Int(id), GuiValue::Str(value.into())],
    )
}

fn create(window: i64, kind: &str) -> i64 {
    int(
        "gui_create",
        &[
            GuiValue::Int(window),
            GuiValue::Str(kind.into()),
            GuiValue::Str(kind.into()),
            GuiValue::Int(0),
            GuiValue::Int(0),
            GuiValue::Int(120),
            GuiValue::Int(32),
        ],
    )
}

#[test]
fn builtin_registry_is_consistent() {
    let mut names = HashSet::new();
    for &(name, arity, params) in BUILTINS {
        assert!(names.insert(name), "duplicate builtin {name}");
        assert_eq!(co_gui::arity(name), Some(arity));
        assert_eq!(co_gui::parameters(name), Some(params));
        assert_eq!(
            params.matches(',').count() + usize::from(!params.is_empty()),
            arity,
            "parameter list for {name} must match its arity"
        );
        assert!(co_gui::is_gui_builtin(name));
    }
}

#[test]
fn every_registered_widget_can_be_created() {
    let window = int(
        "gui_window_ex",
        &[
            GuiValue::Str("co-gui smoke".into()),
            GuiValue::Int(640),
            GuiValue::Int(480),
            GuiValue::Bool(false),
            GuiValue::Bool(false),
        ],
    );
    for kind in WIDGETS.iter().copied().filter(|kind| *kind != "window") {
        let result = call(
            "gui_create",
            &[
                GuiValue::Int(window),
                GuiValue::Str(kind.into()),
                GuiValue::Str(String::new()),
                GuiValue::Int(0),
                GuiValue::Int(0),
                GuiValue::Int(120),
                GuiValue::Int(32),
            ],
        );
        let id = match result {
            Ok(GuiValue::Int(id)) => id,
            other => panic!("could not create `{kind}`: {other:?}"),
        };
        assert_eq!(get(id, "kind"), GuiValue::Str(kind.into()), "{kind}");
        assert!(matches!(get(id, "parent"), GuiValue::Int(parent) if parent == window));
    }
    let err = call(
        "gui_create",
        &[
            GuiValue::Int(window),
            GuiValue::Str("not-a-widget".into()),
            GuiValue::Str(String::new()),
            GuiValue::Int(0),
            GuiValue::Int(0),
            GuiValue::Int(10),
            GuiValue::Int(10),
        ],
    );
    assert!(err.is_err(), "unknown widget kinds must be rejected");
    call("gui_destroy", &[GuiValue::Int(window)]).unwrap();
}

#[test]
fn date_widget_value_round_trips_as_epoch_seconds() {
    let window = int(
        "gui_window_ex",
        &[
            GuiValue::Str("co-gui date".into()),
            GuiValue::Int(400),
            GuiValue::Int(240),
            GuiValue::Bool(false),
            GuiValue::Bool(false),
        ],
    );
    let date = create(window, "date");
    // 2023-11-14T22:13:20Z
    set(date, "value", GuiValue::Int(1_700_000_000));
    assert_eq!(get(date, "value"), GuiValue::Int(1_700_000_000));
    call("gui_destroy", &[GuiValue::Int(window)]).unwrap();
}

#[test]
fn widget_properties_round_trip() {
    let window = int(
        "gui_window_ex",
        &[
            GuiValue::Str("co-gui properties".into()),
            GuiValue::Int(640),
            GuiValue::Int(480),
            GuiValue::Bool(false),
            GuiValue::Bool(false),
        ],
    );

    let edit = create(window, "edit");
    set(edit, "text", GuiValue::Str("hello".into()));
    assert_eq!(get(edit, "text"), GuiValue::Str("hello".into()));
    assert_eq!(get(edit, "enabled"), GuiValue::Bool(true));
    set(edit, "enabled", GuiValue::Bool(false));
    assert_eq!(get(edit, "enabled"), GuiValue::Bool(false));

    let check = create(window, "checkbox");
    set(check, "checked", GuiValue::Bool(true));
    assert_eq!(get(check, "checked"), GuiValue::Bool(true));
    assert_eq!(get(check, "value"), GuiValue::Bool(true));
    set(check, "value", GuiValue::Int(0));
    assert_eq!(get(check, "checked"), GuiValue::Bool(false));

    let progress = create(window, "progress");
    set(progress, "min", GuiValue::Int(10));
    set(progress, "max", GuiValue::Int(20));
    set(progress, "value", GuiValue::Int(15));
    assert_eq!(get(progress, "min"), GuiValue::Int(10));
    assert_eq!(get(progress, "max"), GuiValue::Int(20));
    assert_eq!(get(progress, "value"), GuiValue::Int(15));

    let combo = create(window, "combobox");
    set(combo, "items", GuiValue::Str("one|two|three".into()));
    assert_eq!(get(combo, "count"), GuiValue::Int(3));
    set(combo, "selection", GuiValue::Int(1));
    assert_eq!(get(combo, "selected"), GuiValue::Int(1));
    assert_eq!(get(combo, "selected_text"), GuiValue::Str("two".into()));

    let list = create(window, "listbox");
    set(list, "items", GuiValue::Str("a|b".into()));
    add(list, "c");
    assert_eq!(get(list, "count"), GuiValue::Int(3));
    set(list, "selected", GuiValue::Int(2));
    assert_eq!(get(list, "selected_text"), GuiValue::Str("c".into()));
    call("gui_clear", &[GuiValue::Int(list)]).unwrap();
    assert_eq!(get(list, "count"), GuiValue::Int(0));

    let table = create(window, "listview");
    add(table, "first");
    add(table, "second");
    int(
        "gui_insert",
        &[
            GuiValue::Int(table),
            GuiValue::Int(0),
            GuiValue::Str("zeroth".into()),
        ],
    );
    assert_eq!(get(table, "count"), GuiValue::Int(3));
    let GuiValue::List(items) = get(table, "items") else {
        panic!("listview items are not a list");
    };
    assert_eq!(
        items,
        vec![
            GuiValue::Str("zeroth".into()),
            GuiValue::Str("first".into()),
            GuiValue::Str("second".into())
        ]
    );

    let tabs = create(window, "tab");
    add(tabs, "one");
    add(tabs, "two");
    set(tabs, "selection", GuiValue::Int(1));
    assert_eq!(get(tabs, "selected_text"), GuiValue::Str("two".into()));

    let status = create(window, "statusbar");
    set(status, "parts", GuiValue::Str("left|right".into()));

    call("gui_destroy", &[GuiValue::Int(window)]).unwrap();
}

#[test]
fn selection_clear_and_range_validation() {
    let window = int(
        "gui_window_ex",
        &[
            GuiValue::Str("co-gui validation".into()),
            GuiValue::Int(400),
            GuiValue::Int(240),
            GuiValue::Bool(false),
            GuiValue::Bool(false),
        ],
    );

    for kind in ["combobox", "listbox", "tab"] {
        let control = create(window, kind);
        for item in ["one", "two", "three"] {
            add(control, item);
        }
        set(control, "selected", GuiValue::Int(2));
        assert_eq!(get(control, "selected"), GuiValue::Int(2), "{kind}");
        set(control, "selected", GuiValue::Int(-1));
        assert_eq!(get(control, "selected"), GuiValue::Int(-1), "{kind}");
        assert_eq!(
            get(control, "selected_text"),
            GuiValue::Str(String::new()),
            "{kind}"
        );
    }

    let list = create(window, "listbox");
    add(list, "a");
    set(list, "selected", GuiValue::Int(0));
    assert_eq!(get(list, "selected"), GuiValue::Int(0));
    let err = call(
        "gui_set",
        &[
            GuiValue::Int(list),
            GuiValue::Str("selected".into()),
            GuiValue::Int(-2),
        ],
    );
    assert!(err.is_err(), "selection below -1 must be rejected");

    let slider = create(window, "slider");
    set(slider, "min", GuiValue::Int(-50));
    set(slider, "max", GuiValue::Int(50));
    assert_eq!(get(slider, "min"), GuiValue::Int(-50));
    assert_eq!(get(slider, "max"), GuiValue::Int(50));
    let err = call(
        "gui_set",
        &[
            GuiValue::Int(slider),
            GuiValue::Str("min".into()),
            GuiValue::Int(100),
        ],
    );
    assert!(err.is_err(), "min above max must be rejected");

    let table = create(window, "listview");
    add(table, "a");
    set(table, "selected", GuiValue::Int(0));
    assert_eq!(get(table, "selected"), GuiValue::Int(0));
    set(table, "selected", GuiValue::Int(-1));
    assert_eq!(get(table, "selected"), GuiValue::Int(-1));

    let label = create(window, "label");
    let err = call(
        "gui_set",
        &[
            GuiValue::Int(label),
            GuiValue::Str("readonly".into()),
            GuiValue::Bool(true),
        ],
    );
    assert!(err.is_err(), "readonly is not a label property");
    let edit = create(window, "readonly");
    set(edit, "readonly", GuiValue::Bool(true));
    set(edit, "max_length", GuiValue::Int(12));

    call("gui_destroy", &[GuiValue::Int(window)]).unwrap();
}

#[test]
fn header_and_rebar_items_round_trip() {
    let window = int(
        "gui_window_ex",
        &[
            GuiValue::Str("co-gui bars".into()),
            GuiValue::Int(640),
            GuiValue::Int(480),
            GuiValue::Bool(false),
            GuiValue::Bool(false),
        ],
    );
    for kind in ["header", "rebar"] {
        let bar = create(window, kind);
        assert_eq!(add(bar, "one"), 0, "{kind}");
        assert_eq!(add(bar, "two"), 1, "{kind}");
        assert_eq!(get(bar, "count"), GuiValue::Int(2), "{kind}");
        assert_eq!(
            get(bar, "items"),
            GuiValue::List(vec![
                GuiValue::Str("one".into()),
                GuiValue::Str("two".into())
            ]),
            "{kind}"
        );
        int(
            "gui_insert",
            &[
                GuiValue::Int(bar),
                GuiValue::Int(1),
                GuiValue::Str("middle".into()),
            ],
        );
        let appended = int(
            "gui_insert",
            &[
                GuiValue::Int(bar),
                GuiValue::Int(999),
                GuiValue::Str("end".into()),
            ],
        );
        assert_eq!(appended, 3, "{kind}");
        assert_eq!(
            get(bar, "items"),
            GuiValue::List(vec![
                GuiValue::Str("one".into()),
                GuiValue::Str("middle".into()),
                GuiValue::Str("two".into()),
                GuiValue::Str("end".into())
            ]),
            "{kind}"
        );
        assert_eq!(
            call("gui_remove", &[GuiValue::Int(bar), GuiValue::Int(0)]),
            Ok(GuiValue::Bool(true)),
            "{kind}"
        );
        assert_eq!(get(bar, "count"), GuiValue::Int(3), "{kind}");
        call("gui_clear", &[GuiValue::Int(bar)]).unwrap();
        assert_eq!(get(bar, "count"), GuiValue::Int(0), "{kind}");
    }
    call("gui_destroy", &[GuiValue::Int(window)]).unwrap();
}

#[test]
fn tree_indexes_follow_visible_preorder() {
    let window = int(
        "gui_window_ex",
        &[
            GuiValue::Str("co-gui tree".into()),
            GuiValue::Int(640),
            GuiValue::Int(480),
            GuiValue::Bool(false),
            GuiValue::Bool(false),
        ],
    );
    let tree = create(window, "treeview");

    assert_eq!(add(tree, "root-a"), 0);
    assert_eq!(add(tree, "root-b"), 1);
    let child = int(
        "gui_tree_add",
        &[
            GuiValue::Int(tree),
            GuiValue::Int(0),
            GuiValue::Str("child".into()),
        ],
    );
    assert_eq!(child, 1);
    let grandchild = int(
        "gui_tree_add",
        &[
            GuiValue::Int(tree),
            GuiValue::Int(child),
            GuiValue::Str("grandchild".into()),
        ],
    );
    assert_eq!(grandchild, 2);
    assert_eq!(get(tree, "count"), GuiValue::Int(4));
    assert_eq!(
        get(tree, "items"),
        GuiValue::List(vec![
            GuiValue::Str("root-a".into()),
            GuiValue::Str("child".into()),
            GuiValue::Str("grandchild".into()),
            GuiValue::Str("root-b".into()),
        ])
    );

    set(tree, "selection", GuiValue::Int(grandchild));
    assert_eq!(get(tree, "selected"), GuiValue::Int(2));
    assert_eq!(
        get(tree, "selected_text"),
        GuiValue::Str("grandchild".into())
    );

    let flat_insert = call(
        "gui_insert",
        &[
            GuiValue::Int(tree),
            GuiValue::Int(0),
            GuiValue::Str("nope".into()),
        ],
    );
    assert!(flat_insert.is_err());

    assert_eq!(
        call("gui_remove", &[GuiValue::Int(tree), GuiValue::Int(child)]),
        Ok(GuiValue::Bool(true))
    );
    assert_eq!(get(tree, "count"), GuiValue::Int(2));
    assert_eq!(
        get(tree, "items"),
        GuiValue::List(vec![
            GuiValue::Str("root-a".into()),
            GuiValue::Str("root-b".into())
        ])
    );

    let bad_parent = call(
        "gui_tree_add",
        &[
            GuiValue::Int(tree),
            GuiValue::Int(99),
            GuiValue::Str("orphan".into()),
        ],
    );
    assert!(bad_parent.is_err(), "missing parents must be rejected");

    call("gui_destroy", &[GuiValue::Int(window)]).unwrap();
}
