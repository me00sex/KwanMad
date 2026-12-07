//! Win32 implementation of the Co native widget toolkit.
//!
//! All state is thread-local: Win32 windows belong to the thread that created
//! them, and both Co runtimes execute a program on one thread. Handles exposed
//! to the language are small integers owned by this thread.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse,
    EndPaint, FillRect, GetDC, GetDeviceCaps, GetStockObject, InvalidateRect, LineTo, MoveToEx,
    Rectangle, ReleaseDC, SelectObject, SetBkMode, SetPixelV, SetTextColor, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_GUI_FONT, DEFAULT_PITCH, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, HBRUSH, HDC, HFONT, LOGFONTW, LOGPIXELSY, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::UI::Controls::Dialogs::{
    ChooseColorW, ChooseFontW, GetOpenFileNameW, GetSaveFileNameW, CHOOSECOLORW, CHOOSEFONTW,
    OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Controls::{
    InitCommonControlsEx, SetScrollPos, SetScrollRange, ACM_OPENW, ACM_PLAY, ACM_STOP, HDI_TEXT,
    HDI_WIDTH, HDM_DELETEITEM, HDM_GETITEMCOUNT, HDM_GETITEMW, HDM_INSERTITEMW, ICC_COOL_CLASSES,
    ICC_DATE_CLASSES, ICC_INTERNET_CLASSES, ICC_LINK_CLASS, ICC_PAGESCROLLER_CLASS,
    ICC_USEREX_CLASSES, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, LVIF_STATE, RBBIM_CHILDSIZE,
    RBBIM_SIZE, RBBIM_TEXT, RB_DELETEBAND, RB_GETBANDCOUNT, RB_GETBANDINFOW, RB_INSERTBANDW,
    TBBUTTON, TB_ADDBUTTONSW, TB_ADDSTRINGW, TB_BUTTONCOUNT, TB_BUTTONSTRUCTSIZE, TB_DELETEBUTTON,
    TB_INSERTBUTTONW, TOOLTIPS_CLASSW, TTF_IDISHWND, TTF_SUBCLASS, TTM_ADDTOOLW,
    TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP, TTTOOLINFOW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled, SetFocus};
use windows_sys::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuItem, CreateMenu, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, DrawMenuBar, EnableMenuItem, GetAncestor,
    GetClientRect, GetCursorPos, GetParent, GetScrollPos, GetSystemMetrics, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, IsWindow, IsWindowVisible, KillTimer, LoadCursorW,
    LoadImageW, MessageBoxW, PeekMessageW, PostMessageW, RegisterClassW, SendMessageW, SetMenu,
    SetParent, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GA_ROOT, GWLP_USERDATA, HMENU,
    HWND_TOPMOST, IDC_ARROW, IMAGE_BITMAP, IMAGE_ICON, LR_LOADFROMFILE, MB_ICONERROR,
    MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_OKCANCEL, MB_YESNO,
    MF_BYCOMMAND, MF_CHECKED, MF_POPUP, MF_STRING, MF_UNCHECKED, MSG, PM_REMOVE, SM_CXSCREEN,
    SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, WM_CHAR,
    WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_DESTROY,
    WM_ERASEBKGND, WM_HSCROLL, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONUP, WM_NOTIFY, WM_PAINT,
    WM_SETFOCUS, WM_SIZE, WM_TIMER, WM_VSCROLL, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD,
    WS_EX_CLIENTEDGE, WS_EX_TOPMOST, WS_GROUP, WS_HSCROLL, WS_MINIMIZEBOX, WS_OVERLAPPED,
    WS_OVERLAPPEDWINDOW, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use super::{GuiEvent, GuiValue};

const CLASS_WINDOW: &str = "KOGUI_WINDOW";
const CLASS_CANVAS: &str = "KOGUI_CANVAS";

// Common-control styles/messages. Numeric constants keep the FFI surface
// small and stable across windows-sys releases.
const SS_BITMAP: u32 = 0xE;
const SS_ICON: u32 = 0x3;
const SS_ETCHEDHORZ: u32 = 0x10;
const SS_ETCHEDVERT: u32 = 0x11;
const SS_ETCHEDFRAME: u32 = 0x12;
const BS_AUTOCHECKBOX: u32 = 0x3;
const BS_AUTORADIOBUTTON: u32 = 0x9;
const BS_GROUPBOX: u32 = 0x7;
const BS_SPLITBUTTON: u32 = 0xC;
const BS_COMMANDLINK: u32 = 0x1B;
const ES_AUTOHSCROLL: u32 = 0x80;
const ES_MULTILINE: u32 = 0x4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_PASSWORD: u32 = 0x20;
const ES_READONLY: u32 = 0x800;
const ES_NUMBER: u32 = 0x2000;
const TTS_BALLOON: u32 = 0x40;
const CBS_DROPDOWNLIST: u32 = 0x3;
const LBS_NOTIFY: u32 = 0x1;
const LVS_REPORT: u32 = 0x1;
const LVS_SHOWSELALWAYS: u32 = 0x8;
const TVS_HASBUTTONS: u32 = 0x1;
const TVS_HASLINES: u32 = 0x2;
const TVS_LINESATROOT: u32 = 0x4;
const TVS_SHOWSELALWAYS: u32 = 0x20;
const TBSTYLE_FLAT: u32 = 0x800;
const CCS_TOP: u32 = 0x1;
const DTS_TIMEFORMAT: u32 = 0x5;
const UDS_ALIGNRIGHT: u32 = 0x4;
const UDS_ARROWKEYS: u32 = 0x20;
const UDS_SETBUDDYINT: u32 = 0x2;
const TBS_AUTOTICKS: u32 = 0x1;
const SBS_HORZ: u32 = 0x0;

const BM_SETCHECK: u32 = 0x00F1;
const BM_GETCHECK: u32 = 0x00F0;
const CB_ADDSTRING: u32 = 0x0143;
const CB_INSERTSTRING: u32 = 0x014A;
const CB_DELETESTRING: u32 = 0x0144;
const CBEM_INSERTITEMW: u32 = WM_USER + 11;
const CBEM_GETITEMW: u32 = WM_USER + 13;
#[cfg(test)]
const CBEM_GETCOMBOCONTROL: u32 = WM_USER + 6;
const CBEIF_TEXT: u32 = 0x1;
const CB_GETCOUNT: u32 = 0x0146;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETCURSEL: u32 = 0x014E;
const CB_GETLBTEXT: u32 = 0x0148;
const CB_RESETCONTENT: u32 = 0x014B;
const LB_ADDSTRING: u32 = 0x0180;
const LB_INSERTSTRING: u32 = 0x0181;
const LB_DELETESTRING: u32 = 0x0182;
const LB_GETCOUNT: u32 = 0x018B;
const LB_GETCURSEL: u32 = 0x0188;
const LB_SETCURSEL: u32 = 0x0186;
const LB_GETTEXT: u32 = 0x0189;
const LB_RESETCONTENT: u32 = 0x0184;
const EM_SETREADONLY: u32 = 0x00CF;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EM_SETSEL: u32 = 0x00B1;
const EM_REPLACESEL: u32 = 0x00C2;
const LVM_INSERTITEMW: u32 = 0x104D;
const LVM_SETITEMTEXTW: u32 = 0x1074;
const LVM_DELETEITEM: u32 = 0x1008;
const LVM_DELETEALLITEMS: u32 = 0x1009;
const LVM_GETITEMCOUNT: u32 = 0x1004;
const LVM_INSERTCOLUMNW: u32 = 0x1061;
const LVM_DELETECOLUMN: u32 = 0x101C;
const LVM_SETITEMSTATE: u32 = 0x102B;
const LVM_GETNEXTITEM: u32 = 0x100C;
const LVM_GETITEMTEXTW: u32 = 0x1073;
const LVIF_TEXT: u32 = 1;
const LVIS_SELECTED: u32 = 2;
const LVIS_FOCUSED: u32 = 1;
const LVNI_SELECTED: u32 = 2;
const TVM_INSERTITEMW: u32 = 0x1132;
const TVM_DELETEITEM: u32 = 0x1101;
const TVM_GETCOUNT: u32 = 0x1105;
const TVM_GETNEXTITEM: u32 = 0x110A;
const TVM_SELECTITEM: u32 = 0x110B;
const TVM_GETITEMW: u32 = 0x113E;
const TVGN_ROOT: u32 = 0;
const TVGN_NEXT: u32 = 1;
const TVGN_CHILD: u32 = 4;
const TVGN_CARET: u32 = 9;
const TVIF_TEXT: u32 = 1;
const TVI_ROOT: isize = -65536;
const TVI_LAST: isize = -65534;
const TCM_INSERTITEMW: u32 = 0x133E;
const TCM_DELETEITEM: u32 = 0x1308;
const TCM_DELETEALLITEMS: u32 = 0x1309;
const TCM_GETITEMCOUNT: u32 = 0x1304;
const TCM_GETCURSEL: u32 = 0x130B;
const TCM_SETCURSEL: u32 = 0x130C;
const TCM_GETITEMW: u32 = 0x133C;
const TCIF_TEXT: u32 = 1;
const PBM_SETPOS: u32 = 0x0402;
const PBM_GETPOS: u32 = 0x0408;
const PBM_SETRANGE32: u32 = 0x0406;
const TBM_GETPOS: u32 = 0x0400;
const TBM_SETPOS: u32 = 0x0405;
const TBM_SETRANGEMIN: u32 = 0x0407;
const TBM_SETRANGEMAX: u32 = 0x0408;
const UDM_SETPOS32: u32 = 0x0471;
const UDM_GETPOS32: u32 = 0x0472;
const UDM_SETRANGE32: u32 = 0x046F;
const SB_SETPARTS: u32 = 0x0404;
const SB_SETTEXTW: u32 = 0x040B;
const TBSTATE_ENABLED: u8 = 4;
const BTNS_AUTOSIZE: u8 = 0x10;
const BTNS_SHOWTEXT: u8 = 0x40;
const DTM_GETSYSTEMTIME: u32 = 0x1001;
const DTM_SETSYSTEMTIME: u32 = 0x1002;
const GDT_VALID: u32 = 0;
const WM_USER: u32 = 0x0400;
const SB_CTL: i32 = 2;

const LVN_ITEMCHANGED: i32 = -101;
const LVN_ITEMACTIVATE: i32 = -114;
const TVN_SELCHANGEDW: i32 = -403;
const TVN_ITEMEXPANDEDW: i32 = -406;
const TCN_SELCHANGE: i32 = -551;
const DTN_DATETIMECHANGE: i32 = -759;
const NM_CLICK: i32 = -2;
const NM_DBLCLK: i32 = -3;
const NM_RCLICK: i32 = -5;

#[repr(C)]
struct Nmhdr {
    hwnd_from: HWND,
    id_from: usize,
    code: u32,
}

#[repr(C)]
struct ComboBoxExItem {
    mask: u32,
    i_item: isize,
    psz_text: *mut u16,
    cch_text_max: i32,
    i_image: i32,
    i_selected_image: i32,
    i_overlay: i32,
    i_indent: i32,
    l_param: isize,
}

#[repr(C)]
struct Lvitem {
    mask: u32,
    i_item: i32,
    i_sub_item: i32,
    state: u32,
    state_mask: u32,
    psz_text: *mut u16,
    cch_text_max: i32,
    i_image: i32,
    l_param: isize,
    i_indent: i32,
    i_group_id: i32,
    c_columns: u32,
    pu_columns: *mut u32,
    i_group: i32,
}

#[repr(C)]
struct Lvcolumn {
    mask: u32,
    fmt: i32,
    cx: i32,
    psz_text: *mut u16,
    cch_text_max: i32,
    i_sub_item: i32,
    i_image: i32,
    i_order: i32,
    cx_min: i32,
    cx_default: i32,
    cx_ideal: i32,
}

#[repr(C)]
struct Tcitem {
    mask: u32,
    dw_state: u32,
    dw_state_mask: u32,
    psz_text: *mut u16,
    cch_text_max: i32,
    i_image: i32,
    l_param: isize,
}

#[repr(C)]
struct Hditem {
    mask: u32,
    cxy: i32,
    psz_text: *mut u16,
    hbm: isize,
    cch_text_max: i32,
    fmt: i32,
    l_param: isize,
    i_image: i32,
    i_order: i32,
    type_: u32,
    pv_filter: *mut c_void,
    state: u32,
}

#[repr(C)]
struct RebarBand {
    cb_size: u32,
    f_mask: u32,
    f_style: u32,
    clr_fore: u32,
    clr_back: u32,
    lp_text: *mut u16,
    cch: u32,
    i_image: i32,
    hwnd_child: isize,
    cx_min_child: u32,
    cy_min_child: u32,
    cx: u32,
    hbm_back: isize,
    w_id: u32,
    cy_child: u32,
    cy_max_child: u32,
    cy_integral: u32,
    cx_ideal: u32,
    l_param: isize,
    cx_header: u32,
    rc_chevron: RECT,
    u_chevron_state: u32,
}

#[repr(C)]
struct Tvitem {
    mask: u32,
    h_item: isize,
    state: u32,
    state_mask: u32,
    psz_text: *mut u16,
    cch_text_max: i32,
    i_image: i32,
    i_selected_image: i32,
    c_children: i32,
    l_param: isize,
}

#[repr(C)]
struct Tvinsert {
    h_parent: isize,
    h_insert_after: isize,
    item: Tvitem,
}

#[repr(C)]
struct Systemtime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[derive(Default, Clone)]
struct Style {
    fg: Option<u32>,
    bg: Option<u32>,
    font: HFONT,
    face: String,
    size: i32,
    bold: bool,
    italic: bool,
}

struct Obj {
    hwnd: HWND,
    kind: String,
    parent: u32,
    items: Vec<isize>,
    /// Win32 command ids for toolbar buttons. Toolbar clicks carry the
    /// command id in WM_COMMAND, so this maps it back to the button index.
    commands: Vec<i32>,
    tooltip: Option<HWND>,
    tooltip_text: String,
    /// Stable UTF-16 buffer: the tooltip control keeps the `lpszText`
    /// pointer we hand it, so it must outlive `gui_set(... "tooltip")`.
    tooltip_wide: Vec<u16>,
    style: Style,
    vmin: i32,
    vmax: i32,
    columns: i32,
}

#[derive(Clone)]
enum DrawOp {
    Clear(u32),
    Rect(i32, i32, i32, i32, u32, bool),
    Line(i32, i32, i32, i32, u32, i32),
    Ellipse(i32, i32, i32, i32, u32, bool),
    Text(i32, i32, String, u32, i32),
    Pixel(i32, i32, u32),
}

struct State {
    objects: HashMap<u32, Obj>,
    by_hwnd: HashMap<isize, u32>,
    menus: HashMap<u32, HMENU>,
    events: VecDeque<GuiEvent>,
    next_id: u32,
    next_timer: u32,
    next_command: i32,
    primary: Option<u32>,
    draws: HashMap<u32, Vec<DrawOp>>,
    brushes: HashMap<u32, HBRUSH>,
}

impl State {
    fn new() -> Self {
        Self {
            objects: HashMap::new(),
            by_hwnd: HashMap::new(),
            menus: HashMap::new(),
            events: VecDeque::new(),
            next_id: 1,
            next_timer: 1,
            next_command: 0x8000,
            primary: None,
            draws: HashMap::new(),
            brushes: HashMap::new(),
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn obj(&self, id: u32) -> Result<&Obj, String> {
        self.objects
            .get(&id)
            .ok_or_else(|| format!("invalid GUI handle {id}"))
    }

    fn obj_mut(&mut self, id: u32) -> Result<&mut Obj, String> {
        self.objects
            .get_mut(&id)
            .ok_or_else(|| format!("invalid GUI handle {id}"))
    }

    fn hwnd(&self, id: u32) -> Result<HWND, String> {
        Ok(self.obj(id)?.hwnd)
    }

    fn id_for_hwnd(&self, hwnd: HWND) -> Option<u32> {
        self.by_hwnd.get(&(hwnd as isize)).copied()
    }

    fn alloc_timer(&mut self) -> u32 {
        let id = self.next_timer;
        self.next_timer += 1;
        id
    }

    /// Allocate a WM_COMMAND id for a toolbar button. Ids are stable across
    /// insertion and removal, unlike a button's position.
    fn alloc_command(&mut self) -> i32 {
        let id = self.next_command;
        self.next_command = if id >= 0xffff { 0x8000 } else { id + 1 };
        id
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::new());
    static INIT: RefCell<bool> = const { RefCell::new(false) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(ptr: *const u16, len: usize) -> String {
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf16_lossy(slice)
}

fn get_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) }.max(0) as usize;
    let mut buf = vec![0u16; len + 1];
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    from_wide(buf.as_ptr(), n.max(0) as usize)
}

/// Days since the Unix epoch for a proleptic Gregorian civil date.
/// Howard Hinnant's `days_from_civil`, valid for all `i32` years.
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = i64::from(month) + 9;
    let mp = mp % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    ((y + i64::from(month <= 2)) as i32, month as u32, day as u32)
}

/// Convert Win32 `SYSTEMTIME` calendar fields to Unix epoch seconds. The
/// date picker stores local wall-clock fields; Co treats them as UTC so a
/// set/get round-trip is stable regardless of the machine timezone.
fn systemtime_to_epoch(st: &Systemtime) -> i64 {
    let days = days_from_civil(i32::from(st.year), u32::from(st.month), u32::from(st.day));
    days * 86_400 + i64::from(st.hour) * 3600 + i64::from(st.minute) * 60 + i64::from(st.second)
}

fn epoch_to_systemtime(seconds: i64) -> Result<Systemtime, String> {
    let days = seconds.div_euclid(86_400);
    let rem = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    if !(1..=9999).contains(&year) {
        return Err(format!("date is outside the supported range: {seconds}"));
    }
    Ok(Systemtime {
        year: year as u16,
        month: month as u16,
        day_of_week: 0,
        day: day as u16,
        hour: (rem / 3600) as u16,
        minute: ((rem % 3600) / 60) as u16,
        second: (rem % 60) as u16,
        milliseconds: 0,
    })
}

fn arg_int(args: &[GuiValue], i: usize) -> Result<i32, String> {
    args[i]
        .as_int()
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| "expected an integer argument".to_string())
}

fn arg_str(args: &[GuiValue], i: usize) -> Result<&str, String> {
    args[i]
        .as_str()
        .ok_or_else(|| "expected a string argument".to_string())
}

fn rect_of(hwnd: HWND) -> RECT {
    let mut r: RECT = unsafe { zeroed() };
    unsafe { GetWindowRect(hwnd, &mut r) };
    r
}

fn set_rect(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    unsafe { SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
}

fn default_font() -> HFONT {
    unsafe { GetStockObject(DEFAULT_GUI_FONT) as HFONT }
}

fn post_event(kind: &str, target: u32, source: u32, value: Option<GuiValue>, x: i64, y: i64) {
    with_state(|s| {
        s.events.push_back(GuiEvent {
            kind: kind.to_string(),
            target,
            source,
            value,
            x,
            y,
        })
    });
}

fn ensure_initialized() {
    INIT.with(|init| {
        let mut init = init.borrow_mut();
        if *init {
            return;
        }
        unsafe {
            let icc = INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_WIN95_CLASSES
                    | ICC_DATE_CLASSES
                    | ICC_USEREX_CLASSES
                    | ICC_INTERNET_CLASSES
                    | ICC_PAGESCROLLER_CLASS
                    | ICC_LINK_CLASS
                    | ICC_COOL_CLASSES,
            };
            InitCommonControlsEx(&icc);
            let _ = LoadLibraryW(wide("Msftedit.dll").as_ptr());
            let hinstance = GetModuleHandleW(null());
            for class in [CLASS_WINDOW, CLASS_CANVAS] {
                let name = wide(class);
                let wc = WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(wndproc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: null_mut(),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: name.as_ptr(),
                };
                RegisterClassW(&wc);
            }
        }
        *init = true;
    });
}

fn is_edit_control(kind: &str) -> bool {
    matches!(
        kind,
        "edit" | "multiedit" | "password" | "richedit" | "number" | "readonly"
    )
}

fn control_class(kind: &str) -> (&'static str, u32, u32) {
    match kind {
        "panel" => ("STATIC", 0, 0),
        "label" | "text" | "static" => ("STATIC", 0, 0),
        "frame" => ("STATIC", SS_ETCHEDFRAME, 0),
        "separator" => ("STATIC", SS_ETCHEDHORZ, 0),
        "vseparator" => ("STATIC", SS_ETCHEDVERT, 0),
        "button" => ("BUTTON", 0, 0),
        "commandlink" => ("BUTTON", BS_COMMANDLINK, 0),
        "splitbutton" => ("BUTTON", BS_SPLITBUTTON, 0),
        "checkbox" => ("BUTTON", BS_AUTOCHECKBOX, 0),
        "radio" => ("BUTTON", BS_AUTORADIOBUTTON, WS_GROUP),
        "edit" => ("EDIT", ES_AUTOHSCROLL, WS_EX_CLIENTEDGE),
        "number" => ("EDIT", ES_NUMBER | ES_AUTOHSCROLL, WS_EX_CLIENTEDGE),
        "readonly" => ("EDIT", ES_READONLY | ES_AUTOHSCROLL, WS_EX_CLIENTEDGE),
        "multiedit" => (
            "EDIT",
            ES_MULTILINE | ES_AUTOVSCROLL | WS_VSCROLL | WS_HSCROLL,
            WS_EX_CLIENTEDGE,
        ),
        "password" => ("EDIT", ES_PASSWORD | ES_AUTOHSCROLL, WS_EX_CLIENTEDGE),
        "richedit" => (
            "RICHEDIT50W",
            ES_MULTILINE | ES_AUTOVSCROLL | WS_VSCROLL,
            WS_EX_CLIENTEDGE,
        ),
        "comboboxex" => (
            "ComboBoxEx32",
            CBS_DROPDOWNLIST | WS_VSCROLL,
            WS_EX_CLIENTEDGE,
        ),
        "combobox" | "dropdown" => ("COMBOBOX", CBS_DROPDOWNLIST | WS_VSCROLL, WS_EX_CLIENTEDGE),
        "listbox" => (
            "LISTBOX",
            LBS_NOTIFY | WS_VSCROLL | WS_BORDER,
            WS_EX_CLIENTEDGE,
        ),
        "listview" => (
            "SysListView32",
            LVS_REPORT | LVS_SHOWSELALWAYS,
            WS_EX_CLIENTEDGE,
        ),
        "treeview" => (
            "SysTreeView32",
            TVS_HASBUTTONS | TVS_HASLINES | TVS_LINESATROOT | TVS_SHOWSELALWAYS,
            WS_EX_CLIENTEDGE,
        ),
        "tab" | "tabs" => ("SysTabControl32", 0, 0),
        "progress" => ("msctls_progress32", 0, 0),
        "trackbar" | "slider" => ("msctls_trackbar32", TBS_AUTOTICKS, 0),
        "scrollbar" => ("SCROLLBAR", SBS_HORZ, 0),
        "spin" | "updown" | "spinner" => (
            "msctls_updown32",
            UDS_ALIGNRIGHT | UDS_ARROWKEYS | UDS_SETBUDDYINT,
            0,
        ),
        "date" | "datetime" => ("SysDateTimePick32", 0, 0),
        "time" => ("SysDateTimePick32", DTS_TIMEFORMAT, 0),
        "calendar" | "monthcalendar" => ("SysMonthCal32", 0, 0),
        "hotkey" => ("msctls_hotkey32", 0, 0),
        "link" | "syslink" | "url" | "hyperlink" => ("SysLink", 0, 0),
        "groupbox" => ("BUTTON", BS_GROUPBOX, 0),
        "picture" => ("STATIC", SS_BITMAP, 0),
        "image" | "icon" => ("STATIC", SS_ICON, 0),
        "statusbar" => ("msctls_statusbar32", 0, 0),
        "toolbar" => ("ToolbarWindow32", CCS_TOP | TBSTYLE_FLAT, 0),
        "header" => ("SysHeader32", 0, 0),
        "rebar" => ("ReBarWindow32", 0, 0),
        "animate" => ("SysAnimate32", 0, 0),
        "canvas" => (CLASS_CANVAS, 0, WS_EX_CLIENTEDGE),
        "ipaddress" => ("SysIPAddress32", 0, 0),
        "pager" => ("SysPager", 0, 0),
        "tooltip" => ("tooltips_class32", 0, 0),
        "balloon" => ("tooltips_class32", TTS_BALLOON | TTS_ALWAYSTIP, 0),
        _ => ("STATIC", 0, 0),
    }
}

fn create_window(args: &[GuiValue], extended: bool) -> Result<GuiValue, String> {
    ensure_initialized();
    let title = arg_str(args, 0)?.to_string();
    let w = arg_int(args, 1)?;
    let h = arg_int(args, 2)?;
    let (visible, resizable) = if extended {
        (args[3].truthy(), args[4].truthy())
    } else {
        (true, true)
    };
    if w <= 0 || h <= 0 {
        return Err("window width and height must be positive".into());
    }
    let style = if resizable {
        WS_OVERLAPPEDWINDOW
    } else {
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX
    };
    let id = with_state(|s| s.alloc_id());
    let hinstance = unsafe { GetModuleHandleW(null()) };
    let class = wide(CLASS_WINDOW);
    let text = wide(&title);
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            w,
            h,
            null_mut(),
            null_mut(),
            hinstance,
            null_mut(),
        )
    };
    if hwnd.is_null() {
        return Err(format!("CreateWindowExW failed (error {})", unsafe {
            GetLastError()
        }));
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, id as isize);
        ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
    }
    with_state(|s| {
        s.by_hwnd.insert(hwnd as isize, id);
        s.objects.insert(
            id,
            Obj {
                hwnd,
                kind: "window".into(),
                parent: 0,
                items: Vec::new(),
                commands: Vec::new(),
                tooltip: None,
                tooltip_text: String::new(),
                tooltip_wide: Vec::new(),
                style: Style::default(),
                vmin: 0,
                vmax: 100,
                columns: 0,
            },
        );
        if s.primary.is_none() {
            s.primary = Some(id);
        }
    });
    Ok(GuiValue::Int(id as i64))
}

fn create_widget(args: &[GuiValue]) -> Result<GuiValue, String> {
    ensure_initialized();
    let parent = arg_int(args, 0)? as u32;
    let kind = arg_str(args, 1)?.to_ascii_lowercase();
    let text = arg_str(args, 2)?.to_string();
    let x = arg_int(args, 3)?;
    let y = arg_int(args, 4)?;
    let w = arg_int(args, 5)?;
    let h = arg_int(args, 6)?;
    if !super::WIDGETS.contains(&kind.as_str()) {
        return Err(format!("unknown widget kind `{kind}`"));
    }
    // `gui_create(0, "window", ...)` must produce a top-level Win32 window,
    // not a WS_CHILD STATIC. The remaining args keep the same positions so
    // one call shape works for every widget kind.
    if kind == "window" {
        let title = [
            GuiValue::Str(text),
            GuiValue::Int(w as i64),
            GuiValue::Int(h as i64),
        ];
        return create_window(&title, false);
    }
    if w < 0 || h < 0 {
        return Err("widget width and height must not be negative".into());
    }
    let parent_hwnd = with_state(|s| s.hwnd(parent))?;
    let (class, style, ex_style) = control_class(&kind);
    let id = with_state(|s| s.alloc_id());
    let class_w = wide(class);
    let text_w = wide(&text);
    let hinstance = unsafe { GetModuleHandleW(null()) };
    let mut styles = WS_CHILD | style;
    if kind != "statusbar" && kind != "toolbar" {
        styles |= WS_TABSTOP;
    }
    if kind != "panel" {
        styles |= WS_VISIBLE;
    }
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class_w.as_ptr(),
            text_w.as_ptr(),
            styles,
            x,
            y,
            w,
            h,
            parent_hwnd,
            id as usize as HMENU,
            hinstance,
            null_mut(),
        )
    };
    if hwnd.is_null() {
        return Err(format!(
            "could not create `{kind}` widget (error {})",
            unsafe { GetLastError() }
        ));
    }
    // Do not write GWLP_USERDATA on arbitrary Common Controls: several of
    // them (notably SysIPAddress32) keep private state there.
    unsafe {
        SendMessageW(
            hwnd,
            0x0030, /* WM_SETFONT */
            default_font() as WPARAM,
            1,
        );
    }
    if kind == "progress" {
        unsafe { SendMessageW(hwnd, PBM_SETRANGE32, 0, 100) };
    }
    if kind == "trackbar" || kind == "slider" {
        unsafe {
            SendMessageW(hwnd, TBM_SETRANGEMIN, 1, 0);
            SendMessageW(hwnd, TBM_SETRANGEMAX, 1, 100);
        }
    }
    if kind == "listview" {
        add_column(hwnd, 0, "Item", 140);
    }
    if kind == "toolbar" {
        // Without the button structure size, TB_ADDBUTTONS rejects every
        // button even though the toolbar window itself exists.
        unsafe {
            SendMessageW(hwnd, TB_BUTTONSTRUCTSIZE, size_of::<TBBUTTON>(), 0);
        }
    }
    with_state(|s| {
        s.by_hwnd.insert(hwnd as isize, id);
        s.objects.insert(
            id,
            Obj {
                hwnd,
                columns: if kind == "listview" { 1 } else { 0 },
                kind,
                parent,
                items: Vec::new(),
                commands: Vec::new(),
                tooltip: None,
                tooltip_text: String::new(),
                tooltip_wide: Vec::new(),
                style: Style::default(),
                vmin: 0,
                vmax: 100,
            },
        );
    });
    Ok(GuiValue::Int(id as i64))
}

fn add_column(hwnd: HWND, index: i32, text: &str, width: i32) {
    let mut text_w = wide(text);
    let col = Lvcolumn {
        mask: 0x1 | 0x2 | 0x4, // LVCF_FMT | LVCF_WIDTH | LVCF_TEXT
        fmt: 0,
        cx: width,
        psz_text: text_w.as_mut_ptr(),
        cch_text_max: 0,
        i_sub_item: index,
        i_image: 0,
        i_order: 0,
        cx_min: 0,
        cx_default: 0,
        cx_ideal: 0,
    };
    unsafe {
        SendMessageW(
            hwnd,
            LVM_INSERTCOLUMNW,
            index as WPARAM,
            &col as *const Lvcolumn as LPARAM,
        );
    }
}

fn comboex_item_text(hwnd: HWND, index: i32) -> String {
    let mut buf = [0u16; 512];
    let mut item = ComboBoxExItem {
        mask: CBEIF_TEXT,
        i_item: index as isize,
        psz_text: buf.as_mut_ptr(),
        cch_text_max: buf.len() as i32,
        i_image: 0,
        i_selected_image: 0,
        i_overlay: 0,
        i_indent: 0,
        l_param: 0,
    };
    let ok = unsafe { SendMessageW(hwnd, CBEM_GETITEMW, 0, &mut item as *mut _ as LPARAM) };
    if ok == 0 || item.psz_text.is_null() {
        return String::new();
    }
    // The control may point pszText at its own storage instead of filling
    // the caller buffer.
    let mut len = 0usize;
    while len < buf.len() && unsafe { *item.psz_text.add(len) } != 0 {
        len += 1;
    }
    from_wide(item.psz_text, len)
}

fn selected_index(hwnd: HWND, kind: &str) -> i32 {
    unsafe {
        match kind {
            "combobox" | "dropdown" | "comboboxex" => SendMessageW(hwnd, CB_GETCURSEL, 0, 0) as i32,
            "listbox" => SendMessageW(hwnd, LB_GETCURSEL, 0, 0) as i32,
            "tab" | "tabs" => SendMessageW(hwnd, TCM_GETCURSEL, 0, 0) as i32,
            "listview" => {
                SendMessageW(hwnd, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as LPARAM) as i32
            }
            "treeview" => {
                let caret = SendMessageW(hwnd, TVM_GETNEXTITEM, TVGN_CARET as usize, 0);
                if caret == 0 {
                    -1
                } else {
                    tree_handles(hwnd)
                        .iter()
                        .position(|handle| *handle == caret)
                        .map(|index| index as i32)
                        .unwrap_or(-1)
                }
            }
            _ => -1,
        }
    }
}

fn selected_text(hwnd: HWND, kind: &str) -> String {
    let idx = selected_index(hwnd, kind);
    if idx < 0 {
        return String::new();
    }
    let mut buf = [0u16; 512];
    unsafe {
        match kind {
            "listbox" => {
                let n = SendMessageW(hwnd, LB_GETTEXT, idx as WPARAM, buf.as_mut_ptr() as LPARAM);
                from_wide(buf.as_ptr(), n.max(0) as usize)
            }
            "comboboxex" => comboex_item_text(hwnd, idx),
            "combobox" | "dropdown" => {
                let n = SendMessageW(
                    hwnd,
                    CB_GETLBTEXT,
                    idx as WPARAM,
                    buf.as_mut_ptr() as LPARAM,
                );
                from_wide(buf.as_ptr(), n.max(0) as usize)
            }
            "tab" | "tabs" => {
                let mut item = Tcitem {
                    mask: TCIF_TEXT,
                    dw_state: 0,
                    dw_state_mask: 0,
                    psz_text: buf.as_mut_ptr(),
                    cch_text_max: buf.len() as i32 - 1,
                    i_image: 0,
                    l_param: 0,
                };
                SendMessageW(
                    hwnd,
                    TCM_GETITEMW,
                    idx as usize,
                    &mut item as *mut Tcitem as LPARAM,
                );
                let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
                from_wide(buf.as_ptr(), n)
            }
            "treeview" => {
                let handle = SendMessageW(hwnd, TVM_GETNEXTITEM, TVGN_CARET as usize, 0);
                if handle == 0 {
                    String::new()
                } else {
                    tree_item_text(hwnd, handle)
                }
            }
            _ => get_text(hwnd),
        }
    }
}

/// Attach a native tooltip to a control. The first call creates a
/// TOOLTIPS_CLASS window; later calls only replace its text.
fn set_tooltip(id: u32, text: &str) -> Result<(), String> {
    let text_w = wide(text);
    let (hwnd, existing, text_ptr) = with_state(|s| {
        let o = s.obj_mut(id)?;
        o.tooltip_text = text.to_string();
        o.tooltip_wide = text_w;
        Ok::<_, String>((o.hwnd, o.tooltip, o.tooltip_wide.as_mut_ptr()))
    })?;
    if let Some(tip) = existing {
        let item = tooltip_item(hwnd, text_ptr);
        unsafe { SendMessageW(tip, TTM_UPDATETIPTEXTW, 0, &item as *const _ as LPARAM) };
        return Ok(());
    }
    let owner = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let owner = if owner.is_null() { hwnd } else { owner };
    let tip = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            null(),
            WS_POPUP | TTS_ALWAYSTIP,
            0,
            0,
            0,
            0,
            owner,
            null_mut(),
            null_mut(),
            null_mut(),
        )
    };
    if tip.is_null() {
        return Err("could not create tooltip window".into());
    }
    unsafe {
        SetWindowPos(
            tip,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
    let item = tooltip_item(hwnd, text_ptr);
    let added = unsafe { SendMessageW(tip, TTM_ADDTOOLW, 0, &item as *const _ as LPARAM) };
    if added == 0 {
        unsafe { DestroyWindow(tip) };
        return Err("could not register tooltip for control".into());
    }
    with_state(|s| {
        if let Ok(o) = s.obj_mut(id) {
            o.tooltip = Some(tip);
        }
    });
    Ok(())
}

fn tooltip_item(hwnd: HWND, text: *mut u16) -> TTTOOLINFOW {
    let parent = unsafe { GetParent(hwnd) };
    TTTOOLINFOW {
        cbSize: size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_IDISHWND | TTF_SUBCLASS,
        hwnd: if parent.is_null() { hwnd } else { parent },
        uId: hwnd as usize,
        lpszText: text,
        ..Default::default()
    }
}

fn set_window_text(hwnd: HWND, text: &str) {
    let text = wide(text);
    unsafe { SetWindowTextW(hwnd, text.as_ptr()) };
}

fn append_item(args: &[GuiValue], at: Option<usize>) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let text = arg_str(args, 1)?.to_string();
    let at = at.unwrap_or(usize::MAX);
    let (hwnd, kind) = with_state(|s| {
        let o = s.obj(id)?;
        Ok::<_, String>((o.hwnd, o.kind.clone()))
    })?;
    if kind == "treeview" {
        // A flat insert into a tree view means a root node. Use
        // `gui_tree_add` to attach a node to an existing parent.
        let index = insert_tree_item(id, -1, &text)?;
        return Ok(GuiValue::Int(index as i64));
    }
    let text_w = wide(&text);
    let mut command = 0i32;
    let ret = match kind.as_str() {
        "combobox" | "dropdown" => unsafe {
            if at == usize::MAX {
                SendMessageW(hwnd, CB_ADDSTRING, 0, text_w.as_ptr() as LPARAM)
            } else {
                SendMessageW(hwnd, CB_INSERTSTRING, at, text_w.as_ptr() as LPARAM)
            }
        },
        "comboboxex" => {
            // CB_ADDSTRING bypasses the ComboBoxEx item store, so images and
            // per-item data would be lost. Insert through CBEM_INSERTITEMW.
            let mut text_w = text_w;
            let mut item = ComboBoxExItem {
                mask: CBEIF_TEXT,
                i_item: if at == usize::MAX { -1 } else { at as isize },
                psz_text: text_w.as_mut_ptr(),
                cch_text_max: text_w.len() as i32,
                i_image: 0,
                i_selected_image: 0,
                i_overlay: 0,
                i_indent: 0,
                l_param: 0,
            };
            unsafe { SendMessageW(hwnd, CBEM_INSERTITEMW, 0, &mut item as *mut _ as LPARAM) }
        }
        "listbox" => unsafe {
            if at == usize::MAX {
                SendMessageW(hwnd, LB_ADDSTRING, 0, text_w.as_ptr() as LPARAM)
            } else {
                SendMessageW(hwnd, LB_INSERTSTRING, at, text_w.as_ptr() as LPARAM)
            }
        },
        "listview" => {
            let mut parts = text.split('\t');
            let first = parts.next().unwrap_or("");
            let mut first_w = wide(first);
            let mut item = Lvitem {
                mask: LVIF_TEXT,
                i_item: if at == usize::MAX {
                    i32::MAX
                } else {
                    at as i32
                },
                i_sub_item: 0,
                state: 0,
                state_mask: 0,
                psz_text: first_w.as_mut_ptr(),
                cch_text_max: 0,
                i_image: 0,
                l_param: 0,
                i_indent: 0,
                i_group_id: 0,
                c_columns: 0,
                pu_columns: null_mut(),
                i_group: 0,
            };
            let row =
                unsafe { SendMessageW(hwnd, LVM_INSERTITEMW, 0, &item as *const Lvitem as LPARAM) }
                    as i32;
            if row < 0 {
                return Err("could not insert list-view row".into());
            }
            for (col, part) in (1i32..).zip(parts) {
                let mut part_w = wide(part);
                item.i_sub_item = col;
                item.psz_text = part_w.as_mut_ptr();
                unsafe {
                    SendMessageW(
                        hwnd,
                        LVM_SETITEMTEXTW,
                        row as WPARAM,
                        &item as *const Lvitem as LPARAM,
                    );
                }
            }
            row as isize
        }
        "tab" | "tabs" => {
            let item = Tcitem {
                mask: TCIF_TEXT,
                dw_state: 0,
                dw_state_mask: 0,
                psz_text: text_w.as_ptr() as *mut u16,
                cch_text_max: text_w.len() as i32,
                i_image: 0,
                l_param: 0,
            };
            unsafe {
                SendMessageW(
                    hwnd,
                    TCM_INSERTITEMW,
                    if at == usize::MAX {
                        i32::MAX as usize
                    } else {
                        at
                    },
                    &item as *const Tcitem as LPARAM,
                )
            }
        }
        "toolbar" => {
            let mut text_w = wide(&text);
            let str_idx =
                unsafe { SendMessageW(hwnd, TB_ADDSTRINGW, 0, text_w.as_mut_ptr() as LPARAM) };
            command = with_state(|s| s.alloc_command());
            // Zero every byte, including the reserved/padding bytes a
            // TBBUTTON carries on 64-bit Windows.
            let mut btn: TBBUTTON = unsafe { std::mem::zeroed() };
            btn.idCommand = command;
            btn.fsState = TBSTATE_ENABLED;
            btn.fsStyle = BTNS_AUTOSIZE | BTNS_SHOWTEXT;
            btn.iString = str_idx;
            let msg = if at == usize::MAX {
                TB_ADDBUTTONSW
            } else {
                TB_INSERTBUTTONW
            };
            unsafe {
                SendMessageW(
                    hwnd,
                    msg,
                    if at == usize::MAX { 1 } else { at },
                    &btn as *const TBBUTTON as LPARAM,
                )
            }
        }
        "richedit" => {
            unsafe {
                SendMessageW(hwnd, EM_SETSEL, usize::MAX, -1);
                let mut text_w = wide(&text);
                SendMessageW(hwnd, EM_REPLACESEL, 1, text_w.as_mut_ptr() as LPARAM);
            }
            return Ok(GuiValue::Nil);
        }
        "header" => {
            let count = unsafe { SendMessageW(hwnd, HDM_GETITEMCOUNT, 0, 0) } as usize;
            let position = if at == usize::MAX {
                count
            } else {
                at.min(count)
            };
            let mut item = Hditem {
                mask: HDI_TEXT | HDI_WIDTH,
                cxy: 90,
                psz_text: text_w.as_ptr() as *mut u16,
                hbm: 0,
                cch_text_max: text_w.len() as i32,
                fmt: 0,
                l_param: 0,
                i_image: 0,
                i_order: 0,
                type_: 0,
                pv_filter: null_mut(),
                state: 0,
            };
            unsafe {
                SendMessageW(
                    hwnd,
                    HDM_INSERTITEMW,
                    position,
                    &mut item as *mut Hditem as LPARAM,
                )
            }
        }
        "rebar" => {
            let count = unsafe { SendMessageW(hwnd, RB_GETBANDCOUNT, 0, 0) } as usize;
            let position = if at == usize::MAX {
                count
            } else {
                at.min(count)
            };
            let mut band: RebarBand = unsafe { zeroed() };
            band.cb_size = size_of::<RebarBand>() as u32;
            band.f_mask = RBBIM_TEXT | RBBIM_SIZE | RBBIM_CHILDSIZE;
            band.lp_text = text_w.as_ptr() as *mut u16;
            band.cch = text_w.len() as u32;
            band.cx = 120;
            band.cy_min_child = 24;
            let ok = unsafe {
                SendMessageW(
                    hwnd,
                    RB_INSERTBANDW,
                    if position >= count {
                        usize::MAX
                    } else {
                        position
                    },
                    &mut band as *mut RebarBand as LPARAM,
                )
            };
            if ok != 0 {
                position as isize
            } else {
                -1
            }
        }
        "statusbar" => return Ok(GuiValue::Nil),
        _ => return Err(format!("`{kind}` does not support adding items")),
    };
    if (kind == "toolbar" && ret == 0) || (kind != "toolbar" && ret < 0) {
        return Err(format!("could not add item to `{kind}`"));
    }
    let index = with_state(|s| {
        let o = s.obj_mut(id).expect("object exists");
        let pos = if at == usize::MAX {
            o.items.push(ret);
            o.items.len() - 1
        } else {
            let pos = at.min(o.items.len());
            o.items.insert(pos, ret);
            pos
        };
        if kind == "toolbar" {
            o.commands.insert(pos, command);
        }
        pos
    });
    Ok(GuiValue::Int(index as i64))
}

/// Handles in tree pre-order (root, first child subtree, next sibling...).
/// Keeping this list in pre-order makes `gui_tree_add` parent indexes and
/// `gui_get(tree, "items")` match what the user sees in the control.
fn tree_handles(hwnd: HWND) -> Vec<isize> {
    fn children(hwnd: HWND, parent: isize, out: &mut Vec<isize>) {
        let first = unsafe { SendMessageW(hwnd, TVM_GETNEXTITEM, TVGN_CHILD as usize, parent) };
        let mut item = first;
        while item != 0 {
            out.push(item);
            children(hwnd, item, out);
            item = unsafe { SendMessageW(hwnd, TVM_GETNEXTITEM, TVGN_NEXT as usize, item) };
        }
    }

    fn roots(hwnd: HWND, out: &mut Vec<isize>) {
        let mut item = unsafe { SendMessageW(hwnd, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0) };
        while item != 0 {
            out.push(item);
            children(hwnd, item, out);
            item = unsafe { SendMessageW(hwnd, TVM_GETNEXTITEM, TVGN_NEXT as usize, item) };
        }
    }

    let mut out = Vec::new();
    roots(hwnd, &mut out);
    out
}

fn refresh_tree_handles(id: u32) -> Result<(), String> {
    let hwnd = with_state(|s| s.hwnd(id))?;
    let handles = tree_handles(hwnd);
    with_state(|s| {
        if let Ok(o) = s.obj_mut(id) {
            o.items = handles;
        }
    });
    Ok(())
}

fn insert_tree_item(id: u32, parent: i32, text: &str) -> Result<usize, String> {
    let (hwnd, kind) = with_state(|s| {
        let o = s.obj(id)?;
        Ok::<_, String>((o.hwnd, o.kind.clone()))
    })?;
    if kind != "treeview" {
        return Err(format!("`{kind}` is not a tree view"));
    }
    let parent_handle = with_state(|s| {
        let o = s.obj(id)?;
        if parent < 0 {
            Ok(TVI_ROOT)
        } else {
            o.items
                .get(parent as usize)
                .copied()
                .filter(|h| *h != 0)
                .ok_or_else(|| format!("invalid tree parent index {parent}"))
        }
    })?;
    let mut text_w = wide(text);
    let item = Tvitem {
        mask: TVIF_TEXT,
        h_item: 0,
        state: 0,
        state_mask: 0,
        psz_text: text_w.as_mut_ptr(),
        cch_text_max: text_w.len() as i32,
        i_image: 0,
        i_selected_image: 0,
        c_children: 0,
        l_param: 0,
    };
    let mut ins = Tvinsert {
        h_parent: parent_handle,
        h_insert_after: TVI_LAST,
        item,
    };
    let handle = unsafe {
        SendMessageW(
            hwnd,
            TVM_INSERTITEMW,
            0,
            &mut ins as *mut Tvinsert as LPARAM,
        )
    };
    if handle == 0 {
        return Err("could not insert tree item".into());
    }
    refresh_tree_handles(id)?;
    let index = with_state(|s| {
        s.obj(id)
            .map(|o| o.items.iter().position(|h| *h == handle))
            .ok()
            .flatten()
    });
    match index {
        Some(index) => Ok(index),
        None => {
            // The tree accepted the item but it is not reachable; undo the
            // insert rather than handing out an index that cannot be used.
            unsafe { SendMessageW(hwnd, TVM_DELETEITEM, 0, handle) };
            Err("inserted tree item is not reachable".into())
        }
    }
}

fn remove_item(args: &[GuiValue]) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let index = arg_int(args, 1)?;
    if index < 0 {
        return Err("item index must not be negative".into());
    }
    let (hwnd, kind, handle) = with_state(|s| {
        let o = s.obj(id)?;
        Ok::<_, String>((o.hwnd, o.kind.clone(), o.items.get(index as usize).copied()))
    })?;
    let ok = unsafe {
        match kind.as_str() {
            "comboboxex" => SendMessageW(hwnd, CB_DELETESTRING, index as usize, 0) >= 0,
            "combobox" | "dropdown" => SendMessageW(hwnd, CB_DELETESTRING, index as usize, 0) >= 0,
            "listbox" => SendMessageW(hwnd, LB_DELETESTRING, index as usize, 0) >= 0,
            "listview" => SendMessageW(hwnd, LVM_DELETEITEM, index as usize, 0) != 0,
            "tab" | "tabs" => SendMessageW(hwnd, TCM_DELETEITEM, index as usize, 0) != 0,
            "treeview" => {
                let Some(handle) = handle else {
                    return Ok(GuiValue::Nil);
                };
                SendMessageW(hwnd, TVM_DELETEITEM, 0, handle as LPARAM) != 0
            }
            "toolbar" => SendMessageW(hwnd, TB_DELETEBUTTON, index as usize, 0) != 0,
            "header" => SendMessageW(hwnd, HDM_DELETEITEM, index as usize, 0) != 0,
            "rebar" => SendMessageW(hwnd, RB_DELETEBAND, index as usize, 0) != 0,
            _ => return Err(format!("`{kind}` does not support removing items")),
        }
    };
    if ok {
        if kind == "treeview" {
            // Deleting a node also deletes its descendants; rebuild from the
            // control so the index list cannot keep stale handles.
            refresh_tree_handles(id)?;
        } else {
            with_state(|s| {
                if let Ok(o) = s.obj_mut(id) {
                    if (index as usize) < o.items.len() {
                        o.items.remove(index as usize);
                    }
                    if kind == "toolbar" && (index as usize) < o.commands.len() {
                        o.commands.remove(index as usize);
                    }
                }
            });
        }
    }
    Ok(GuiValue::Bool(ok))
}

fn clear_items(id: u32) -> Result<GuiValue, String> {
    let (hwnd, kind) = with_state(|s| {
        let o = s.obj(id)?;
        Ok::<_, String>((o.hwnd, o.kind.clone()))
    })?;
    unsafe {
        match kind.as_str() {
            "combobox" | "dropdown" | "comboboxex" => {
                SendMessageW(hwnd, CB_RESETCONTENT, 0, 0);
            }
            "listbox" => {
                SendMessageW(hwnd, LB_RESETCONTENT, 0, 0);
            }
            "listview" => {
                SendMessageW(hwnd, LVM_DELETEALLITEMS, 0, 0);
            }
            "tab" | "tabs" => {
                SendMessageW(hwnd, TCM_DELETEALLITEMS, 0, 0);
            }
            "treeview" => {
                SendMessageW(hwnd, TVM_DELETEITEM, 0, 0x10000000);
            }
            "toolbar" => {
                let n = SendMessageW(hwnd, TB_BUTTONCOUNT, 0, 0);
                for _ in 0..n {
                    SendMessageW(hwnd, TB_DELETEBUTTON, 0, 0);
                }
            }
            "header" => {
                let n = SendMessageW(hwnd, HDM_GETITEMCOUNT, 0, 0);
                for _ in 0..n {
                    SendMessageW(hwnd, HDM_DELETEITEM, 0, 0);
                }
            }
            "rebar" => {
                let n = SendMessageW(hwnd, RB_GETBANDCOUNT, 0, 0);
                for _ in 0..n {
                    SendMessageW(hwnd, RB_DELETEBAND, 0, 0);
                }
            }
            "richedit" | "edit" | "multiedit" | "password" => set_window_text(hwnd, ""),
            "statusbar" => set_window_text(hwnd, ""),
            _ => return Err(format!("`{kind}` does not support clearing items")),
        }
    }
    with_state(|s| {
        if let Ok(o) = s.obj_mut(id) {
            o.items.clear();
            o.commands.clear();
        }
    });
    Ok(GuiValue::Nil)
}

fn item_count(id: u32) -> Result<GuiValue, String> {
    let (hwnd, kind) = with_state(|s| {
        let o = s.obj(id)?;
        Ok::<_, String>((o.hwnd, o.kind.clone()))
    })?;
    let n = unsafe {
        match kind.as_str() {
            "combobox" | "dropdown" | "comboboxex" => SendMessageW(hwnd, CB_GETCOUNT, 0, 0),
            "listbox" => SendMessageW(hwnd, LB_GETCOUNT, 0, 0),
            "listview" => SendMessageW(hwnd, LVM_GETITEMCOUNT, 0, 0),
            "tab" | "tabs" => SendMessageW(hwnd, TCM_GETITEMCOUNT, 0, 0),
            "treeview" => SendMessageW(hwnd, TVM_GETCOUNT, 0, 0),
            "toolbar" => SendMessageW(hwnd, TB_BUTTONCOUNT, 0, 0),
            "header" => SendMessageW(hwnd, HDM_GETITEMCOUNT, 0, 0),
            "rebar" => SendMessageW(hwnd, RB_GETBANDCOUNT, 0, 0),
            _ => 0,
        }
    };
    Ok(GuiValue::Int(n as i64))
}

fn menu_bar(args: &[GuiValue]) -> Result<GuiValue, String> {
    let win = arg_int(args, 0)? as u32;
    with_state(|s| s.obj(win).map(|_| ()))?;
    let menu = unsafe { CreateMenu() };
    if menu.is_null() {
        return Err("CreateMenu failed".into());
    }
    let id = with_state(|s| {
        let id = s.alloc_id();
        s.menus.insert(id, menu);
        id
    });
    Ok(GuiValue::Int(id as i64))
}

fn menu_lookup(id: u32, state: &State) -> Result<HMENU, String> {
    state
        .menus
        .get(&id)
        .copied()
        .ok_or_else(|| format!("invalid menu handle {id}"))
}

fn menu_add(args: &[GuiValue]) -> Result<GuiValue, String> {
    let menu_id = arg_int(args, 0)? as u32;
    let label = arg_str(args, 1)?;
    let command = arg_int(args, 2)?;
    let menu = with_state(|s| menu_lookup(menu_id, s))?;
    let label_w = wide(label);
    let ok = unsafe { AppendMenuW(menu, MF_STRING, command as usize, label_w.as_ptr()) };
    if ok == 0 {
        return Err("AppendMenuW failed".into());
    }
    Ok(GuiValue::Int(command as i64))
}

fn menu_sub(args: &[GuiValue]) -> Result<GuiValue, String> {
    let menu_id = arg_int(args, 0)? as u32;
    let label = arg_str(args, 1)?;
    let menu = with_state(|s| menu_lookup(menu_id, s))?;
    let sub = unsafe { CreatePopupMenu() };
    if sub.is_null() {
        return Err("CreatePopupMenu failed".into());
    }
    let label_w = wide(label);
    let ok = unsafe { AppendMenuW(menu, MF_POPUP | MF_STRING, sub as usize, label_w.as_ptr()) };
    if ok == 0 {
        unsafe { DestroyMenu(sub) };
        return Err("AppendMenuW failed".into());
    }
    let id = with_state(|s| {
        let id = s.alloc_id();
        s.menus.insert(id, sub);
        id
    });
    Ok(GuiValue::Int(id as i64))
}

fn menu_attach(args: &[GuiValue]) -> Result<GuiValue, String> {
    let win = arg_int(args, 0)? as u32;
    let menu_id = arg_int(args, 1)? as u32;
    let (hwnd, menu) = with_state(|s| Ok::<_, String>((s.hwnd(win)?, menu_lookup(menu_id, s)?)))?;
    unsafe {
        SetMenu(hwnd, menu);
        DrawMenuBar(hwnd);
    }
    Ok(GuiValue::Nil)
}

fn menu_flag(args: &[GuiValue], checked: bool, enabled: bool) -> Result<GuiValue, String> {
    let menu_id = arg_int(args, 0)? as u32;
    let command = arg_int(args, 1)?;
    let on = args[2].truthy();
    let menu = with_state(|s| menu_lookup(menu_id, s))?;
    unsafe {
        if checked {
            CheckMenuItem(
                menu,
                command as u32,
                MF_BYCOMMAND | if on { MF_CHECKED } else { MF_UNCHECKED },
            );
        }
        if enabled {
            EnableMenuItem(
                menu,
                command as u32,
                MF_BYCOMMAND | if on { 0 } else { 0x0000_0001 },
            );
        }
    }
    Ok(GuiValue::Nil)
}

fn window_op(args: &[GuiValue], op: &str) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let hwnd = with_state(|s| s.hwnd(id))?;
    unsafe {
        match op {
            "alive" => Ok(GuiValue::Bool(IsWindow(hwnd) != 0)),
            "show" => {
                ShowWindow(hwnd, if args[1].truthy() { SW_SHOW } else { SW_HIDE });
                Ok(GuiValue::Nil)
            }
            "close" => {
                let top_level = with_state(|s| s.obj(id).map(|o| o.parent == 0).unwrap_or(false));
                if top_level {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                } else {
                    // Child controls use their own window procedure, so no
                    // WM_DESTROY callback reaches our cleanup. Destroy the
                    // subtree here and drop its objects immediately.
                    DestroyWindow(hwnd);
                    if with_state(|s| s.objects.contains_key(&id)) {
                        cleanup_window(id);
                    }
                }
                Ok(GuiValue::Nil)
            }
            "destroy" => {
                DestroyWindow(hwnd);
                if with_state(|s| s.objects.contains_key(&id)) {
                    cleanup_window(id);
                }
                Ok(GuiValue::Nil)
            }
            "focus" => {
                SetFocus(hwnd);
                Ok(GuiValue::Nil)
            }
            "run" => {
                loop {
                    pump();
                    let ev = with_state(|s| s.events.pop_front());
                    match ev {
                        Some(e) if e.kind == "close" || e.kind == "destroy" => {
                            with_state(|s| s.events.push_front(e));
                            break;
                        }
                        Some(_) => {}
                        None => std::thread::sleep(Duration::from_millis(4)),
                    }
                }
                Ok(GuiValue::Nil)
            }
            "wait" => loop {
                pump();
                if let Some(ev) = with_state(|s| s.events.pop_front()) {
                    break Ok(ev.to_value());
                }
                std::thread::sleep(Duration::from_millis(4));
            },
            _ => Err(format!("unknown window operation `{op}`")),
        }
    }
}

fn pump() {
    let mut msg: MSG = unsafe { zeroed() };
    unsafe {
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn poll(args: &[GuiValue]) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let timeout = arg_int(args, 1)?;
    with_state(|s| s.obj(id).map(|_| ()))?;
    let start = Instant::now();
    loop {
        pump();
        if let Some(ev) = with_state(|s| s.events.pop_front()) {
            return Ok(ev.to_value());
        }
        if timeout >= 0 && start.elapsed() >= Duration::from_millis(timeout as u64) {
            return Ok(GuiValue::Nil);
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn parse_color(v: &GuiValue) -> Result<u32, String> {
    if let Some(n) = v.as_int() {
        return Ok(n as u32 & 0x00ff_ffff);
    }
    let Some(text) = v.as_str() else {
        return Err("expected a color integer or #rrggbb string".into());
    };
    let hex = text.trim().trim_start_matches('#');
    u32::from_str_radix(hex, 16)
        .map(|n| n & 0x00ff_ffff)
        .map_err(|_| format!("invalid color `{text}`"))
}

fn rebuild_font(id: u32) -> Result<(), String> {
    let (hwnd, face, size, bold, italic, old) = with_state(|s| {
        let o = s.obj(id)?;
        Ok::<_, String>((
            o.hwnd,
            o.style.face.clone(),
            o.style.size,
            o.style.bold,
            o.style.italic,
            o.style.font,
        ))
    })?;
    let face = if face.trim().is_empty() {
        "Segoe UI".to_string()
    } else {
        face
    };
    let height = if size > 0 { -size } else { -16 };
    let face_w = wide(&face);
    let font = unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            if bold { 700 } else { 400 },
            u32::from(italic),
            0,
            0,
            DEFAULT_CHARSET.into(),
            OUT_DEFAULT_PRECIS.into(),
            CLIP_DEFAULT_PRECIS.into(),
            CLEARTYPE_QUALITY.into(),
            DEFAULT_PITCH.into(),
            face_w.as_ptr(),
        )
    };
    if font.is_null() {
        return Err("CreateFontW failed".into());
    }
    unsafe {
        SendMessageW(hwnd, 0x0030 /* WM_SETFONT */, font as WPARAM, 1);
        if !old.is_null() {
            DeleteObject(old as _);
        }
    }
    with_state(|s| {
        if let Ok(o) = s.obj_mut(id) {
            o.style.font = font;
            o.style.face = face;
        }
    });
    Ok(())
}

fn apply_color(id: u32, fg: Option<u32>, bg: Option<u32>) -> Result<GuiValue, String> {
    let hwnd = with_state(|s| s.hwnd(id))?;
    with_state(|s| {
        if let Ok(o) = s.obj_mut(id) {
            if fg.is_some() {
                o.style.fg = fg;
            }
            if bg.is_some() {
                o.style.bg = bg;
            }
        }
        if let Some(color) = bg {
            if let Some(old) = s.brushes.remove(&id) {
                unsafe { DeleteObject(old as _) };
            }
            let brush = unsafe { CreateSolidBrush(color) };
            if !brush.is_null() {
                s.brushes.insert(id, brush);
            }
        }
    });
    unsafe { InvalidateRect(hwnd, null(), 1) };
    Ok(GuiValue::Nil)
}

fn set_range(id: u32, kind: &str, min: i32, max: i32) -> Result<GuiValue, String> {
    if min > max {
        return Err(format!(
            "invalid range: min {min} is greater than max {max}"
        ));
    }
    let hwnd = with_state(|s| s.hwnd(id))?;
    unsafe {
        match kind {
            "progress" => {
                SendMessageW(hwnd, PBM_SETRANGE32, min as WPARAM, max as LPARAM);
                SendMessageW(hwnd, PBM_SETPOS, min as WPARAM, 0);
            }
            "trackbar" | "slider" => {
                // TBM_SETRANGE packs both bounds into one 16-bit lParam.
                // Separate messages keep the full 32-bit range, including
                // negative minimums.
                SendMessageW(hwnd, TBM_SETRANGEMIN, 1, min as LPARAM);
                SendMessageW(hwnd, TBM_SETRANGEMAX, 1, max as LPARAM);
                SendMessageW(hwnd, TBM_SETPOS, 1, min as LPARAM);
            }
            "spin" | "updown" | "spinner" => {
                SendMessageW(
                    hwnd,
                    UDM_SETRANGE32,
                    min as u32 as WPARAM,
                    max as u32 as LPARAM,
                );
                SendMessageW(hwnd, UDM_SETPOS32, 0, min as LPARAM);
            }
            "scrollbar" => {
                SetScrollRange(hwnd, SB_CTL, min, max, 1);
                SetScrollPos(hwnd, SB_CTL, min, 1);
            }
            _ => return Err(format!("`{kind}` has no numeric range")),
        }
    }
    with_state(|s| {
        if let Ok(o) = s.obj_mut(id) {
            o.vmin = min;
            o.vmax = max;
        }
    });
    Ok(GuiValue::Nil)
}

fn set_text_of(id: u32, kind: &str, text: &str) -> Result<GuiValue, String> {
    let hwnd = with_state(|s| s.hwnd(id))?;
    match kind {
        "listbox" => {
            let mut buf = wide(text);
            unsafe {
                SendMessageW(hwnd, LB_ADDSTRING, 0, buf.as_mut_ptr() as LPARAM);
            }
        }
        "comboboxex" => {
            let mut buf = wide(text);
            let mut item = ComboBoxExItem {
                mask: CBEIF_TEXT,
                i_item: -1,
                psz_text: buf.as_mut_ptr(),
                cch_text_max: buf.len() as i32,
                i_image: 0,
                i_selected_image: 0,
                i_overlay: 0,
                i_indent: 0,
                l_param: 0,
            };
            unsafe {
                SendMessageW(hwnd, CBEM_INSERTITEMW, 0, &mut item as *mut _ as LPARAM);
            }
        }
        "combobox" | "dropdown" => {
            let mut buf = wide(text);
            unsafe {
                SendMessageW(hwnd, CB_ADDSTRING, 0, buf.as_mut_ptr() as LPARAM);
            }
        }
        _ => set_window_text(hwnd, text),
    }
    Ok(GuiValue::Nil)
}

fn prop_int(args: &[GuiValue], i: usize) -> Result<i32, String> {
    args[i]
        .as_int()
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| "expected an integer property value".into())
}

fn set_property(args: &[GuiValue]) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let prop = arg_str(args, 1)?.to_ascii_lowercase();
    let (hwnd, kind) = with_state(|s| {
        let o = s.obj(id)?;
        Ok::<_, String>((o.hwnd, o.kind.clone()))
    })?;
    match prop.as_str() {
        "text" | "title" | "caption" | "label" => {
            let text = arg_str(args, 2)?.to_string();
            set_text_of(id, &kind, &text)
        }
        "tooltip" => {
            let text = arg_str(args, 2)?.to_string();
            set_tooltip(id, &text)?;
            Ok(GuiValue::Nil)
        }
        "items" => {
            clear_items(id)?;
            match &args[2] {
                GuiValue::List(items) => {
                    for item in items {
                        let text = item
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| item.to_string());
                        let v = GuiValue::Str(text);
                        append_item(&[GuiValue::Int(id as i64), v], None)?;
                    }
                }
                other => {
                    for part in other.as_str().unwrap_or("").split('|') {
                        let v = GuiValue::Str(part.to_string());
                        append_item(&[GuiValue::Int(id as i64), v], None)?;
                    }
                }
            }
            Ok(GuiValue::Nil)
        }
        "columns" => {
            if kind != "listview" {
                return Err("`columns` is only valid for list views".into());
            }
            let columns: Vec<(String, i32)> = match &args[2] {
                GuiValue::List(items) => items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| match item {
                        GuiValue::Map(fields) => {
                            let title = fields
                                .iter()
                                .find(|(k, _)| k == "title" || k == "text")
                                .and_then(|(_, v)| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let width = fields
                                .iter()
                                .find(|(k, _)| k == "width")
                                .and_then(|(_, v)| v.as_int())
                                .unwrap_or(120) as i32;
                            (
                                if title.is_empty() {
                                    format!("Column {}", i + 1)
                                } else {
                                    title
                                },
                                width,
                            )
                        }
                        other => (other.as_str().unwrap_or("").to_string(), 120),
                    })
                    .collect(),
                other => other
                    .as_str()
                    .unwrap_or("")
                    .split('|')
                    .map(|name| (name.to_string(), 120))
                    .collect(),
            };
            let old = with_state(|s| s.obj(id).map(|o| o.columns).unwrap_or(0));
            for _ in 0..old {
                unsafe { SendMessageW(hwnd, LVM_DELETECOLUMN, 0, 0) };
            }
            for (index, (title, width)) in columns.iter().enumerate() {
                add_column(hwnd, index as i32, title, *width);
            }
            with_state(|s| {
                if let Ok(o) = s.obj_mut(id) {
                    o.columns = columns.len() as i32;
                }
            });
            Ok(GuiValue::Nil)
        }
        "parts" => {
            if kind != "statusbar" {
                return Err("`parts` is only valid for status bars".into());
            }
            let text = args[2].as_str().unwrap_or("");
            let parts: Vec<&str> = text.split('|').collect();
            let mut right: RECT = unsafe { zeroed() };
            unsafe { GetClientRect(hwnd, &mut right) };
            let width = (right.right - right.left).max(1);
            let mut edges = Vec::with_capacity(parts.len());
            for i in 0..parts.len() {
                edges.push(((width as i64 * (i as i64 + 1) / parts.len() as i64) as i32) as isize);
            }
            unsafe {
                SendMessageW(hwnd, SB_SETPARTS, parts.len(), edges.as_ptr() as LPARAM);
                for (i, part) in parts.iter().enumerate() {
                    let mut text_w = wide(part);
                    SendMessageW(hwnd, SB_SETTEXTW, i, text_w.as_mut_ptr() as LPARAM);
                }
            }
            Ok(GuiValue::Nil)
        }
        "value" => {
            let value = prop_int(args, 2)?;
            unsafe {
                match kind.as_str() {
                    "checkbox" | "radio" => {
                        SendMessageW(hwnd, BM_SETCHECK, usize::from(value != 0) as WPARAM, 0);
                    }
                    "progress" => {
                        SendMessageW(hwnd, PBM_SETPOS, value as WPARAM, 0);
                    }
                    "trackbar" | "slider" => {
                        SendMessageW(hwnd, TBM_SETPOS, 1, value as LPARAM);
                    }
                    "spin" | "updown" | "spinner" => {
                        SendMessageW(hwnd, UDM_SETPOS32, 0, value as LPARAM);
                    }
                    "scrollbar" => {
                        SetScrollPos(hwnd, SB_CTL, value, 1);
                    }
                    "date" | "datetime" | "time" => {
                        let seconds = args[2]
                            .as_int()
                            .ok_or_else(|| "expected an integer timestamp".to_string())?;
                        let mut st = epoch_to_systemtime(seconds)?;
                        let ok = SendMessageW(
                            hwnd,
                            DTM_SETSYSTEMTIME,
                            GDT_VALID as usize,
                            &mut st as *mut Systemtime as LPARAM,
                        );
                        if ok == 0 {
                            return Err("could not set date/time value".into());
                        }
                    }
                    _ => return Err(format!("`{kind}` has no numeric value")),
                }
            }
            Ok(GuiValue::Nil)
        }
        "checked" => {
            let on = args[2].truthy();
            unsafe { SendMessageW(hwnd, BM_SETCHECK, usize::from(on) as WPARAM, 0) };
            Ok(GuiValue::Nil)
        }
        "selected" | "selection" => {
            let index = prop_int(args, 2)?;
            if index < -1 {
                return Err(format!(
                    "selection index must be -1 (clear) or non-negative, got {index}"
                ));
            }
            unsafe {
                match kind.as_str() {
                    "combobox" | "dropdown" | "comboboxex" => {
                        SendMessageW(hwnd, CB_SETCURSEL, index.max(-1) as usize, 0);
                    }
                    "listbox" => {
                        SendMessageW(hwnd, LB_SETCURSEL, index.max(-1) as usize, 0);
                    }
                    "tab" | "tabs" => {
                        SendMessageW(hwnd, TCM_SETCURSEL, index.max(-1) as usize, 0);
                    }
                    "listview" => {
                        let item = Lvitem {
                            mask: LVIF_STATE,
                            i_item: index,
                            i_sub_item: 0,
                            state: if index < 0 {
                                0
                            } else {
                                LVIS_SELECTED | LVIS_FOCUSED
                            },
                            state_mask: LVIS_SELECTED | LVIS_FOCUSED,
                            psz_text: null_mut(),
                            cch_text_max: 0,
                            i_image: 0,
                            l_param: 0,
                            i_indent: 0,
                            i_group_id: 0,
                            c_columns: 0,
                            pu_columns: null_mut(),
                            i_group: 0,
                        };
                        SendMessageW(
                            hwnd,
                            LVM_SETITEMSTATE,
                            index as WPARAM,
                            &item as *const Lvitem as LPARAM,
                        );
                    }
                    "treeview" => {
                        let handle = if index < 0 {
                            0
                        } else {
                            with_state(|s| s.obj(id).map(|o| o.items.get(index as usize).copied()))?
                                .ok_or_else(|| format!("invalid tree item index {index}"))?
                        };
                        SendMessageW(hwnd, TVM_SELECTITEM, TVGN_CARET as usize, handle);
                    }
                    _ => return Err(format!("`{kind}` has no selectable items")),
                }
            }
            Ok(GuiValue::Nil)
        }
        "file" if kind == "animate" => {
            let path = arg_str(args, 2)?;
            let mut path_w = wide(path);
            let ok = unsafe {
                SendMessageW(
                    hwnd,
                    ACM_OPENW,
                    0,
                    if path_w.is_empty() {
                        0
                    } else {
                        path_w.as_mut_ptr() as LPARAM
                    },
                )
            };
            if ok == 0 {
                return Err(format!("could not open animation `{path}`"));
            }
            Ok(GuiValue::Nil)
        }
        "play" => {
            if kind != "animate" {
                return Err(format!("`play` is not valid for `{kind}`"));
            }
            let ok = if args[2].truthy() {
                unsafe { SendMessageW(hwnd, ACM_PLAY, 1, 0) }
            } else {
                unsafe { SendMessageW(hwnd, ACM_STOP, 0, 0) }
            };
            if ok == 0 {
                return Err("could not control animation playback".into());
            }
            Ok(GuiValue::Nil)
        }
        "enabled" => {
            unsafe { EnableWindow(hwnd, i32::from(args[2].truthy())) };
            Ok(GuiValue::Nil)
        }
        "visible" => {
            unsafe { ShowWindow(hwnd, if args[2].truthy() { SW_SHOW } else { SW_HIDE }) };
            Ok(GuiValue::Nil)
        }
        "x" | "y" | "width" | "height" => {
            let value = prop_int(args, 2)?;
            let r = rect_of(hwnd);
            let (x, y, w, h) = (r.left, r.top, r.right - r.left, r.bottom - r.top);
            unsafe {
                match prop.as_str() {
                    "x" => SetWindowPos(
                        hwnd,
                        null_mut(),
                        value,
                        y,
                        w,
                        h,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    ),
                    "y" => SetWindowPos(
                        hwnd,
                        null_mut(),
                        x,
                        value,
                        w,
                        h,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    ),
                    "width" => SetWindowPos(
                        hwnd,
                        null_mut(),
                        x,
                        y,
                        value,
                        h,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    ),
                    _ => SetWindowPos(
                        hwnd,
                        null_mut(),
                        x,
                        y,
                        w,
                        value,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    ),
                }
            };
            Ok(GuiValue::Nil)
        }
        "rect" => {
            let mut nums = [0i32; 4];
            let source = match &args[2] {
                GuiValue::List(items) => items,
                _ => return Err("`rect` expects a list of four numbers".into()),
            };
            for (i, slot) in nums.iter_mut().enumerate() {
                *slot = source
                    .get(i)
                    .and_then(GuiValue::as_int)
                    .ok_or_else(|| "`rect` expects a list of four numbers".to_string())?
                    as i32;
            }
            set_rect(hwnd, nums[0], nums[1], nums[2], nums[3]);
            Ok(GuiValue::Nil)
        }
        "font" | "font_face" | "face" => {
            let face = arg_str(args, 2)?.to_string();
            with_state(|s| {
                if let Ok(o) = s.obj_mut(id) {
                    o.style.face = face;
                }
            });
            rebuild_font(id).map(|_| GuiValue::Nil)
        }
        "font_size" | "size" => {
            let size = prop_int(args, 2)?;
            with_state(|s| {
                if let Ok(o) = s.obj_mut(id) {
                    o.style.size = size;
                }
            });
            rebuild_font(id).map(|_| GuiValue::Nil)
        }
        "bold" => {
            let on = args[2].truthy();
            with_state(|s| {
                if let Ok(o) = s.obj_mut(id) {
                    o.style.bold = on;
                }
            });
            rebuild_font(id).map(|_| GuiValue::Nil)
        }
        "italic" => {
            let on = args[2].truthy();
            with_state(|s| {
                if let Ok(o) = s.obj_mut(id) {
                    o.style.italic = on;
                }
            });
            rebuild_font(id).map(|_| GuiValue::Nil)
        }
        "color" | "foreground" | "fg" => {
            let color = parse_color(&args[2])?;
            apply_color(id, Some(color), None)
        }
        "background" | "bg" => {
            let color = parse_color(&args[2])?;
            apply_color(id, None, Some(color))
        }
        "min" => {
            let min = prop_int(args, 2)?;
            let max = with_state(|s| s.obj(id).map(|o| o.vmax).unwrap_or(100));
            set_range(id, &kind, min, max)
        }
        "max" => {
            let max = prop_int(args, 2)?;
            let min = with_state(|s| s.obj(id).map(|o| o.vmin).unwrap_or(0));
            set_range(id, &kind, min, max)
        }
        "readonly" | "read_only" => {
            if !is_edit_control(&kind) {
                return Err(format!(
                    "`readonly` is only valid for edit controls, not `{kind}`"
                ));
            }
            let on = args[2].truthy();
            unsafe { SendMessageW(hwnd, EM_SETREADONLY, usize::from(on) as WPARAM, 0) };
            Ok(GuiValue::Nil)
        }
        "max_length" | "maxlength" => {
            let n = prop_int(args, 2)?;
            if n < 0 {
                return Err(format!("max_length must not be negative, got {n}"));
            }
            if !is_edit_control(&kind) {
                return Err(format!(
                    "`max_length` is only valid for edit controls, not `{kind}`"
                ));
            }
            unsafe { SendMessageW(hwnd, EM_SETLIMITTEXT, n as usize, 0) };
            Ok(GuiValue::Nil)
        }
        "image" => {
            let path = arg_str(args, 2)?;
            let path_w = wide(path);
            let (image_type, msg) = match kind.as_str() {
                "icon" => (IMAGE_ICON, 0x0172u32),
                _ => (IMAGE_BITMAP, 0x0172u32),
            };
            let image = unsafe {
                LoadImageW(
                    null_mut(),
                    path_w.as_ptr(),
                    image_type,
                    0,
                    0,
                    LR_LOADFROMFILE,
                )
            };
            if image.is_null() {
                return Err(format!("could not load image `{path}`"));
            }
            unsafe { SendMessageW(hwnd, msg, image_type as usize, image as LPARAM) };
            Ok(GuiValue::Nil)
        }
        other => Err(format!(
            "unknown or unsupported property `{other}` for `{kind}`"
        )),
    }
}

fn item_texts(id: u32) -> Result<Vec<GuiValue>, String> {
    let (hwnd, kind) = with_state(|s| {
        let o = s.obj(id)?;
        Ok::<_, String>((o.hwnd, o.kind.clone()))
    })?;
    let mut out = Vec::new();
    match kind.as_str() {
        "comboboxex" => {
            let count = unsafe { SendMessageW(hwnd, CB_GETCOUNT, 0, 0) };
            for i in 0..count {
                out.push(GuiValue::Str(comboex_item_text(hwnd, i as i32)));
            }
        }
        "combobox" | "dropdown" | "listbox" => {
            let count = unsafe {
                SendMessageW(
                    hwnd,
                    if kind == "listbox" {
                        LB_GETCOUNT
                    } else {
                        CB_GETCOUNT
                    },
                    0,
                    0,
                )
            };
            for i in 0..count {
                let mut buf = [0u16; 512];
                let n = unsafe {
                    SendMessageW(
                        hwnd,
                        if kind == "listbox" {
                            LB_GETTEXT
                        } else {
                            CB_GETLBTEXT
                        },
                        i as usize,
                        buf.as_mut_ptr() as LPARAM,
                    )
                };
                out.push(GuiValue::Str(from_wide(buf.as_ptr(), n.max(0) as usize)));
            }
        }
        "tab" | "tabs" => {
            let count = unsafe { SendMessageW(hwnd, TCM_GETITEMCOUNT, 0, 0) };
            for i in 0..count {
                let mut buf = [0u16; 256];
                let mut item = Tcitem {
                    mask: TCIF_TEXT,
                    dw_state: 0,
                    dw_state_mask: 0,
                    psz_text: buf.as_mut_ptr(),
                    cch_text_max: buf.len() as i32 - 1,
                    i_image: 0,
                    l_param: 0,
                };
                unsafe {
                    SendMessageW(
                        hwnd,
                        TCM_GETITEMW,
                        i as usize,
                        &mut item as *mut Tcitem as LPARAM,
                    )
                };
                let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
                out.push(GuiValue::Str(from_wide(buf.as_ptr(), n)));
            }
        }
        "treeview" => {
            let handles = with_state(|s| s.obj(id).map(|o| o.items.clone()).unwrap_or_default());
            for handle in handles {
                out.push(GuiValue::Str(tree_item_text(hwnd, handle)));
            }
        }
        "header" => {
            let count = unsafe { SendMessageW(hwnd, HDM_GETITEMCOUNT, 0, 0) };
            for i in 0..count {
                let mut buf = [0u16; 512];
                let mut item = Hditem {
                    mask: HDI_TEXT,
                    cxy: 0,
                    psz_text: buf.as_mut_ptr(),
                    hbm: 0,
                    cch_text_max: buf.len() as i32 - 1,
                    fmt: 0,
                    l_param: 0,
                    i_image: 0,
                    i_order: 0,
                    type_: 0,
                    pv_filter: null_mut(),
                    state: 0,
                };
                unsafe {
                    SendMessageW(
                        hwnd,
                        HDM_GETITEMW,
                        i as usize,
                        &mut item as *mut Hditem as LPARAM,
                    );
                }
                let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
                out.push(GuiValue::Str(from_wide(buf.as_ptr(), n)));
            }
        }
        "rebar" => {
            let count = unsafe { SendMessageW(hwnd, RB_GETBANDCOUNT, 0, 0) };
            for i in 0..count {
                let mut buf = [0u16; 512];
                let mut band: RebarBand = unsafe { zeroed() };
                band.cb_size = size_of::<RebarBand>() as u32;
                band.f_mask = RBBIM_TEXT;
                band.lp_text = buf.as_mut_ptr();
                band.cch = buf.len() as u32 - 1;
                unsafe {
                    SendMessageW(
                        hwnd,
                        RB_GETBANDINFOW,
                        i as usize,
                        &mut band as *mut RebarBand as LPARAM,
                    );
                }
                let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
                out.push(GuiValue::Str(from_wide(buf.as_ptr(), n)));
            }
        }
        "listview" => {
            let count = unsafe { SendMessageW(hwnd, LVM_GETITEMCOUNT, 0, 0) };
            let mut column_count = with_state(|s| s.obj(id).map(|o| o.columns).unwrap_or(1));
            if column_count <= 0 {
                column_count = 1;
            }
            for row in 0..count {
                let mut cols = Vec::new();
                for col in 0..column_count {
                    let mut buf = [0u16; 512];
                    let mut item = Lvitem {
                        mask: LVIF_TEXT,
                        i_item: row as i32,
                        i_sub_item: col,
                        state: 0,
                        state_mask: 0,
                        psz_text: buf.as_mut_ptr(),
                        cch_text_max: buf.len() as i32 - 1,
                        i_image: 0,
                        l_param: 0,
                        i_indent: 0,
                        i_group_id: 0,
                        c_columns: 0,
                        pu_columns: null_mut(),
                        i_group: 0,
                    };
                    unsafe {
                        SendMessageW(
                            hwnd,
                            LVM_GETITEMTEXTW,
                            row as usize,
                            &mut item as *mut Lvitem as LPARAM,
                        )
                    };
                    cols.push(from_wide(
                        buf.as_ptr(),
                        buf.iter().position(|c| *c == 0).unwrap_or(0),
                    ));
                }
                out.push(GuiValue::Str(cols.join("\t")));
            }
        }
        _ => {}
    }
    Ok(out)
}

fn tree_item_text(hwnd: HWND, handle: isize) -> String {
    let mut buf = [0u16; 512];
    let mut item = Tvitem {
        mask: TVIF_TEXT,
        h_item: handle,
        state: 0,
        state_mask: 0,
        psz_text: buf.as_mut_ptr(),
        cch_text_max: buf.len() as i32 - 1,
        i_image: 0,
        i_selected_image: 0,
        c_children: 0,
        l_param: 0,
    };
    unsafe {
        SendMessageW(hwnd, TVM_GETITEMW, 0, &mut item as *mut Tvitem as LPARAM);
    }
    let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
    from_wide(buf.as_ptr(), n)
}

fn get_property(args: &[GuiValue]) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let prop = arg_str(args, 1)?.to_ascii_lowercase();
    let (hwnd, kind, style) = with_state(|s| {
        let o = s.obj(id)?;
        Ok::<_, String>((o.hwnd, o.kind.clone(), o.style.clone()))
    })?;
    let value = match prop.as_str() {
        "text" | "title" | "caption" | "label" => match kind.as_str() {
            "combobox" | "dropdown" | "comboboxex" | "listbox"
                if args.len() > 2 && args[2].truthy() =>
            {
                GuiValue::Str(selected_text(hwnd, &kind))
            }
            _ => GuiValue::Str(get_text(hwnd)),
        },
        "selected_text" => GuiValue::Str(selected_text(hwnd, &kind)),
        "value" => match kind.as_str() {
            "checkbox" | "radio" => {
                GuiValue::Bool((unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) }) as u32 & 0x3 == 1)
            }
            "progress" => GuiValue::Int(unsafe { SendMessageW(hwnd, PBM_GETPOS, 0, 0) } as i64),
            "trackbar" | "slider" => {
                GuiValue::Int(unsafe { SendMessageW(hwnd, TBM_GETPOS, 0, 0) } as i64)
            }
            "spin" | "updown" | "spinner" => {
                GuiValue::Int(unsafe { SendMessageW(hwnd, UDM_GETPOS32, 0, 0) } as i64)
            }
            "scrollbar" => GuiValue::Int(unsafe { GetScrollPos(hwnd, SB_CTL) } as i64),
            "date" | "datetime" | "time" => {
                let mut st: Systemtime = unsafe { zeroed() };
                let status = unsafe {
                    SendMessageW(
                        hwnd,
                        DTM_GETSYSTEMTIME,
                        0,
                        &mut st as *mut Systemtime as LPARAM,
                    )
                };
                if status as u32 != GDT_VALID {
                    GuiValue::Nil
                } else {
                    GuiValue::Int(systemtime_to_epoch(&st))
                }
            }
            "combobox" | "dropdown" | "comboboxex" => {
                GuiValue::Int(unsafe { SendMessageW(hwnd, CB_GETCURSEL, 0, 0) } as i64)
            }
            "listbox" => GuiValue::Int(unsafe { SendMessageW(hwnd, LB_GETCURSEL, 0, 0) } as i64),
            _ => GuiValue::Str(get_text(hwnd)),
        },
        "checked" => {
            GuiValue::Bool((unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) }) as u32 & 0x3 == 1)
        }
        "selected" | "selection" => GuiValue::Int(selected_index(hwnd, &kind) as i64),
        "count" => item_count(id)?,
        "enabled" => GuiValue::Bool(unsafe { IsWindowEnabled(hwnd) } != 0),
        "visible" => GuiValue::Bool(unsafe { IsWindowVisible(hwnd) } != 0),
        "x" | "y" | "width" | "height" => {
            let r = rect_of(hwnd);
            GuiValue::Int(match prop.as_str() {
                "x" => r.left,
                "y" => r.top,
                "width" => r.right - r.left,
                _ => r.bottom - r.top,
            } as i64)
        }
        "rect" => {
            let r = rect_of(hwnd);
            GuiValue::List(vec![
                GuiValue::Int(r.left as i64),
                GuiValue::Int(r.top as i64),
                GuiValue::Int((r.right - r.left) as i64),
                GuiValue::Int((r.bottom - r.top) as i64),
            ])
        }
        "font" | "font_face" | "face" => GuiValue::Str(if style.face.is_empty() {
            "Segoe UI".into()
        } else {
            style.face
        }),
        "font_size" | "size" => GuiValue::Int(if style.size > 0 { style.size } else { 16 } as i64),
        "bold" => GuiValue::Bool(style.bold),
        "italic" => GuiValue::Bool(style.italic),
        "color" | "foreground" | "fg" => GuiValue::Int(style.fg.unwrap_or(0) as i64),
        "background" | "bg" => GuiValue::Int(style.bg.unwrap_or(0) as i64),
        "min" => GuiValue::Int(with_state(|s| s.obj(id).map(|o| o.vmin).unwrap_or(0)) as i64),
        "max" => GuiValue::Int(with_state(|s| s.obj(id).map(|o| o.vmax).unwrap_or(100)) as i64),
        "items" => GuiValue::List(item_texts(id)?),
        "tooltip" => GuiValue::Str(with_state(|s| {
            s.obj(id)
                .map(|o| o.tooltip_text.clone())
                .unwrap_or_default()
        })),
        "kind" => GuiValue::Str(kind),
        "parent" => GuiValue::Int(with_state(|s| s.obj(id).map(|o| o.parent).unwrap_or(0)) as i64),
        other => return Err(format!("unknown or unsupported property `{other}`")),
    };
    Ok(value)
}

fn num_at(list: &[GuiValue], i: usize, default: i32) -> i32 {
    list.get(i)
        .and_then(GuiValue::as_int)
        .unwrap_or(default as i64) as i32
}

fn str_at(list: &[GuiValue], i: usize) -> String {
    list.get(i)
        .and_then(GuiValue::as_str)
        .unwrap_or("")
        .to_string()
}

fn draw_op(args: &[GuiValue]) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let op = arg_str(args, 1)?.to_ascii_lowercase();
    let params: &[GuiValue] = match &args[2] {
        GuiValue::List(items) => items,
        _ => return Err("`gui_draw` expects a list of drawing parameters".into()),
    };
    let hwnd = with_state(|s| s.hwnd(id))?;
    let draw = match op.as_str() {
        "clear" => DrawOp::Clear(parse_color(params.first().unwrap_or(&GuiValue::Int(0)))?),
        "rect" | "rectangle" => DrawOp::Rect(
            num_at(params, 0, 0),
            num_at(params, 1, 0),
            num_at(params, 2, 0),
            num_at(params, 3, 0),
            parse_color(params.get(4).unwrap_or(&GuiValue::Int(0xffffff)))?,
            params.get(5).map(GuiValue::truthy).unwrap_or(true),
        ),
        "line" => DrawOp::Line(
            num_at(params, 0, 0),
            num_at(params, 1, 0),
            num_at(params, 2, 0),
            num_at(params, 3, 0),
            parse_color(params.get(4).unwrap_or(&GuiValue::Int(0xffffff)))?,
            num_at(params, 5, 1).max(1),
        ),
        "ellipse" | "circle" => DrawOp::Ellipse(
            num_at(params, 0, 0),
            num_at(params, 1, 0),
            num_at(params, 2, 0),
            num_at(params, 3, 0),
            parse_color(params.get(4).unwrap_or(&GuiValue::Int(0xffffff)))?,
            params.get(5).map(GuiValue::truthy).unwrap_or(true),
        ),
        "text" => DrawOp::Text(
            num_at(params, 0, 0),
            num_at(params, 1, 0),
            str_at(params, 2),
            parse_color(params.get(3).unwrap_or(&GuiValue::Int(0xffffff)))?,
            num_at(params, 4, 16).max(1),
        ),
        "pixel" => DrawOp::Pixel(
            num_at(params, 0, 0),
            num_at(params, 1, 0),
            parse_color(params.get(2).unwrap_or(&GuiValue::Int(0xffffff)))?,
        ),
        other => return Err(format!("unknown drawing operation `{other}`")),
    };
    with_state(|s| s.draws.entry(id).or_default().push(draw));
    unsafe { InvalidateRect(hwnd, null(), 1) };
    Ok(GuiValue::Nil)
}

fn paint_canvas(id: u32, hwnd: HWND, hdc: HDC) {
    let (ops, bg) = with_state(|s| {
        (
            s.draws.get(&id).cloned().unwrap_or_default(),
            s.obj(id).ok().and_then(|o| o.style.bg),
        )
    });
    unsafe {
        if let Some(color) = bg {
            let mut r: RECT = zeroed();
            GetClientRect(hwnd, &mut r);
            let brush = CreateSolidBrush(color);
            let old = SelectObject(hdc, brush as _);
            FillRect(hdc, &r, brush);
            SelectObject(hdc, old);
            DeleteObject(brush as _);
        }
        for op in ops {
            match op {
                DrawOp::Clear(color) => {
                    let mut r: RECT = zeroed();
                    GetClientRect(hwnd, &mut r);
                    let brush = CreateSolidBrush(color);
                    FillRect(hdc, &r, brush);
                    DeleteObject(brush as _);
                }
                DrawOp::Rect(x, y, w, h, color, fill) => {
                    if fill {
                        let brush = CreateSolidBrush(color);
                        let pen = CreatePen(PS_SOLID, 1, color);
                        let old_b = SelectObject(hdc, brush as _);
                        let old_p = SelectObject(hdc, pen as _);
                        Rectangle(hdc, x, y, x + w, y + h);
                        SelectObject(hdc, old_b);
                        SelectObject(hdc, old_p);
                        DeleteObject(brush as _);
                        DeleteObject(pen as _);
                    } else {
                        let pen = CreatePen(PS_SOLID, 1, color);
                        let old = SelectObject(hdc, pen as _);
                        let brush = GetStockObject(5 /* NULL_BRUSH */);
                        let old_b = SelectObject(hdc, brush);
                        Rectangle(hdc, x, y, x + w, y + h);
                        SelectObject(hdc, old);
                        SelectObject(hdc, old_b);
                        DeleteObject(pen as _);
                    }
                }
                DrawOp::Line(x1, y1, x2, y2, color, width) => {
                    let pen = CreatePen(PS_SOLID, width, color);
                    let old = SelectObject(hdc, pen as _);
                    MoveToEx(hdc, x1, y1, null_mut());
                    LineTo(hdc, x2, y2);
                    SelectObject(hdc, old);
                    DeleteObject(pen as _);
                }
                DrawOp::Ellipse(x, y, w, h, color, fill) => {
                    let pen = CreatePen(PS_SOLID, 1, color);
                    let old_p = SelectObject(hdc, pen as _);
                    if fill {
                        let brush = CreateSolidBrush(color);
                        let old_b = SelectObject(hdc, brush as _);
                        Ellipse(hdc, x, y, x + w, y + h);
                        SelectObject(hdc, old_b);
                        DeleteObject(brush as _);
                    } else {
                        let brush = GetStockObject(5 /* NULL_BRUSH */);
                        let old_b = SelectObject(hdc, brush);
                        Ellipse(hdc, x, y, x + w, y + h);
                        SelectObject(hdc, old_b);
                    }
                    SelectObject(hdc, old_p);
                    DeleteObject(pen as _);
                }
                DrawOp::Text(x, y, text, color, size) => {
                    let face = wide("Segoe UI");
                    let font = CreateFontW(
                        -size,
                        0,
                        0,
                        0,
                        400,
                        0,
                        0,
                        0,
                        DEFAULT_CHARSET.into(),
                        OUT_DEFAULT_PRECIS.into(),
                        CLIP_DEFAULT_PRECIS.into(),
                        CLEARTYPE_QUALITY.into(),
                        DEFAULT_PITCH.into(),
                        face.as_ptr(),
                    );
                    let old = SelectObject(hdc, font as _);
                    SetTextColor(hdc, color);
                    SetBkMode(hdc, TRANSPARENT as i32);
                    let text_w = wide(&text);
                    let mut r = RECT {
                        left: x,
                        top: y,
                        right: x + 4000,
                        bottom: y + size,
                    };
                    DrawTextW(
                        hdc,
                        text_w.as_ptr(),
                        -1,
                        &mut r,
                        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                    );
                    SelectObject(hdc, old);
                    DeleteObject(font as _);
                }
                DrawOp::Pixel(x, y, color) => {
                    SetPixelV(hdc, x, y, color);
                }
            }
        }
    }
}

fn set_timer(args: &[GuiValue]) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let ms = arg_int(args, 1)?;
    let hwnd = with_state(|s| s.hwnd(id))?;
    let timer = with_state(|s| s.alloc_timer());
    if unsafe { SetTimer(hwnd, timer as usize, ms.max(1) as u32, None) } == 0 {
        return Err("SetTimer failed".into());
    }
    Ok(GuiValue::Int(timer as i64))
}

fn stop_timer(args: &[GuiValue]) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let timer = arg_int(args, 1)? as u32;
    let hwnd = with_state(|s| s.hwnd(id))?;
    unsafe { KillTimer(hwnd, timer as usize) };
    Ok(GuiValue::Nil)
}

fn clipboard_set(args: &[GuiValue]) -> Result<GuiValue, String> {
    let text = arg_str(args, 0)?;
    let text_w = wide(text);
    let bytes = text_w.len() * std::mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return Err("could not open the clipboard".into());
        }
        EmptyClipboard();
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if mem.is_null() {
            CloseClipboard();
            return Err("could not allocate clipboard memory".into());
        }
        let dst = GlobalLock(mem);
        std::ptr::copy_nonoverlapping(text_w.as_ptr(), dst as *mut u16, text_w.len());
        GlobalUnlock(mem);
        if SetClipboardData(13 /* CF_UNICODETEXT */, mem).is_null() {
            CloseClipboard();
            return Err("could not set clipboard text".into());
        }
        CloseClipboard();
    }
    Ok(GuiValue::Nil)
}

fn clipboard_get(_args: &[GuiValue]) -> Result<GuiValue, String> {
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return Ok(GuiValue::Str(String::new()));
        }
        let handle = GetClipboardData(13 /* CF_UNICODETEXT */);
        if handle.is_null() {
            CloseClipboard();
            return Ok(GuiValue::Str(String::new()));
        }
        let ptr = GlobalLock(handle) as *const u16;
        let mut len = 0usize;
        if !ptr.is_null() {
            while *ptr.add(len) != 0 {
                len += 1;
                if len > 64 * 1024 {
                    break;
                }
            }
        }
        let text = if ptr.is_null() {
            String::new()
        } else {
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        };
        if !ptr.is_null() {
            GlobalUnlock(handle);
        }
        CloseClipboard();
        Ok(GuiValue::Str(text))
    }
}

fn file_filter(filter: &str) -> Vec<u16> {
    let mut parts: Vec<&str> = filter.split('|').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        parts = vec!["All files", "*.*"];
    }
    if parts.len() % 2 == 1 {
        parts.push("*.*");
    }
    let mut out = Vec::new();
    for part in parts {
        out.extend(part.encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

fn dialog_open_file(args: &[GuiValue], save: bool) -> Result<GuiValue, String> {
    let owner = arg_int(args, 0)? as u32;
    let filter = arg_str(args, 1)?;
    let initial = if save {
        arg_str(args, 2)?.to_string()
    } else {
        String::new()
    };
    let owner_hwnd = if owner == 0 {
        null_mut()
    } else {
        with_state(|s| s.hwnd(owner)).unwrap_or(null_mut())
    };
    let mut file = vec![0u16; 1024];
    let mut initial_w = wide(&initial);
    if initial_w.len() <= file.len() {
        file[..initial_w.len()].copy_from_slice(&initial_w);
    }
    let mut filter = file_filter(filter);
    let mut ofn: OPENFILENAMEW = unsafe { zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner_hwnd;
    ofn.lpstrFilter = filter.as_mut_ptr();
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrTitle = initial_w.as_mut_ptr();
    ofn.Flags = OFN_EXPLORER | OFN_PATHMUSTEXIST;
    if save {
        ofn.Flags |= OFN_OVERWRITEPROMPT;
    } else {
        ofn.Flags |= OFN_FILEMUSTEXIST;
    }
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut ofn)
        } else {
            GetOpenFileNameW(&mut ofn)
        }
    };
    if ok == 0 {
        return Ok(GuiValue::Str(String::new()));
    }
    let len = file.iter().position(|c| *c == 0).unwrap_or(0);
    Ok(GuiValue::Str(String::from_utf16_lossy(&file[..len])))
}

fn pick_folder(args: &[GuiValue]) -> Result<GuiValue, String> {
    let title = arg_str(args, 0)?;
    let title_w = wide(title);
    let mut display = [0u16; 1024];
    let mut bi: BROWSEINFOW = unsafe { zeroed() };
    bi.hwndOwner = null_mut();
    bi.lpszTitle = title_w.as_ptr();
    bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
    bi.pszDisplayName = display.as_mut_ptr();
    let pidl = unsafe { SHBrowseForFolderW(&bi) };
    if pidl.is_null() {
        return Ok(GuiValue::Str(String::new()));
    }
    let mut path = [0u16; 1024];
    let ok = unsafe { SHGetPathFromIDListW(pidl, path.as_mut_ptr()) };
    unsafe { CoTaskMemFree(pidl as *const c_void) };
    if ok == 0 {
        return Ok(GuiValue::Str(String::new()));
    }
    let len = path.iter().position(|c| *c == 0).unwrap_or(0);
    Ok(GuiValue::Str(String::from_utf16_lossy(&path[..len])))
}

fn pick_color(args: &[GuiValue]) -> Result<GuiValue, String> {
    let initial = parse_color(&args[0])?;
    let mut custom = [0u32; 16];
    let mut cc: CHOOSECOLORW = unsafe { zeroed() };
    cc.lStructSize = size_of::<CHOOSECOLORW>() as u32;
    cc.hwndOwner = null_mut();
    cc.rgbResult = initial;
    cc.lpCustColors = custom.as_mut_ptr();
    cc.Flags = 0x1 | 0x2; // CC_RGBINIT | CC_FULLOPEN
    if unsafe { ChooseColorW(&mut cc) } == 0 {
        return Ok(GuiValue::Int(-1));
    }
    Ok(GuiValue::Int(cc.rgbResult as i64))
}

fn pick_font(_args: &[GuiValue]) -> Result<GuiValue, String> {
    let mut logfont: LOGFONTW = unsafe { zeroed() };
    let face = wide("Segoe UI");
    for (slot, ch) in logfont.lfFaceName.iter_mut().zip(face.iter().take(31)) {
        *slot = *ch;
    }
    logfont.lfHeight = -16;
    let mut cf: CHOOSEFONTW = unsafe { zeroed() };
    cf.lStructSize = size_of::<CHOOSEFONTW>() as u32;
    cf.hwndOwner = null_mut();
    cf.lpLogFont = &mut logfont;
    cf.Flags = 0x1 | 0x100; // CF_SCREENFONTS | CF_EFFECTS
    if unsafe { ChooseFontW(&mut cf) } == 0 {
        return Ok(GuiValue::Map(Vec::new()));
    }
    let len = logfont
        .lfFaceName
        .iter()
        .position(|c| *c == 0)
        .unwrap_or(logfont.lfFaceName.len());
    Ok(GuiValue::Map(vec![
        (
            "name".into(),
            GuiValue::Str(String::from_utf16_lossy(&logfont.lfFaceName[..len])),
        ),
        ("size".into(), GuiValue::Int(i64::from(cf.iPointSize / 10))),
        ("bold".into(), GuiValue::Bool(logfont.lfWeight >= 700)),
        ("italic".into(), GuiValue::Bool(logfont.lfItalic != 0)),
        ("color".into(), GuiValue::Int(cf.rgbColors as i64)),
    ]))
}

fn message_box(args: &[GuiValue]) -> Result<GuiValue, String> {
    let title = arg_str(args, 0)?;
    let text = arg_str(args, 1)?;
    let kind = arg_str(args, 2)?.to_ascii_lowercase();
    let flags = match kind.as_str() {
        "error" | "err" => MB_OK | MB_ICONERROR,
        "warning" | "warn" => MB_OK | MB_ICONWARNING,
        "info" | "information" => MB_OK | MB_ICONINFORMATION,
        "question" | "yesno" | "yes_no" => MB_YESNO | MB_ICONQUESTION,
        "okcancel" | "ok_cancel" => MB_OKCANCEL | MB_ICONQUESTION,
        _ => MB_OK,
    };
    let title_w = wide(title);
    let text_w = wide(text);
    let result = unsafe { MessageBoxW(null_mut(), text_w.as_ptr(), title_w.as_ptr(), flags) };
    Ok(GuiValue::Int(result as i64))
}

fn send_message(args: &[GuiValue]) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let hwnd = with_state(|s| s.hwnd(id))?;
    let parts = match &args[1] {
        GuiValue::List(items) => items,
        _ => return Err("`gui_send` expects [message, wparam, lparam]".into()),
    };
    let msg = num_at(parts, 0, 0) as u32;
    let wparam = num_at(parts, 1, 0) as isize;
    let lparam = num_at(parts, 2, 0) as isize;
    let result = unsafe { SendMessageW(hwnd, msg, wparam as usize, lparam) };
    Ok(GuiValue::Int(result as i64))
}

fn screen_size(_args: &[GuiValue]) -> Result<GuiValue, String> {
    unsafe {
        Ok(GuiValue::List(vec![
            GuiValue::Int(GetSystemMetrics(SM_CXSCREEN) as i64),
            GuiValue::Int(GetSystemMetrics(SM_CYSCREEN) as i64),
        ]))
    }
}

fn cursor_pos(_args: &[GuiValue]) -> Result<GuiValue, String> {
    let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut p);
    }
    Ok(GuiValue::List(vec![
        GuiValue::Int(p.x as i64),
        GuiValue::Int(p.y as i64),
    ]))
}

fn dpi(args: &[GuiValue]) -> Result<GuiValue, String> {
    let id = arg_int(args, 0)? as u32;
    let hwnd = if id == 0 {
        null_mut()
    } else {
        with_state(|s| s.hwnd(id)).unwrap_or(null_mut())
    };
    let hdc = unsafe { GetDC(hwnd) };
    let value = unsafe { GetDeviceCaps(hdc, LOGPIXELSY as i32) };
    unsafe { ReleaseDC(hwnd, hdc) };
    Ok(GuiValue::Int(value as i64))
}

fn beep(_args: &[GuiValue]) -> Result<GuiValue, String> {
    unsafe { MessageBeep(MB_OK) };
    Ok(GuiValue::Nil)
}

fn add_to(args: &[GuiValue]) -> Result<GuiValue, String> {
    let parent = arg_int(args, 0)? as u32;
    let child = arg_int(args, 1)? as u32;
    let (parent_hwnd, child_hwnd) =
        with_state(|s| Ok::<_, String>((s.hwnd(parent)?, s.hwnd(child)?)))?;
    unsafe { SetParent(child_hwnd, parent_hwnd) };
    with_state(|s| {
        if let Ok(o) = s.obj_mut(child) {
            o.parent = parent;
        }
    });
    Ok(GuiValue::Nil)
}

fn window_of(hwnd: HWND) -> u32 {
    with_state(|s| {
        let mut id = s.id_for_hwnd(hwnd);
        while let Some(current) = id {
            match s.objects.get(&current) {
                Some(o) if o.parent == 0 => return current,
                Some(o) => id = Some(o.parent),
                None => break,
            }
        }
        s.primary.unwrap_or(0)
    })
}

fn handle_command(window: HWND, wparam: usize, lparam: isize) {
    let command = (wparam & 0xffff) as u32;
    let code = ((wparam >> 16) & 0xffff) as u16;
    let target = with_state(|s| s.id_for_hwnd(window)).unwrap_or_else(|| window_of(window));
    if lparam == 0 {
        post_event("menu", target, 0, Some(GuiValue::Int(command as i64)), 0, 0);
        return;
    }
    let mut source_hwnd = lparam as HWND;
    let (source, kind) = with_state(|s| {
        let mut id = s.id_for_hwnd(source_hwnd);
        // ComboBoxEx forwards the child combo's WM_COMMAND messages, so the
        // notification's lParam is the inner combo, not the ComboBoxEx.
        if id.is_none() {
            let parent = unsafe { GetParent(source_hwnd) };
            if let Some(parent_id) = s.id_for_hwnd(parent) {
                if s.objects
                    .get(&parent_id)
                    .map(|o| o.kind == "comboboxex")
                    .unwrap_or(false)
                {
                    id = Some(parent_id);
                    source_hwnd = parent;
                }
            }
        }
        let id = id.unwrap_or(0);
        let kind = s
            .objects
            .get(&id)
            .map(|o| o.kind.clone())
            .unwrap_or_default();
        (id, kind)
    });
    let value = match (kind.as_str(), code) {
        ("toolbar", _) => with_state(|s| {
            s.obj(source)
                .ok()
                .and_then(|o| o.commands.iter().position(|id| *id == command as i32))
                .map(|index| GuiValue::Int(index as i64))
        }),
        ("button", 0 /* BN_CLICKED */) => Some(GuiValue::Bool(true)),
        ("checkbox", 0) | ("radio", 0) => {
            let checked = (unsafe { SendMessageW(source_hwnd, BM_GETCHECK, 0, 0) }) as u32 & 3 == 1;
            Some(GuiValue::Bool(checked))
        }
        ("edit", 0x0300 /* EN_CHANGE */)
        | ("multiedit", 0x0300)
        | ("password", 0x0300)
        | ("richedit", 0x0300) => Some(GuiValue::Str(get_text(source_hwnd))),
        ("combobox", 1 /* CBN_SELCHANGE */) | ("dropdown", 1) | ("comboboxex", 1) => {
            Some(GuiValue::Str(selected_text(source_hwnd, &kind)))
        }
        ("combobox", 5 /* CBN_EDITCHANGE */) | ("dropdown", 5) | ("comboboxex", 5) => {
            Some(GuiValue::Str(get_text(source_hwnd)))
        }
        ("listbox", 1 /* LBN_SELCHANGE */) => {
            Some(GuiValue::Int(selected_index(source_hwnd, &kind) as i64))
        }
        ("listbox", 2 /* LBN_DBLCLK */) => {
            Some(GuiValue::Int(selected_index(source_hwnd, &kind) as i64))
        }
        _ => Some(GuiValue::Int(code as i64)),
    };
    let event = match (kind.as_str(), code) {
        ("combobox", 1) | ("dropdown", 1) | ("comboboxex", 1) | ("listbox", 1) => "select",
        ("checkbox", 0) | ("radio", 0) | ("edit", 0x300) => "change",
        ("listbox", 2) => "activate",
        _ => "click",
    };
    post_event(event, window_of(window), source, value, 0, 0);
}

fn handle_notify(window: HWND, lparam: isize) {
    if lparam == 0 {
        return;
    }
    let hdr = unsafe { &*(lparam as *const Nmhdr) };
    let code = hdr.code as i32;
    let source_hwnd = hdr.hwnd_from;
    let (source, kind) = with_state(|s| {
        let id = s.id_for_hwnd(source_hwnd).unwrap_or(hdr.id_from as u32);
        let kind = s
            .objects
            .get(&id)
            .map(|o| o.kind.clone())
            .unwrap_or_default();
        (id, kind)
    });
    let target = window_of(window);
    match code {
        LVN_ITEMCHANGED => {
            if kind == "listview" {
                let ptr = lparam as *const u8;
                let row = unsafe { std::ptr::read_unaligned(ptr.add(24) as *const i32) };
                let state = unsafe { std::ptr::read_unaligned(ptr.add(32) as *const u32) };
                if state & LVIS_SELECTED != 0 {
                    post_event(
                        "select",
                        target,
                        source,
                        Some(GuiValue::Int(row as i64)),
                        0,
                        0,
                    );
                }
            }
        }
        LVN_ITEMACTIVATE => {
            if kind == "listview" {
                let row = unsafe {
                    std::ptr::read_unaligned((lparam as *const u8).add(24) as *const i32)
                };
                post_event(
                    "activate",
                    target,
                    source,
                    Some(GuiValue::Int(row as i64)),
                    0,
                    0,
                );
            }
        }
        TVN_SELCHANGEDW => {
            let handle =
                unsafe { SendMessageW(source_hwnd, TVM_GETNEXTITEM, TVGN_CARET as usize, 0) };
            let index = with_state(|s| {
                s.objects
                    .get(&source)
                    .and_then(|o| o.items.iter().position(|h| *h == handle))
                    .map(|i| i as i64)
                    .unwrap_or(-1)
            });
            post_event("select", target, source, Some(GuiValue::Int(index)), 0, 0);
        }
        TVN_ITEMEXPANDEDW => {
            post_event("expand", target, source, None, 0, 0);
        }
        TCN_SELCHANGE => {
            let index = unsafe { SendMessageW(source_hwnd, TCM_GETCURSEL, 0, 0) } as i64;
            post_event("change", target, source, Some(GuiValue::Int(index)), 0, 0);
        }
        DTN_DATETIMECHANGE => {
            post_event(
                "change",
                target,
                source,
                Some(GuiValue::Str(get_text(source_hwnd))),
                0,
                0,
            );
        }
        NM_CLICK => post_event("click", target, source, None, 0, 0),
        NM_DBLCLK => post_event("double_click", target, source, None, 0, 0),
        NM_RCLICK => post_event("right_click", target, source, None, 0, 0),
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            handle_command(hwnd, wparam, lparam);
            0
        }
        WM_NOTIFY => {
            handle_notify(hwnd, lparam);
            0
        }
        WM_CLOSE => {
            let id = with_state(|s| s.id_for_hwnd(hwnd)).unwrap_or_else(|| window_of(hwnd));
            post_event("close", id, 0, None, 0, 0);
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            let id = with_state(|s| s.id_for_hwnd(hwnd));
            if let Some(id) = id {
                post_event("destroy", id, 0, None, 0, 0);
                cleanup_window(id);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_SIZE => {
            let width = (lparam & 0xffff) as i64;
            let height = ((lparam >> 16) & 0xffff) as i64;
            let id = with_state(|s| s.id_for_hwnd(hwnd)).unwrap_or_else(|| window_of(hwnd));
            post_event(
                "resize",
                id,
                0,
                Some(GuiValue::List(vec![
                    GuiValue::Int(width),
                    GuiValue::Int(height),
                ])),
                0,
                0,
            );
            0
        }
        WM_PAINT => {
            let id = with_state(|s| s.id_for_hwnd(hwnd));
            if let Some(id) = id {
                let mut ps: PAINTSTRUCT = zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                paint_canvas(id, hwnd, hdc);
                EndPaint(hwnd, &ps);
            } else {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            0
        }
        WM_ERASEBKGND => {
            let id = with_state(|s| s.id_for_hwnd(hwnd));
            if let Some(id) = id {
                let bg = with_state(|s| s.obj(id).ok().and_then(|o| o.style.bg));
                if let Some(color) = bg {
                    let mut r: RECT = zeroed();
                    GetClientRect(hwnd, &mut r);
                    let brush = CreateSolidBrush(color);
                    FillRect(hdc_from(wparam), &r, brush);
                    DeleteObject(brush as _);
                    return 1;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => {
            let child = lparam as HWND;
            let (color, brush) = with_state(|s| {
                let Some(id) = s.id_for_hwnd(child) else {
                    return (None, None);
                };
                let Some(o) = s.objects.get(&id) else {
                    return (None, None);
                };
                (o.style.fg, s.brushes.get(&id).copied())
            });
            if let Some(color) = color {
                unsafe { SetTextColor(hdc_from(wparam), color) };
            }
            brush.unwrap_or(null_mut()) as LRESULT
        }
        WM_TIMER => {
            let id = with_state(|s| s.id_for_hwnd(hwnd)).unwrap_or_else(|| window_of(hwnd));
            post_event("timer", id, 0, Some(GuiValue::Int(wparam as i64)), 0, 0);
            0
        }
        WM_HSCROLL | WM_VSCROLL => {
            let target = window_of(hwnd);
            let (source, kind) = with_state(|s| {
                let child = lparam as HWND;
                let id = s.id_for_hwnd(child).unwrap_or(0);
                let kind = s
                    .objects
                    .get(&id)
                    .map(|o| o.kind.clone())
                    .unwrap_or_default();
                (id, kind)
            });
            if source != 0 {
                let pos = unsafe {
                    match kind.as_str() {
                        "scrollbar" => GetScrollPos(source_hwnd(source), SB_CTL),
                        "trackbar" | "slider" => {
                            SendMessageW(source_hwnd(source), TBM_GETPOS, 0, 0) as i32
                        }
                        _ => 0,
                    }
                };
                post_event(
                    "scroll",
                    target,
                    source,
                    Some(GuiValue::Int(pos as i64)),
                    0,
                    0,
                );
            }
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xffff) as i16 as i64;
            let y = ((lparam >> 16) & 0xffff) as i16 as i64;
            let id = with_state(|s| s.id_for_hwnd(hwnd)).unwrap_or_else(|| window_of(hwnd));
            let target = window_of(hwnd);
            let source = if id == target { 0 } else { id };
            post_event("click", target, source, None, x, y);
            0
        }
        WM_KEYDOWN => {
            let id = with_state(|s| s.id_for_hwnd(hwnd)).unwrap_or_else(|| window_of(hwnd));
            post_event("key", id, 0, Some(GuiValue::Int(wparam as i64)), 0, 0);
            0
        }
        WM_CHAR => {
            let id = with_state(|s| s.id_for_hwnd(hwnd)).unwrap_or_else(|| window_of(hwnd));
            post_event("char", id, 0, Some(GuiValue::Int(wparam as i64)), 0, 0);
            0
        }
        WM_SETFOCUS => {
            let id = with_state(|s| s.id_for_hwnd(hwnd)).unwrap_or_else(|| window_of(hwnd));
            post_event("focus", id, 0, None, 0, 0);
            0
        }
        WM_KILLFOCUS => {
            let id = with_state(|s| s.id_for_hwnd(hwnd)).unwrap_or_else(|| window_of(hwnd));
            post_event("blur", id, 0, None, 0, 0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn hdc_from(wparam: WPARAM) -> HDC {
    wparam as HDC
}

fn source_hwnd(id: u32) -> HWND {
    with_state(|s| s.objects.get(&id).map(|o| o.hwnd).unwrap_or(null_mut()))
}

fn cleanup_window(id: u32) {
    let mut ids = vec![id];
    let mut cursor = 0;
    while cursor < ids.len() {
        let parent = ids[cursor];
        let children: Vec<u32> = with_state(|s| {
            s.objects
                .values()
                .filter(|o| o.parent == parent)
                .map(|o| s.by_hwnd.get(&(o.hwnd as isize)).copied().unwrap_or(0))
                .filter(|child| *child != 0)
                .collect()
        });
        ids.extend(children);
        cursor += 1;
    }
    with_state(|s| {
        for object_id in &ids {
            if let Some(o) = s.objects.remove(object_id) {
                s.by_hwnd.remove(&(o.hwnd as isize));
                if let Some(tip) = o.tooltip {
                    unsafe { DestroyWindow(tip) };
                }
                if !o.style.font.is_null() {
                    unsafe { DeleteObject(o.style.font as _) };
                }
            }
            if let Some(brush) = s.brushes.remove(object_id) {
                unsafe { DeleteObject(brush as _) };
            }
            s.draws.remove(object_id);
        }
        if s.primary == Some(id) {
            s.primary = s.objects.keys().copied().min();
        }
        if s.objects.is_empty() {
            s.events.push_back(GuiEvent {
                kind: "quit".into(),
                target: id,
                source: 0,
                value: None,
                x: 0,
                y: 0,
            });
        }
    });
}

pub fn dispatch(name: &str, args: &[GuiValue]) -> Result<GuiValue, String> {
    ensure_initialized();
    match name {
        "gui_window" => create_window(args, false),
        "gui_window_ex" => create_window(args, true),
        "gui_alive" => {
            let id = arg_int(args, 0)? as u32;
            let alive = with_state(|s| {
                s.objects
                    .get(&id)
                    .map(|o| unsafe { IsWindow(o.hwnd) } != 0)
                    .unwrap_or(false)
            });
            Ok(GuiValue::Bool(alive))
        }
        "gui_show" => window_op(args, "show"),
        "gui_close" => window_op(args, "close"),
        "gui_destroy" => window_op(args, "destroy"),
        "gui_poll" => poll(args),
        "gui_wait" => window_op(args, "wait"),
        "gui_run" => window_op(args, "run"),
        "gui_focus" => window_op(args, "focus"),
        "gui_set" => set_property(args),
        "gui_get" => get_property(args),
        "gui_create" => create_widget(args),
        "gui_add" => add_to(args),
        "gui_add_item" => append_item(args, None),
        "gui_insert" => {
            let id = arg_int(args, 0)? as u32;
            let kind = with_state(|s| s.obj(id).map(|o| o.kind.clone()))?;
            if kind == "treeview" {
                return Err(
                    "gui_insert does not take tree indexes; use gui_tree_add(tree, parent, text)"
                        .into(),
                );
            }
            let index = arg_int(args, 1)?;
            if index < 0 {
                return Err("insert index must not be negative".into());
            }
            let rest = [args[0].clone(), args[2].clone()];
            append_item(&rest, Some(index as usize))
        }
        "gui_tree_add" => {
            let id = arg_int(args, 0)? as u32;
            let parent = arg_int(args, 1)?;
            let text = arg_str(args, 2)?;
            let index = insert_tree_item(id, parent, text)?;
            Ok(GuiValue::Int(index as i64))
        }
        "gui_remove" => remove_item(args),
        "gui_clear" => clear_items(arg_int(args, 0)? as u32),
        "gui_count" => item_count(arg_int(args, 0)? as u32),
        "gui_send" => send_message(args),
        "gui_menu_bar" => menu_bar(args),
        "gui_menu_add" => menu_add(args),
        "gui_menu_sub" => menu_sub(args),
        "gui_menu_attach" => menu_attach(args),
        "gui_menu_check" => menu_flag(args, true, false),
        "gui_menu_enable" => menu_flag(args, false, true),
        "gui_message" => message_box(args),
        "gui_open_file" => dialog_open_file(args, false),
        "gui_save_file" => dialog_open_file(args, true),
        "gui_pick_folder" => pick_folder(args),
        "gui_pick_color" => pick_color(args),
        "gui_pick_font" => pick_font(args),
        "gui_draw" => draw_op(args),
        "gui_timer" => set_timer(args),
        "gui_timer_stop" => stop_timer(args),
        "gui_clipboard_set" => clipboard_set(args),
        "gui_clipboard_get" => clipboard_get(args),
        "gui_screen_size" => screen_size(args),
        "gui_cursor_pos" => cursor_pos(args),
        "gui_dpi" => dpi(args),
        "gui_beep" => beep(args),
        "gui_version" => Ok(GuiValue::Str(format!(
            "co-gui {} (Win32)",
            env!("CARGO_PKG_VERSION")
        ))),
        other => Err(format!("unknown GUI builtin `{other}`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(name: &str, args: &[GuiValue]) -> i64 {
        match dispatch(name, args) {
            Ok(GuiValue::Int(value)) => value,
            other => panic!("{name}{args:?} did not return an int: {other:?}"),
        }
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

    fn hidden_window() -> i64 {
        int(
            "gui_window_ex",
            &[
                GuiValue::Str("co-gui unit".into()),
                GuiValue::Int(640),
                GuiValue::Int(480),
                GuiValue::Bool(false),
                GuiValue::Bool(false),
            ],
        )
    }

    #[test]
    fn toolbar_click_reports_stable_button_index() {
        let window = hidden_window();
        let toolbar = create(window, "toolbar");
        for label in ["one", "two", "three"] {
            int(
                "gui_add_item",
                &[GuiValue::Int(toolbar), GuiValue::Str(label.into())],
            );
        }
        let (window_hwnd, toolbar_hwnd, commands) = with_state(|s| {
            let toolbar = s.obj(toolbar as u32).expect("toolbar exists");
            (
                s.obj(window as u32).expect("window exists").hwnd,
                toolbar.hwnd,
                toolbar.commands.clone(),
            )
        });
        assert_eq!(commands.len(), 3);
        assert!(commands.iter().all(|command| *command != 0));
        assert_ne!(commands[0], commands[1]);
        assert_ne!(commands[1], commands[2]);

        handle_command(window_hwnd, commands[1] as usize, toolbar_hwnd as isize);
        let event = with_state(|s| s.events.pop_back().expect("click event"));
        assert_eq!(event.kind, "click");
        assert_eq!(event.source, toolbar as u32);
        assert_eq!(event.value, Some(GuiValue::Int(1)));

        // Insertion shifts positions but not the command ids already assigned.
        int(
            "gui_insert",
            &[
                GuiValue::Int(toolbar),
                GuiValue::Int(0),
                GuiValue::Str("zero".into()),
            ],
        );
        handle_command(window_hwnd, commands[1] as usize, toolbar_hwnd as isize);
        let event = with_state(|s| s.events.pop_back().expect("click event"));
        assert_eq!(event.value, Some(GuiValue::Int(2)));
        dispatch("gui_destroy", &[GuiValue::Int(window)]).expect("destroy window");
    }

    #[test]
    fn comboboxex_round_trips_items_through_native_store() {
        let window = hidden_window();
        let combo = create(window, "comboboxex");
        for label in ["alpha", "beta"] {
            dispatch(
                "gui_add_item",
                &[GuiValue::Int(combo), GuiValue::Str(label.into())],
            )
            .expect("add combo item");
        }
        dispatch(
            "gui_insert",
            &[
                GuiValue::Int(combo),
                GuiValue::Int(1),
                GuiValue::Str("gamma".into()),
            ],
        )
        .expect("insert combo item");
        assert_eq!(
            dispatch(
                "gui_get",
                &[GuiValue::Int(combo), GuiValue::Str("items".into())]
            )
            .expect("read combo items"),
            GuiValue::List(
                ["alpha", "gamma", "beta"]
                    .iter()
                    .map(|label| GuiValue::Str((*label).into()))
                    .collect()
            )
        );
        dispatch(
            "gui_set",
            &[
                GuiValue::Int(combo),
                GuiValue::Str("selected".into()),
                GuiValue::Int(2),
            ],
        )
        .expect("select combo item");
        assert_eq!(
            dispatch(
                "gui_get",
                &[GuiValue::Int(combo), GuiValue::Str("selected_text".into())]
            )
            .expect("read selected item"),
            GuiValue::Str("beta".into())
        );

        // The ComboBoxEx forwards its inner combo's WM_COMMAND. The event must
        // still identify the wrapper widget.
        let (window_hwnd, combo_hwnd) = with_state(|s| {
            (
                s.obj(window as u32).expect("window exists").hwnd,
                s.obj(combo as u32).expect("combo exists").hwnd,
            )
        });
        let inner = unsafe { SendMessageW(combo_hwnd, CBEM_GETCOMBOCONTROL, 0, 0) } as HWND;
        handle_command(window_hwnd, (1usize << 16) | 1, inner as isize);
        let event = with_state(|s| s.events.pop_back().expect("selection event"));
        assert_eq!(event.kind, "select");
        assert_eq!(event.source, combo as u32);
        assert_eq!(event.value, Some(GuiValue::Str("beta".into())));

        assert_eq!(
            dispatch("gui_remove", &[GuiValue::Int(combo), GuiValue::Int(1)])
                .expect("remove combo item"),
            GuiValue::Bool(true)
        );
        assert_eq!(
            dispatch(
                "gui_get",
                &[GuiValue::Int(combo), GuiValue::Str("items".into())]
            )
            .expect("read combo items after removal"),
            GuiValue::List(vec![
                GuiValue::Str("alpha".into()),
                GuiValue::Str("beta".into())
            ])
        );
        dispatch("gui_clear", &[GuiValue::Int(combo)]).expect("clear combo");
        assert_eq!(
            dispatch("gui_count", &[GuiValue::Int(combo)]).expect("count combo"),
            GuiValue::Int(0)
        );
        dispatch("gui_destroy", &[GuiValue::Int(window)]).expect("destroy window");
    }

    #[test]
    fn tooltip_property_creates_and_updates_native_tooltip() {
        let window = hidden_window();
        let button = create(window, "button");
        dispatch(
            "gui_set",
            &[
                GuiValue::Int(button),
                GuiValue::Str("tooltip".into()),
                GuiValue::Str("first help".into()),
            ],
        )
        .expect("set tooltip");
        let first = dispatch(
            "gui_get",
            &[GuiValue::Int(button), GuiValue::Str("tooltip".into())],
        )
        .expect("get tooltip");
        assert_eq!(first, GuiValue::Str("first help".into()));

        let tip = with_state(|s| s.objects.get(&(button as u32)).and_then(|o| o.tooltip))
            .expect("tooltip window exists");
        assert_eq!(
            unsafe {
                SendMessageW(
                    tip,
                    windows_sys::Win32::UI::Controls::TTM_GETTOOLCOUNT,
                    0,
                    0,
                )
            },
            1
        );

        dispatch(
            "gui_set",
            &[
                GuiValue::Int(button),
                GuiValue::Str("tooltip".into()),
                GuiValue::Str("second help".into()),
            ],
        )
        .expect("update tooltip");
        assert_eq!(
            dispatch(
                "gui_get",
                &[GuiValue::Int(button), GuiValue::Str("tooltip".into())]
            )
            .expect("get updated tooltip"),
            GuiValue::Str("second help".into())
        );
        assert_eq!(
            unsafe {
                SendMessageW(
                    tip,
                    windows_sys::Win32::UI::Controls::TTM_GETTOOLCOUNT,
                    0,
                    0,
                )
            },
            1
        );
        let button_hwnd =
            with_state(|s| s.obj(button as u32).map(|o| o.hwnd)).expect("button hwnd");
        let mut buffer = [0u16; 64];
        let mut item = tooltip_item(button_hwnd, buffer.as_mut_ptr());
        unsafe {
            SendMessageW(
                tip,
                windows_sys::Win32::UI::Controls::TTM_GETTEXTW,
                0,
                &mut item as *mut _ as LPARAM,
            )
        };
        let shown =
            String::from_utf16_lossy(&buffer[..buffer.iter().position(|c| *c == 0).unwrap_or(0)]);
        assert_eq!(shown, "second help");

        dispatch("gui_destroy", &[GuiValue::Int(window)]).expect("destroy window");
    }
}
