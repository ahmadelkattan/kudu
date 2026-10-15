//! Office's document through its own object model (COM): `FullName`, `Path` and `Saved` of the
//! document in the focused window of Word, Excel or PowerPoint.
//!
//! The object comes from the window itself (`AccessibleObjectFromWindow` with
//! `OBJID_NATIVEOM` on the document pane: `_WwG` in Word, `EXCEL7` in Excel, `mdiClass` in
//! PowerPoint), so with two Office instances the right one answers. That is the native object
//! model, not an accessibility tree. From it: Word's `Window.Document`, Excel's
//! `Application.ActiveWorkbook`, PowerPoint's `DocumentWindow.Presentation`.
//!
//! Every call is cross-process, and Office can be busy (a modal dialog, a long recalculation)
//! or hung. So calls run on a thread of their own (its own single-threaded apartment), and the
//! watcher waits at most [`TIMEOUT`]. A request still outstanding blocks new ones, and a
//! timeout or failure backs off for [`BACKOFF`]: Office is asked at most once per window read,
//! never queued, and the watcher thread never blocks for longer than the timeout.

use crate::doc::Office;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{Interface, BSTR, GUID, PCWSTR};
use windows::Win32::Foundation::{HWND, VARIANT_FALSE};
use windows::Win32::System::Com::{
    CoInitializeEx, IDispatch, COINIT_APARTMENTTHREADED, DISPATCH_PROPERTYGET, DISPPARAMS,
};
use windows::Win32::System::Variant::{
    VariantClear, VARIANT, VT_BOOL, VT_BSTR, VT_DISPATCH, VT_I2, VT_I4,
};
use windows::Win32::UI::Accessibility::AccessibleObjectFromWindow;
use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;

/// The longest the watcher waits for Office.
pub const TIMEOUT: Duration = Duration::from_millis(500);
/// After a timeout or an error, Office isn't asked again for this long.
pub const BACKOFF: Duration = Duration::from_secs(10);
/// `OBJID_NATIVEOM`.
const OBJID_NATIVEOM: i32 = -16;

/// What Office says about the focused window's document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeDoc {
    /// The document's full path, or its name ("Document1") if it was never saved, or an
    /// `https:` URL for a document in OneDrive or SharePoint.
    pub full_name: String,
    /// `Path` is empty: never saved.
    pub never_saved: bool,
    pub saved: bool,
}

struct Job {
    hwnd: isize,
    kind: Office,
    reply: Sender<Option<OfficeDoc>>,
}

pub struct OfficeReader {
    tx: Option<Sender<Job>>,
    busy: Arc<AtomicBool>,
    backoff_until: Option<Instant>,
    pub calls: u64,
    pub timeouts: u64,
    pub failures: u64,
}

impl Default for OfficeReader {
    fn default() -> Self {
        OfficeReader::new()
    }
}

impl OfficeReader {
    pub fn new() -> OfficeReader {
        OfficeReader {
            tx: None,
            busy: Arc::new(AtomicBool::new(false)),
            backoff_until: None,
            calls: 0,
            timeouts: 0,
            failures: 0,
        }
    }

    fn worker(&mut self) -> Option<&Sender<Job>> {
        if self.tx.is_none() {
            let (tx, rx) = mpsc::channel::<Job>();
            let busy = self.busy.clone();
            std::thread::Builder::new()
                .name("office".into())
                .spawn(move || serve(rx, busy))
                .ok()?;
            self.tx = Some(tx);
        }
        self.tx.as_ref()
    }

    /// Asks Office about the document in `hwnd` (a top-level window of `kind`'s app), waiting at
    /// most [`TIMEOUT`]. `None` when Office didn't answer, is backing off, or has no document.
    pub fn read(&mut self, hwnd: HWND, kind: Office) -> Option<OfficeDoc> {
        if self.backoff_until.is_some_and(|t| Instant::now() < t) {
            return None;
        }
        // A call that never came back still holds the thread: don't queue behind it.
        if self.busy.load(Ordering::SeqCst) {
            self.backoff_until = Some(Instant::now() + BACKOFF);
            return None;
        }
        let (rtx, rrx) = mpsc::channel();
        self.busy.store(true, Ordering::SeqCst);
        let sent = self.worker().map(|tx| {
            tx.send(Job {
                hwnd: hwnd.0 as isize,
                kind,
                reply: rtx,
            })
            .is_ok()
        });
        if sent != Some(true) {
            self.busy.store(false, Ordering::SeqCst);
            self.tx = None;
            return None;
        }
        self.calls += 1;
        match rrx.recv_timeout(TIMEOUT) {
            Ok(Some(doc)) => Some(doc),
            Ok(None) => {
                self.failures += 1;
                self.backoff_until = Some(Instant::now() + BACKOFF);
                None
            }
            Err(_) => {
                self.timeouts += 1;
                self.backoff_until = Some(Instant::now() + BACKOFF);
                None
            }
        }
    }

    /// A new activation of an Office app may be asked at once.
    pub fn clear_backoff(&mut self) {
        if !self.busy.load(Ordering::SeqCst) {
            self.backoff_until = None;
        }
    }
}

fn serve(rx: Receiver<Job>, busy: Arc<AtomicBool>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    for job in rx {
        let doc = read_document(HWND(job.hwnd as *mut _), job.kind);
        busy.store(false, Ordering::SeqCst);
        let _ = job.reply.send(doc);
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The first descendant window of `parent` with this class (a breadth-first walk of at most a
/// few levels, by class name only: no window is asked anything).
fn find_descendant(parent: HWND, class: &str, depth: u32) -> Option<HWND> {
    let wclass = wide(class);
    unsafe {
        if let Ok(h) = FindWindowExW(Some(parent), None, PCWSTR(wclass.as_ptr()), PCWSTR::null()) {
            if !h.is_invalid() {
                return Some(h);
            }
        }
        if depth == 0 {
            return None;
        }
        let mut child = FindWindowExW(Some(parent), None, PCWSTR::null(), PCWSTR::null()).ok();
        while let Some(c) = child.filter(|c| !c.is_invalid()) {
            if let Some(h) = find_descendant(c, class, depth - 1) {
                return Some(h);
            }
            child = FindWindowExW(Some(parent), Some(c), PCWSTR::null(), PCWSTR::null()).ok();
        }
    }
    None
}

fn pane_class(kind: Office) -> &'static str {
    match kind {
        Office::Word => "_WwG",
        Office::Excel => "EXCEL7",
        Office::PowerPoint => "mdiClass",
    }
}

fn native_object(hwnd: HWND, kind: Office) -> Option<IDispatch> {
    let pane = find_descendant(hwnd, pane_class(kind), 3)?;
    let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe {
        AccessibleObjectFromWindow(pane, OBJID_NATIVEOM as u32, &IDispatch::IID, &mut ptr).ok()?;
        if ptr.is_null() {
            return None;
        }
        Some(IDispatch::from_raw(ptr))
    }
}

/// A property's value, read with `IDispatch::Invoke`.
enum Value {
    Str(String),
    Bool(bool),
    Int(i32),
    Object(IDispatch),
}

fn get(obj: &IDispatch, name: &str) -> Option<Value> {
    unsafe {
        let wname = wide(name);
        let names = [PCWSTR(wname.as_ptr())];
        let mut id = 0i32;
        obj.GetIDsOfNames(&GUID::zeroed(), names.as_ptr(), 1, 0x0409, &mut id)
            .ok()?;
        let params = DISPPARAMS::default();
        let mut result = VARIANT::default();
        obj.Invoke(
            id,
            &GUID::zeroed(),
            0x0409,
            DISPATCH_PROPERTYGET,
            &params,
            Some(&mut result),
            None,
            None,
        )
        .ok()?;
        let inner = &result.Anonymous.Anonymous;
        let value = match inner.vt {
            VT_BSTR => Some(Value::Str((*inner.Anonymous.bstrVal).to_string())),
            VT_BOOL => Some(Value::Bool(inner.Anonymous.boolVal != VARIANT_FALSE)),
            VT_I4 => Some(Value::Int(inner.Anonymous.lVal)),
            VT_I2 => Some(Value::Int(inner.Anonymous.iVal as i32)),
            VT_DISPATCH => (*inner.Anonymous.pdispVal).clone().map(Value::Object),
            _ => None,
        };
        let _ = VariantClear(&mut result);
        value
    }
}

fn get_object(obj: &IDispatch, name: &str) -> Option<IDispatch> {
    match get(obj, name)? {
        Value::Object(o) => Some(o),
        _ => None,
    }
}

fn get_string(obj: &IDispatch, name: &str) -> Option<String> {
    match get(obj, name)? {
        Value::Str(s) => Some(s),
        _ => None,
    }
}

/// `Saved`: a `VARIANT_BOOL` in Word and Excel, an `MsoTriState` (-1 true, 0 false) in
/// PowerPoint.
fn get_saved(obj: &IDispatch) -> Option<bool> {
    match get(obj, "Saved")? {
        Value::Bool(b) => Some(b),
        Value::Int(i) => Some(i != 0),
        _ => None,
    }
}

fn read_document(hwnd: HWND, kind: Office) -> Option<OfficeDoc> {
    let window = native_object(hwnd, kind)?;
    let document = match kind {
        Office::Word => get_object(&window, "Document")
            .or_else(|| get_object(&get_object(&window, "Application")?, "ActiveDocument")),
        Office::Excel => get_object(&get_object(&window, "Application")?, "ActiveWorkbook"),
        Office::PowerPoint => get_object(&window, "Presentation")
            .or_else(|| get_object(&get_object(&window, "Application")?, "ActivePresentation")),
    }?;
    let full_name = get_string(&document, "FullName")?;
    let path = get_string(&document, "Path").unwrap_or_default();
    let saved = get_saved(&document)?;
    Some(OfficeDoc {
        full_name,
        never_saved: path.trim().is_empty(),
        saved,
    })
}

#[allow(dead_code)]
fn _bstr_is_used(_: BSTR) {}
