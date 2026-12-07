//! Native GUI toolkit for Co lang.
//!
//! The public surface is deliberately value-only (`i64`, `f64`, `bool`,
//! `String`, lists and maps) so the tree interpreter and the bytecode VM can
//! share one implementation without depending on each other's value types.
//!
//! On Windows every widget is a real Win32 common control. Other platforms
//! return an explicit error instead of pretending a window exists.

use std::fmt;

/// A value crossing the language/runtime boundary.
#[derive(Clone, Debug, PartialEq)]
pub enum GuiValue {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<GuiValue>),
    Map(Vec<(String, GuiValue)>),
}

impl GuiValue {
    pub fn truthy(&self) -> bool {
        match self {
            GuiValue::Nil => false,
            GuiValue::Bool(v) => *v,
            GuiValue::Int(v) => *v != 0,
            GuiValue::Float(v) => *v != 0.0,
            GuiValue::Str(v) => !v.is_empty(),
            GuiValue::List(v) => !v.is_empty(),
            GuiValue::Map(v) => !v.is_empty(),
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            GuiValue::Int(v) => Some(*v),
            GuiValue::Float(v) => Some(*v as i64),
            GuiValue::Bool(v) => Some(i64::from(*v)),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            GuiValue::Int(v) => Some(*v as f64),
            GuiValue::Float(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            GuiValue::Str(v) => Some(v),
            _ => None,
        }
    }
}

impl fmt::Display for GuiValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GuiValue::Nil => f.write_str("nil"),
            GuiValue::Bool(v) => write!(f, "{v}"),
            GuiValue::Int(v) => write!(f, "{v}"),
            GuiValue::Float(v) => write!(f, "{v}"),
            GuiValue::Str(v) => f.write_str(v),
            GuiValue::List(_) => f.write_str("[list]"),
            GuiValue::Map(_) => f.write_str("{map}"),
        }
    }
}

/// One UI event. `target` is the window/control that produced it.
#[derive(Clone, Debug, Default)]
pub struct GuiEvent {
    pub kind: String,
    pub target: u32,
    pub source: u32,
    pub value: Option<GuiValue>,
    pub x: i64,
    pub y: i64,
}

impl GuiEvent {
    pub fn to_value(&self) -> GuiValue {
        GuiValue::Map(vec![
            ("kind".into(), GuiValue::Str(self.kind.clone())),
            ("target".into(), GuiValue::Int(self.target as i64)),
            ("source".into(), GuiValue::Int(self.source as i64)),
            ("value".into(), self.value.clone().unwrap_or(GuiValue::Nil)),
            ("x".into(), GuiValue::Int(self.x)),
            ("y".into(), GuiValue::Int(self.y)),
        ])
    }
}

/// Every GUI builtin with its exact arity and parameter names. Shared by the
/// resolver, the type checker, the interpreter and the bytecode compiler so a
/// name can never exist in one front end and be missing in another.
pub const BUILTINS: &[(&str, usize, &str)] = &[
    ("gui_window", 3, "title, width, height"),
    (
        "gui_window_ex",
        5,
        "title, width, height, visible, resizable",
    ),
    ("gui_alive", 1, "id"),
    ("gui_show", 2, "id, visible"),
    ("gui_close", 1, "id"),
    ("gui_destroy", 1, "id"),
    ("gui_poll", 2, "id, timeout_ms"),
    ("gui_wait", 1, "id"),
    ("gui_run", 1, "id"),
    ("gui_set", 3, "id, property, value"),
    ("gui_get", 2, "id, property"),
    ("gui_create", 7, "parent, kind, text, x, y, width, height"),
    ("gui_add", 2, "parent, child"),
    ("gui_add_item", 2, "id, text"),
    ("gui_insert", 3, "id, index, text"),
    ("gui_tree_add", 3, "tree, parent_index, text"),
    ("gui_remove", 2, "id, index"),
    ("gui_clear", 1, "id"),
    ("gui_count", 1, "id"),
    ("gui_focus", 1, "id"),
    ("gui_send", 2, "id, message_list"),
    ("gui_menu_bar", 1, "window"),
    ("gui_menu_add", 3, "menu, label, command"),
    ("gui_menu_sub", 2, "menu, label"),
    ("gui_menu_attach", 2, "window, menu"),
    ("gui_menu_check", 3, "menu, command, checked"),
    ("gui_menu_enable", 3, "menu, command, enabled"),
    ("gui_message", 3, "title, text, kind"),
    ("gui_open_file", 2, "window, filter"),
    ("gui_save_file", 3, "window, filter, initial"),
    ("gui_pick_folder", 1, "title"),
    ("gui_pick_color", 1, "initial_rgb"),
    ("gui_pick_font", 1, "initial_font"),
    ("gui_draw", 3, "id, operation, params"),
    ("gui_timer", 2, "id, interval_ms"),
    ("gui_timer_stop", 2, "id, timer"),
    ("gui_clipboard_set", 1, "text"),
    ("gui_clipboard_get", 0, ""),
    ("gui_screen_size", 0, ""),
    ("gui_cursor_pos", 0, ""),
    ("gui_dpi", 1, "id"),
    ("gui_beep", 0, ""),
    ("gui_version", 0, ""),
];

pub fn is_gui_builtin(name: &str) -> bool {
    name.starts_with("gui_")
}

pub fn arity(name: &str) -> Option<usize> {
    BUILTINS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, a, _)| *a)
}

/// Human-readable parameter list for tooling (LSP hover/signature help).
pub fn parameters(name: &str) -> Option<&'static str> {
    BUILTINS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, _, params)| *params)
}

pub fn builtin_names() -> impl Iterator<Item = &'static str> {
    BUILTINS.iter().map(|(name, _, _)| *name)
}

/// Stable id of a GUI builtin for backends that resolve builtins by integer
/// (the bytecode compiler and VM use ids 200 and up for this table).
pub fn builtin_id(name: &str) -> Option<u8> {
    BUILTINS
        .iter()
        .position(|(n, _, _)| *n == name)
        .and_then(|i| u8::try_from(i + GUI_BUILTIN_ID_BASE as usize).ok())
}

pub fn name_of_id(id: u8) -> Option<&'static str> {
    let base = GUI_BUILTIN_ID_BASE as usize;
    let index = (id as usize).checked_sub(base)?;
    BUILTINS.get(index).map(|(name, _, _)| *name)
}

pub fn is_gui_builtin_id(id: u8) -> bool {
    name_of_id(id).is_some()
}

/// First integer id reserved for GUI builtins. 200 sits above every
/// existing Co builtin id (0..=199).
pub const GUI_BUILTIN_ID_BASE: u8 = 200;

/// Result shape of a GUI builtin, used by the type checker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReturnKind {
    Unit,
    Bool,
    Int,
    Str,
    List,
    Map,
    Dynamic,
}

/// Return shape of `name`. `Dynamic` covers values that are Int, Str or Nil
/// depending on user action (dialogs, colors, fonts).
pub fn return_kind(name: &str) -> ReturnKind {
    match name {
        "gui_alive" => ReturnKind::Bool,
        "gui_window" | "gui_window_ex" | "gui_create" | "gui_menu_bar" | "gui_menu_add"
        | "gui_menu_sub" | "gui_message" | "gui_send" | "gui_timer" | "gui_dpi" => ReturnKind::Int,
        "gui_get" | "gui_open_file" | "gui_save_file" | "gui_pick_folder" | "gui_pick_color"
        | "gui_pick_font" => ReturnKind::Dynamic,
        "gui_wait" | "gui_poll" => ReturnKind::Dynamic,
        "gui_add_item" | "gui_tree_add" => ReturnKind::Int,
        "gui_count" => ReturnKind::Int,
        "gui_clipboard_get" | "gui_version" => ReturnKind::Str,
        "gui_screen_size" | "gui_cursor_pos" => ReturnKind::List,
        _ => ReturnKind::Unit,
    }
}

/// Widget kinds accepted by `gui_create` (aliases map to the same native
/// control). Kept public so tooling can list them.
pub const WIDGETS: &[&str] = &[
    "window",
    "panel",
    "label",
    "text",
    "static",
    "frame",
    "separator",
    "vseparator",
    "button",
    "commandlink",
    "splitbutton",
    "checkbox",
    "radio",
    "edit",
    "multiedit",
    "password",
    "number",
    "readonly",
    "combobox",
    "dropdown",
    "listbox",
    "listview",
    "treeview",
    "tab",
    "tabs",
    "progress",
    "trackbar",
    "slider",
    "scrollbar",
    "spin",
    "updown",
    "spinner",
    "date",
    "time",
    "datetime",
    "calendar",
    "monthcalendar",
    "hotkey",
    "link",
    "url",
    "hyperlink",
    "groupbox",
    "picture",
    "image",
    "icon",
    "statusbar",
    "toolbar",
    "header",
    "rebar",
    "animate",
    "canvas",
    "richedit",
    "comboboxex",
    "ipaddress",
    "syslink",
    "pager",
    "tooltip",
    "balloon",
];

/// Execute one GUI builtin.
pub fn dispatch(name: &str, args: &[GuiValue]) -> Result<GuiValue, String> {
    if !is_gui_builtin(name) {
        return Err(format!("unknown GUI builtin `{name}`"));
    }
    let Some(expected) = arity(name) else {
        return Err(format!("unknown GUI builtin `{name}`"));
    };
    if args.len() != expected {
        return Err(format!(
            "`{name}` expects {expected} argument(s), got {}",
            args.len()
        ));
    }
    platform::dispatch(name, args)
}

#[cfg(windows)]
mod win32;

#[cfg(windows)]
mod platform {
    pub fn dispatch(name: &str, args: &[super::GuiValue]) -> Result<super::GuiValue, String> {
        super::win32::dispatch(name, args)
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn dispatch(_name: &str, _args: &[super::GuiValue]) -> Result<super::GuiValue, String> {
        Err("native GUI widgets are implemented for Windows (Win32); \
             this build has no native widget backend"
            .into())
    }
}
