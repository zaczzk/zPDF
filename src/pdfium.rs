// zPDF: Zero-dependency native Rust PDF viewer & editor
// Module: PDFium safe RAII wrappers over a dynamically loaded export table

// PDFium's C names are kept verbatim so they can be grepped against the headers.
#![allow(non_snake_case, non_camel_case_types, non_upper_case_globals)]

use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void, CString};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::sync::Arc;

type HMODULE = *mut c_void;
type FARPROC = *mut c_void;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(lp_lib_file_name: *const u16, h_file: *mut c_void, dw_flags: u32) -> HMODULE;
    fn GetProcAddress(h_module: HMODULE, lp_proc_name: *const c_char) -> FARPROC;
    fn FreeLibrary(h_module: HMODULE) -> i32;
    fn ReplaceFileW(
        replaced: *const u16,
        replacement: *const u16,
        backup: *const u16,
        flags: u32,
        exclude: *mut c_void,
        reserved: *mut c_void,
    ) -> i32;
}

const REPLACEFILE_IGNORE_MERGE_ERRORS: u32 = 0x2;
const REPLACEFILE_IGNORE_ACL_ERRORS: u32 = 0x4;

const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;

// --- PDFium handle types & constants (values from the public PDFium headers) ---

pub type FPDF_DOCUMENT = *mut c_void;
pub type FPDF_PAGE = *mut c_void;
pub type FPDF_TEXTPAGE = *mut c_void;
pub type FPDF_BITMAP = *mut c_void;
pub type FPDF_PAGEOBJECT = *mut c_void;
pub type FPDF_SCHHANDLE = *mut c_void;
pub type FPDF_FONT = *mut c_void;
pub type FPDF_FORMHANDLE = *mut c_void;
pub type FPDF_ANNOTATION = *mut c_void;
pub type FPDF_BOOL = c_int;
pub type FPDF_LINK = *mut c_void;
pub type FPDF_DEST = *mut c_void;
pub type FPDF_ACTION = *mut c_void;
pub type FPDF_BOOKMARK = *mut c_void;

const PDFACTION_GOTO: c_ulong = 1;
const PDFACTION_URI: c_ulong = 3;

/// Where a link or bookmark points.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    /// A page in this document, optionally a vertical position on it (PDF points from the bottom).
    Page { index: usize, y: Option<f32> },
    /// An external URI (only reported, never opened by this module).
    Uri(String),
}

/// One entry of the document outline (bookmarks), flattened depth-first.
#[derive(Clone, Debug)]
pub struct OutlineItem {
    pub title: String,
    pub depth: usize,
    pub target: Option<LinkTarget>,
}

/// Error text returned when a document needs a (different) password.
pub const ERR_PASSWORD: &str = "password required or incorrect password";

pub const FPDF_PAGEOBJ_TEXT: c_int = 1;
pub const FPDF_PAGEOBJ_PATH: c_int = 2;
pub const FPDF_PAGEOBJ_IMAGE: c_int = 3;
pub const FPDF_PAGEOBJ_FORM: c_int = 5;

pub const FPDF_FILLMODE_NONE: c_int = 0;
pub const FPDF_FILLMODE_WINDING: c_int = 2;

pub const FPDFBitmap_Gray: c_int = 1;
pub const FPDFBitmap_BGR: c_int = 2;
pub const FPDFBitmap_BGRx: c_int = 3;
pub const FPDFBitmap_BGRA: c_int = 4;

/// Render flags.
pub const FPDF_ANNOT: c_int = 0x01;
pub const FPDF_LCD_TEXT: c_int = 0x02;
pub const FPDF_PRINTING: c_int = 0x800;
/// How pages are drawn on screen: annotations plus ClearType text.
const SCREEN_FLAGS: c_int = FPDF_ANNOT | FPDF_LCD_TEXT;
/// How pages are drawn for paper: print appearance, no coloured ClearType fringes.
const PRINT_FLAGS: c_int = FPDF_ANNOT | FPDF_PRINTING;

/// Annotation subtype / color type.
pub const FPDF_ANNOT_HIGHLIGHT: c_int = 9;
const FPDFANNOT_COLORTYPE_Color: c_int = 0;

/// Modifier flags for the FORM_On* event methods (fpdf_fwlevent.h).
pub const FWL_EVENTFLAG_ShiftKey: i32 = 1 << 0;
pub const FWL_EVENTFLAG_ControlKey: i32 = 1 << 1;

const FPDF_NO_INCREMENTAL: c_int = 1 << 1;
/// Keeps only the used glyphs of fonts embedded for newly typed text.
const FPDF_SUBSET_NEW_FONTS: c_int = 1 << 3;
const FPDF_REMOVE_SECURITY: c_int = 3;
const FPDF_SEGMENT_BEZIERTO: c_int = 1;

const FPDF_FONT_TRUETYPE: c_int = 2;
const FPDF_FORMFIELD_COMBOBOX: c_int = 4;
const FPDF_FORMFIELD_TEXTFIELD: c_int = 6;
const FPDF_ANNOT_WIDGET: c_int = 20;

/// FPDF_FORMFILLINFO, version 1 layout (fpdf_formfill.h). zPDF only installs FFI_OnChange, so
/// the 15 typed callback slots between `version` and `m_pJsPlatform` are kept as nullable
/// pointers in header order.
#[repr(C)]
pub(crate) struct FPDF_FORMFILLINFO {
    version: c_int,
    // Release, FFI_Invalidate, FFI_OutputSelectedRect, FFI_SetCursor, FFI_SetTimer,
    // FFI_KillTimer, FFI_GetLocalTime, FFI_OnChange, FFI_GetPage, FFI_GetCurrentPage,
    // FFI_GetRotation, FFI_ExecuteNamedAction, FFI_SetTextFieldFocus, FFI_DoURIAction,
    // FFI_DoGoToAction
    callbacks: [Option<unsafe extern "C" fn()>; 15],
    m_pJsPlatform: *mut c_void,
}

/// Slot of FFI_OnChange in `callbacks`: "called when the document is changed" by form input.
const FFI_ON_CHANGE: usize = 7;

/// What PDFium gets a pointer to: its struct first, then our change counter.
#[repr(C)]
struct FormHost {
    info: FPDF_FORMFILLINFO,
    changes: std::cell::Cell<u64>,
}

unsafe extern "C" fn form_changed(info: *mut FPDF_FORMFILLINFO) {
    if let Some(host) = (info as *const FormHost).as_ref() {
        host.changes.set(host.changes.get() + 1);
    }
}

#[repr(C)]
pub(crate) struct FPDF_FILEWRITE {
    version: c_int,
    WriteBlock: unsafe extern "C" fn(*mut FPDF_FILEWRITE, *const c_void, c_ulong) -> c_int,
}

/// FPDF_LIBRARY_CONFIG, version 2 layout.
#[repr(C)]
pub(crate) struct FPDF_LIBRARY_CONFIG {
    version: c_int,
    m_pUserFontPaths: *mut *const c_char,
    m_pIsolate: *mut c_void,
    m_v8EmbedderSlot: c_uint,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct FS_SIZEF {
    width: f32,
    height: f32,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct FS_MATRIX {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

#[repr(C)]
pub(crate) struct FS_QUADPOINTSF {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    x3: f32,
    y3: f32,
    x4: f32,
    y4: f32,
}

/// A rectangle in PDF page space. `repr(C)` with the same field order as
/// PDFium's `FS_RECTF`, so it is passed to PDFium directly.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub fn width(&self) -> f32 {
        (self.right - self.left).abs()
    }

    pub fn height(&self) -> f32 {
        (self.top - self.bottom).abs()
    }

    /// Same rectangle with left <= right and bottom <= top.
    pub fn normalized(&self) -> RectF {
        RectF {
            left: self.left.min(self.right),
            right: self.left.max(self.right),
            bottom: self.bottom.min(self.top),
            top: self.bottom.max(self.top),
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        let r = self.normalized();
        x >= r.left && x <= r.right && y >= r.bottom && y <= r.top
    }

    /// True when the two rectangles overlap (edges touching counts).
    pub fn intersects(&self, other: &RectF) -> bool {
        let a = self.normalized();
        let b = other.normalized();
        a.left <= b.right && a.right >= b.left && a.bottom <= b.top && a.top >= b.bottom
    }
}

// --- Export table: one line per PDFium export (field + resolution generated) ---

macro_rules! pdfium_exports {
    ($( fn $name:ident ( $($arg:ty),* $(,)? ) $(-> $ret:ty)? ; )*) => {
        /// Function table resolved from pdfium.dll. It owns the module handle:
        /// dropping the last `Arc<PdfiumApi>` (held by the library and by every
        /// document, page, text page, object and form environment) calls
        /// `FPDF_DestroyLibrary` and unloads the DLL.
        pub struct PdfiumApi {
            module: HMODULE,
            $( pub(crate) $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?, )*
        }

        impl PdfiumApi {
            unsafe fn resolve(module: HMODULE) -> Result<Self, String> {
                Ok(Self {
                    module,
                    $( $name: {
                        let p = GetProcAddress(module, concat!(stringify!($name), "\0").as_ptr() as *const c_char);
                        if p.is_null() {
                            return Err(concat!("Missing required PDFium export: ", stringify!($name)).to_string());
                        }
                        std::mem::transmute::<FARPROC, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p)
                    }, )*
                })
            }
        }
    };
}

pdfium_exports! {
    fn FPDF_InitLibraryWithConfig(*const FPDF_LIBRARY_CONFIG);
    fn FPDF_DestroyLibrary();
    fn FPDF_GetLastError() -> c_ulong;
    fn FPDF_LoadMemDocument64(*const c_void, usize, *const c_char) -> FPDF_DOCUMENT;
    fn FPDF_CreateNewDocument() -> FPDF_DOCUMENT;
    fn FPDF_CloseDocument(FPDF_DOCUMENT);
    fn FPDF_SaveAsCopy(FPDF_DOCUMENT, *mut FPDF_FILEWRITE, c_int) -> FPDF_BOOL;
    fn FPDF_GetPageCount(FPDF_DOCUMENT) -> c_int;
    fn FPDF_GetPageSizeByIndexF(FPDF_DOCUMENT, c_int, *mut FS_SIZEF) -> FPDF_BOOL;
    fn FPDF_LoadPage(FPDF_DOCUMENT, c_int) -> FPDF_PAGE;
    fn FPDF_ClosePage(FPDF_PAGE);
    fn FPDF_GetPageWidthF(FPDF_PAGE) -> f32;
    fn FPDF_GetPageHeightF(FPDF_PAGE) -> f32;
    fn FPDFPage_GetRotation(FPDF_PAGE) -> c_int;
    fn FPDFPage_SetRotation(FPDF_PAGE, c_int);
    fn FPDFPage_New(FPDF_DOCUMENT, c_int, f64, f64) -> FPDF_PAGE;
    fn FPDFPage_Delete(FPDF_DOCUMENT, c_int);
    fn FPDF_MovePages(FPDF_DOCUMENT, *const c_int, c_ulong, c_int) -> FPDF_BOOL;
    fn FPDF_ImportPagesByIndex(FPDF_DOCUMENT, FPDF_DOCUMENT, *const c_int, c_ulong, c_int) -> FPDF_BOOL;
    fn FPDF_GetSignatureCount(FPDF_DOCUMENT) -> c_int;
    fn FPDFPage_GenerateContent(FPDF_PAGE) -> FPDF_BOOL;
    fn FPDF_DeviceToPage(FPDF_PAGE, c_int, c_int, c_int, c_int, c_int, c_int, c_int, *mut f64, *mut f64) -> FPDF_BOOL;
    fn FPDF_PageToDevice(FPDF_PAGE, c_int, c_int, c_int, c_int, c_int, f64, f64, *mut c_int, *mut c_int) -> FPDF_BOOL;

    fn FPDFBitmap_Create(c_int, c_int, c_int) -> FPDF_BITMAP;
    fn FPDFBitmap_CreateEx(c_int, c_int, c_int, *mut c_void, c_int) -> FPDF_BITMAP;
    fn FPDFBitmap_Destroy(FPDF_BITMAP);
    fn FPDFBitmap_FillRect(FPDF_BITMAP, c_int, c_int, c_int, c_int, c_ulong) -> FPDF_BOOL;
    fn FPDFBitmap_GetBuffer(FPDF_BITMAP) -> *mut u8;
    fn FPDFBitmap_GetWidth(FPDF_BITMAP) -> c_int;
    fn FPDFBitmap_GetHeight(FPDF_BITMAP) -> c_int;
    fn FPDFBitmap_GetStride(FPDF_BITMAP) -> c_int;
    fn FPDFBitmap_GetFormat(FPDF_BITMAP) -> c_int;
    fn FPDF_RenderPageBitmap(FPDF_BITMAP, FPDF_PAGE, c_int, c_int, c_int, c_int, c_int, c_int);

    fn FPDFText_LoadPage(FPDF_PAGE) -> FPDF_TEXTPAGE;
    fn FPDFText_ClosePage(FPDF_TEXTPAGE);
    fn FPDFText_CountChars(FPDF_TEXTPAGE) -> c_int;
    fn FPDFText_GetUnicode(FPDF_TEXTPAGE, c_int) -> c_uint;
    fn FPDFText_GetCharBox(FPDF_TEXTPAGE, c_int, *mut f64, *mut f64, *mut f64, *mut f64) -> FPDF_BOOL;
    fn FPDFText_GetCharIndexAtPos(FPDF_TEXTPAGE, f64, f64, f64, f64) -> c_int;
    fn FPDFText_FindStart(FPDF_TEXTPAGE, *const u16, c_ulong, c_int) -> FPDF_SCHHANDLE;
    fn FPDFText_FindNext(FPDF_SCHHANDLE) -> FPDF_BOOL;
    fn FPDFText_GetSchResultIndex(FPDF_SCHHANDLE) -> c_int;
    fn FPDFText_GetSchCount(FPDF_SCHHANDLE) -> c_int;
    fn FPDFText_FindClose(FPDF_SCHHANDLE);
    fn FPDFText_GetText(FPDF_TEXTPAGE, c_int, c_int, *mut u16) -> c_int;
    fn FPDFText_CountRects(FPDF_TEXTPAGE, c_int, c_int) -> c_int;
    fn FPDFText_GetRect(FPDF_TEXTPAGE, c_int, *mut f64, *mut f64, *mut f64, *mut f64) -> FPDF_BOOL;

    fn FPDFLink_GetLinkAtPoint(FPDF_PAGE, f64, f64) -> FPDF_LINK;
    fn FPDFLink_GetDest(FPDF_DOCUMENT, FPDF_LINK) -> FPDF_DEST;
    fn FPDFLink_GetAction(FPDF_LINK) -> FPDF_ACTION;
    fn FPDFAction_GetType(FPDF_ACTION) -> c_ulong;
    fn FPDFAction_GetDest(FPDF_DOCUMENT, FPDF_ACTION) -> FPDF_DEST;
    fn FPDFAction_GetURIPath(FPDF_DOCUMENT, FPDF_ACTION, *mut c_void, c_ulong) -> c_ulong;
    fn FPDFDest_GetDestPageIndex(FPDF_DOCUMENT, FPDF_DEST) -> c_int;
    fn FPDFDest_GetLocationInPage(FPDF_DEST, *mut FPDF_BOOL, *mut FPDF_BOOL, *mut FPDF_BOOL, *mut f32, *mut f32, *mut f32) -> FPDF_BOOL;
    fn FPDFBookmark_GetFirstChild(FPDF_DOCUMENT, FPDF_BOOKMARK) -> FPDF_BOOKMARK;
    fn FPDFBookmark_GetNextSibling(FPDF_DOCUMENT, FPDF_BOOKMARK) -> FPDF_BOOKMARK;
    fn FPDFBookmark_GetTitle(FPDF_BOOKMARK, *mut c_void, c_ulong) -> c_ulong;
    fn FPDFBookmark_GetDest(FPDF_DOCUMENT, FPDF_BOOKMARK) -> FPDF_DEST;
    fn FPDFBookmark_GetAction(FPDF_BOOKMARK) -> FPDF_ACTION;

    fn FPDFPage_CountObjects(FPDF_PAGE) -> c_int;
    fn FPDFPage_GetObject(FPDF_PAGE, c_int) -> FPDF_PAGEOBJECT;
    fn FPDFPage_InsertObject(FPDF_PAGE, FPDF_PAGEOBJECT);
    fn FPDFPage_InsertObjectAtIndex(FPDF_PAGE, FPDF_PAGEOBJECT, usize) -> FPDF_BOOL;
    fn FPDFPageObj_CountMarks(FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPageObj_GetMark(FPDF_PAGEOBJECT, c_ulong) -> *mut c_void;
    fn FPDFPageObjMark_GetName(*mut c_void, *mut c_void, c_ulong, *mut c_ulong) -> FPDF_BOOL;
    fn FPDFPageObj_RemoveMark(FPDF_PAGEOBJECT, *mut c_void) -> FPDF_BOOL;
    fn FPDFPageObjMark_RemoveParam(FPDF_PAGEOBJECT, *mut c_void, *const c_char) -> FPDF_BOOL;
    fn FPDFPageObj_GetFillColor(FPDF_PAGEOBJECT, *mut c_uint, *mut c_uint, *mut c_uint, *mut c_uint) -> FPDF_BOOL;
    fn FPDFPage_RemoveObject(FPDF_PAGE, FPDF_PAGEOBJECT) -> FPDF_BOOL;
    fn FPDFPageObj_Destroy(FPDF_PAGEOBJECT);
    fn FPDFPageObj_GetType(FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPageObj_GetBounds(FPDF_PAGEOBJECT, *mut f32, *mut f32, *mut f32, *mut f32) -> FPDF_BOOL;
    fn FPDFPageObj_GetMatrix(FPDF_PAGEOBJECT, *mut FS_MATRIX) -> FPDF_BOOL;
    fn FPDFPageObj_Transform(FPDF_PAGEOBJECT, f64, f64, f64, f64, f64, f64);
    fn FPDFPageObj_SetFillColor(FPDF_PAGEOBJECT, c_uint, c_uint, c_uint, c_uint) -> FPDF_BOOL;
    fn FPDFPageObj_SetStrokeColor(FPDF_PAGEOBJECT, c_uint, c_uint, c_uint, c_uint) -> FPDF_BOOL;
    fn FPDFPageObj_SetStrokeWidth(FPDF_PAGEOBJECT, f32) -> FPDF_BOOL;
    fn FPDFTextObj_GetText(FPDF_PAGEOBJECT, FPDF_TEXTPAGE, *mut u16, c_ulong) -> c_ulong;
    fn FPDFTextObj_GetFontSize(FPDF_PAGEOBJECT, *mut f32) -> FPDF_BOOL;
    fn FPDFTextObj_GetFont(FPDF_PAGEOBJECT) -> FPDF_FONT;
    fn FPDFFont_GetFlags(FPDF_FONT) -> c_int;
    fn FPDFFont_GetWeight(FPDF_FONT) -> c_int;
    fn FPDFFont_GetGlyphWidth(FPDF_FONT, c_uint, f32, *mut f32) -> FPDF_BOOL;
    fn FPDFFont_GetGlyphPath(FPDF_FONT, c_uint, f32) -> *const c_void;
    fn FPDFGlyphPath_CountGlyphSegments(*const c_void) -> c_int;
    fn FPDFGlyphPath_GetGlyphPathSegment(*const c_void, c_int) -> *const c_void;
    fn FPDFPageObj_GetStrokeColor(FPDF_PAGEOBJECT, *mut c_uint, *mut c_uint, *mut c_uint, *mut c_uint) -> FPDF_BOOL;
    fn FPDFPageObj_GetStrokeWidth(FPDF_PAGEOBJECT, *mut f32) -> FPDF_BOOL;
    fn FPDFPageObj_GetDashCount(FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPath_GetDrawMode(FPDF_PAGEOBJECT, *mut c_int, *mut FPDF_BOOL) -> FPDF_BOOL;
    fn FPDFPath_CountSegments(FPDF_PAGEOBJECT) -> c_int;
    fn FPDFPath_GetPathSegment(FPDF_PAGEOBJECT, c_int) -> *const c_void;
    fn FPDFPathSegment_GetType(*const c_void) -> c_int;
    fn FPDFTextObj_GetTextRenderMode(FPDF_PAGEOBJECT) -> c_int;
    fn FPDFTextObj_SetTextRenderMode(FPDF_PAGEOBJECT, c_int) -> FPDF_BOOL;
    fn FPDFPathSegment_GetPoint(*const c_void, *mut f32, *mut f32) -> FPDF_BOOL;
    fn FPDFText_SetText(FPDF_PAGEOBJECT, *const u16) -> FPDF_BOOL;
    fn FPDFText_LoadStandardFont(FPDF_DOCUMENT, *const c_char) -> FPDF_FONT;
    fn FPDFText_LoadFont(FPDF_DOCUMENT, *const u8, u32, c_int, FPDF_BOOL) -> FPDF_FONT;
    fn FPDFFont_Close(FPDF_FONT);
    fn FPDFPageObj_CreateTextObj(FPDF_DOCUMENT, FPDF_FONT, f32) -> FPDF_PAGEOBJECT;
    fn FPDFPageObj_NewImageObj(FPDF_DOCUMENT) -> FPDF_PAGEOBJECT;
    fn FPDFImageObj_SetBitmap(*mut FPDF_PAGE, c_int, FPDF_PAGEOBJECT, FPDF_BITMAP) -> FPDF_BOOL;
    fn FPDFImageObj_GetBitmap(FPDF_PAGEOBJECT) -> FPDF_BITMAP;
    fn FPDFImageObj_SetMatrix(FPDF_PAGEOBJECT, f64, f64, f64, f64, f64, f64) -> FPDF_BOOL;
    fn FPDFPageObj_CreateNewPath(f32, f32) -> FPDF_PAGEOBJECT;
    fn FPDFPath_MoveTo(FPDF_PAGEOBJECT, f32, f32) -> FPDF_BOOL;
    fn FPDFPath_LineTo(FPDF_PAGEOBJECT, f32, f32) -> FPDF_BOOL;
    fn FPDFPath_Close(FPDF_PAGEOBJECT) -> FPDF_BOOL;
    fn FPDFPath_SetDrawMode(FPDF_PAGEOBJECT, c_int, FPDF_BOOL) -> FPDF_BOOL;

    fn FPDFPage_CreateAnnot(FPDF_PAGE, c_int) -> FPDF_ANNOTATION;
    fn FPDFPage_GetAnnotCount(FPDF_PAGE) -> c_int;
    fn FPDFPage_GetAnnot(FPDF_PAGE, c_int) -> FPDF_ANNOTATION;
    fn FPDFPage_GetAnnotIndex(FPDF_PAGE, FPDF_ANNOTATION) -> c_int;
    fn FPDFPage_CloseAnnot(FPDF_ANNOTATION);
    fn FPDFPage_RemoveAnnot(FPDF_PAGE, c_int) -> FPDF_BOOL;
    fn FPDFAnnot_SetColor(FPDF_ANNOTATION, c_int, c_uint, c_uint, c_uint, c_uint) -> FPDF_BOOL;
    fn FPDFAnnot_AppendAttachmentPoints(FPDF_ANNOTATION, *const FS_QUADPOINTSF) -> FPDF_BOOL;
    fn FPDFAnnot_SetRect(FPDF_ANNOTATION, *const RectF) -> FPDF_BOOL;
    fn FPDFAnnot_GetRect(FPDF_ANNOTATION, *mut RectF) -> FPDF_BOOL;
    fn FPDFAnnot_GetSubtype(FPDF_ANNOTATION) -> c_int;
    fn FPDFAnnot_SetStringValue(FPDF_ANNOTATION, *const c_char, *const u16) -> FPDF_BOOL;
    fn FPDFAnnot_GetFormFieldType(FPDF_FORMHANDLE, FPDF_ANNOTATION) -> c_int;
    fn FPDFAnnot_GetFormFieldValue(FPDF_FORMHANDLE, FPDF_ANNOTATION, *mut u16, c_ulong) -> c_ulong;
    fn FPDFAnnot_GetFormFieldFlags(FPDF_FORMHANDLE, FPDF_ANNOTATION) -> c_int;
    fn FPDFAnnot_SetFormFieldFlags(FPDF_FORMHANDLE, FPDF_ANNOTATION, c_int) -> FPDF_BOOL;

    fn FPDFDOC_InitFormFillEnvironment(FPDF_DOCUMENT, *mut FPDF_FORMFILLINFO) -> FPDF_FORMHANDLE;
    fn FPDFDOC_ExitFormFillEnvironment(FPDF_FORMHANDLE);
    fn FORM_DoDocumentJSAction(FPDF_FORMHANDLE);
    fn FORM_DoDocumentOpenAction(FPDF_FORMHANDLE);
    fn FORM_OnAfterLoadPage(FPDF_PAGE, FPDF_FORMHANDLE);
    fn FORM_OnBeforeClosePage(FPDF_PAGE, FPDF_FORMHANDLE);
    fn FORM_OnLButtonDown(FPDF_FORMHANDLE, FPDF_PAGE, c_int, f64, f64) -> FPDF_BOOL;
    fn FORM_OnLButtonUp(FPDF_FORMHANDLE, FPDF_PAGE, c_int, f64, f64) -> FPDF_BOOL;
    fn FORM_OnMouseMove(FPDF_FORMHANDLE, FPDF_PAGE, c_int, f64, f64) -> FPDF_BOOL;
    fn FORM_OnKeyDown(FPDF_FORMHANDLE, FPDF_PAGE, c_int, c_int) -> FPDF_BOOL;
    fn FORM_OnKeyUp(FPDF_FORMHANDLE, FPDF_PAGE, c_int, c_int) -> FPDF_BOOL;
    fn FORM_OnChar(FPDF_FORMHANDLE, FPDF_PAGE, c_int, c_int) -> FPDF_BOOL;
    fn FORM_ForceToKillFocus(FPDF_FORMHANDLE) -> FPDF_BOOL;
    fn FORM_SetFocusedAnnot(FPDF_FORMHANDLE, FPDF_ANNOTATION) -> FPDF_BOOL;
    fn FORM_GetFocusedText(FPDF_FORMHANDLE, FPDF_PAGE, *mut c_void, c_ulong) -> c_ulong;
    fn FORM_GetSelectedText(FPDF_FORMHANDLE, FPDF_PAGE, *mut c_void, c_ulong) -> c_ulong;
    fn FORM_ReplaceSelection(FPDF_FORMHANDLE, FPDF_PAGE, *const u16);
    fn FORM_SelectAllText(FPDF_FORMHANDLE, FPDF_PAGE) -> FPDF_BOOL;
    fn FORM_Undo(FPDF_FORMHANDLE, FPDF_PAGE) -> FPDF_BOOL;
    fn FORM_Redo(FPDF_FORMHANDLE, FPDF_PAGE) -> FPDF_BOOL;
    fn FPDF_SetFormFieldHighlightColor(FPDF_FORMHANDLE, c_int, c_ulong);
    fn FPDF_SetFormFieldHighlightAlpha(FPDF_FORMHANDLE, u8);
    fn FPDFPage_HasFormFieldAtPoint(FPDF_FORMHANDLE, FPDF_PAGE, f64, f64) -> c_int;
    fn FORM_GetFocusedAnnot(FPDF_FORMHANDLE, *mut c_int, *mut FPDF_ANNOTATION) -> FPDF_BOOL;
    fn FPDF_FFLDraw(FPDF_FORMHANDLE, FPDF_BITMAP, FPDF_PAGE, c_int, c_int, c_int, c_int, c_int, c_int);
}

impl Drop for PdfiumApi {
    fn drop(&mut self) {
        unsafe {
            (self.FPDF_DestroyLibrary)();
            FreeLibrary(self.module);
        }
    }
}

fn last_error_message(api: &PdfiumApi) -> &'static str {
    match unsafe { (api.FPDF_GetLastError)() } {
        2 => "file not found or could not be opened",
        3 => "file is not a PDF or is corrupted",
        4 => ERR_PASSWORD,
        5 => "unsupported security scheme",
        6 => "page not found or content error",
        _ => "unknown error",
    }
}

// --- Library ---

pub struct PdfiumLibrary {
    api: Arc<PdfiumApi>,
}

impl PdfiumLibrary {
    pub fn load(dll_path: &Path) -> Result<Self, String> {
        let wide: Vec<u16> = dll_path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() {
            return Err(format!(
                "Failed to load PDFium DLL from: {} (Win32 Error: {})",
                dll_path.display(),
                std::io::Error::last_os_error()
            ));
        }
        let api = match unsafe { PdfiumApi::resolve(module) } {
            Ok(api) => api,
            Err(e) => {
                unsafe { FreeLibrary(module) };
                return Err(e);
            }
        };
        let config = FPDF_LIBRARY_CONFIG {
            version: 2,
            m_pUserFontPaths: ptr::null_mut(),
            m_pIsolate: ptr::null_mut(),
            m_v8EmbedderSlot: 0,
        };
        unsafe { (api.FPDF_InitLibraryWithConfig)(&config) };
        Ok(Self { api: Arc::new(api) })
    }

    /// Reads the whole file into memory and opens it from there, so the file on
    /// disk is never held open (and can be safely overwritten by `save_to_file`).
    pub fn open_document(&self, path: &Path, password: Option<&str>) -> Result<PdfDocument, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
        self.load_from_memory(bytes, password)
            .map_err(|e| format!("PDFium failed to open {}: {}", path.display(), e))
    }

    /// `password` is needed when the bytes were saved from an encrypted document: saving keeps
    /// the encryption, so its snapshots can only be reopened with the original password.
    pub fn open_document_from_bytes(&self, bytes: Vec<u8>, password: Option<&str>) -> Result<PdfDocument, String> {
        self.load_from_memory(bytes, password)
            .map_err(|e| format!("PDFium failed to load document from memory: {}", e))
    }

    fn load_from_memory(&self, bytes: Vec<u8>, password: Option<&str>) -> Result<PdfDocument, String> {
        let c_pass = password.map(CString::new).transpose().map_err(|e| e.to_string())?;
        let pass_ptr = c_pass.as_ref().map_or(ptr::null(), |p| p.as_ptr());
        let doc = unsafe { (self.api.FPDF_LoadMemDocument64)(bytes.as_ptr() as *const c_void, bytes.len(), pass_ptr) };
        if doc.is_null() {
            return Err(last_error_message(&self.api).to_string());
        }
        Ok(PdfDocument {
            raw: doc,
            api: Arc::clone(&self.api),
            _backing_bytes: bytes,
        })
    }

    pub fn create_empty_document(&self) -> Result<PdfDocument, String> {
        let doc = unsafe { (self.api.FPDF_CreateNewDocument)() };
        if doc.is_null() {
            return Err("Failed to create new PDF document".to_string());
        }
        Ok(PdfDocument {
            raw: doc,
            api: Arc::clone(&self.api),
            _backing_bytes: Vec::new(),
        })
    }
}

// --- Document ---

pub struct PdfDocument {
    pub raw: FPDF_DOCUMENT,
    pub(crate) api: Arc<PdfiumApi>,
    /// Memory the document was loaded from. PDFium reads it lazily, so it must
    /// outlive `raw`; `Drop` closes the document before fields are dropped.
    _backing_bytes: Vec<u8>,
}

impl Drop for PdfDocument {
    fn drop(&mut self) {
        unsafe { (self.api.FPDF_CloseDocument)(self.raw) };
    }
}

impl PdfDocument {
    fn dest_target(&self, dest: FPDF_DEST) -> Option<LinkTarget> {
        if dest.is_null() {
            return None;
        }
        let index = unsafe { (self.api.FPDFDest_GetDestPageIndex)(self.raw, dest) };
        if index < 0 {
            return None;
        }
        let (mut hx, mut hy, mut hz) = (0, 0, 0);
        let (mut x, mut y, mut z) = (0f32, 0f32, 0f32);
        let ok = unsafe { (self.api.FPDFDest_GetLocationInPage)(dest, &mut hx, &mut hy, &mut hz, &mut x, &mut y, &mut z) };
        Some(LinkTarget::Page { index: index as usize, y: (ok != 0 && hy != 0).then_some(y) })
    }

    fn action_target(&self, action: FPDF_ACTION) -> Option<LinkTarget> {
        if action.is_null() {
            return None;
        }
        match unsafe { (self.api.FPDFAction_GetType)(action) } {
            PDFACTION_GOTO => self.dest_target(unsafe { (self.api.FPDFAction_GetDest)(self.raw, action) }),
            PDFACTION_URI => {
                let n = unsafe { (self.api.FPDFAction_GetURIPath)(self.raw, action, ptr::null_mut(), 0) } as usize;
                if n <= 1 {
                    return None;
                }
                let mut buf = vec![0u8; n];
                unsafe { (self.api.FPDFAction_GetURIPath)(self.raw, action, buf.as_mut_ptr() as *mut c_void, n as c_ulong) };
                let s = String::from_utf8_lossy(&buf[..n - 1]).trim().to_string();
                (!s.is_empty()).then_some(LinkTarget::Uri(s))
            }
            _ => None,
        }
    }

    /// The link under (x, y) in page coordinates, if any.
    pub fn link_at(&self, page: &PdfPage, x: f64, y: f64) -> Option<LinkTarget> {
        let link = unsafe { (self.api.FPDFLink_GetLinkAtPoint)(page.raw, x, y) };
        if link.is_null() {
            return None;
        }
        self.dest_target(unsafe { (self.api.FPDFLink_GetDest)(self.raw, link) })
            .or_else(|| self.action_target(unsafe { (self.api.FPDFLink_GetAction)(link) }))
    }

    /// The outline (bookmarks), flattened depth-first. Capped at 5,000 entries and depth 32 to
    /// stay safe on malformed or cyclic outlines.
    pub fn outline(&self) -> Vec<OutlineItem> {
        let mut out = Vec::new();
        let mut stack: Vec<(FPDF_BOOKMARK, usize)> = Vec::new();
        let first = unsafe { (self.api.FPDFBookmark_GetFirstChild)(self.raw, ptr::null_mut()) };
        if !first.is_null() {
            stack.push((first, 0));
        }
        while let Some((bm, depth)) = stack.pop() {
            if out.len() >= 5000 {
                break;
            }
            let n = unsafe { (self.api.FPDFBookmark_GetTitle)(bm, ptr::null_mut(), 0) } as usize;
            let mut buf = vec![0u16; n.div_ceil(2).max(1)];
            if n > 2 {
                unsafe { (self.api.FPDFBookmark_GetTitle)(bm, buf.as_mut_ptr() as *mut c_void, (buf.len() * 2) as c_ulong) };
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let title = String::from_utf16_lossy(&buf[..end]).trim().to_string();
            let target = self
                .dest_target(unsafe { (self.api.FPDFBookmark_GetDest)(self.raw, bm) })
                .or_else(|| self.action_target(unsafe { (self.api.FPDFBookmark_GetAction)(bm) }));
            out.push(OutlineItem { title, depth, target });
            // Push the sibling first so the child (depth-first) is visited next.
            let next = unsafe { (self.api.FPDFBookmark_GetNextSibling)(self.raw, bm) };
            if !next.is_null() && next != bm {
                stack.push((next, depth));
            }
            let child = unsafe { (self.api.FPDFBookmark_GetFirstChild)(self.raw, bm) };
            if !child.is_null() && depth < 32 {
                stack.push((child, depth + 1));
            }
        }
        out
    }

    pub fn page_count(&self) -> usize {
        unsafe { (self.api.FPDF_GetPageCount)(self.raw) }.max(0) as usize
    }

    /// Page size in points without parsing the page. Like `PdfPage::dimensions`,
    /// it already accounts for the page's /Rotate (width/height swapped for 90/270).
    pub fn page_size(&self, index: usize) -> Option<(f32, f32)> {
        let mut size = FS_SIZEF::default();
        let ok = unsafe { (self.api.FPDF_GetPageSizeByIndexF)(self.raw, index as c_int, &mut size) };
        (ok != 0).then_some((size.width, size.height))
    }

    pub fn load_page(&self, page_index: usize) -> Result<PdfPage, String> {
        let page = unsafe { (self.api.FPDF_LoadPage)(self.raw, page_index as c_int) };
        if page.is_null() {
            return Err(format!("Failed to load page index {}", page_index));
        }
        Ok(PdfPage { raw: page, api: Arc::clone(&self.api) })
    }

    pub fn new_page(&self, index: usize, width: f64, height: f64) -> Result<PdfPage, String> {
        let page = unsafe { (self.api.FPDFPage_New)(self.raw, index as c_int, width, height) };
        if page.is_null() {
            return Err("Failed to create new page in document".to_string());
        }
        Ok(PdfPage { raw: page, api: Arc::clone(&self.api) })
    }

    pub fn delete_page(&self, page_index: usize) -> bool {
        if page_index >= self.page_count() {
            return false;
        }
        unsafe { (self.api.FPDFPage_Delete)(self.raw, page_index as c_int) };
        true
    }

    /// Moves the page at `from` so that it ends up at index `to`.
    pub fn move_page(&self, from: usize, to: usize) -> Result<(), String> {
        let count = self.page_count();
        if from >= count || to >= count {
            return Err("page out of range".to_string());
        }
        let index = from as c_int;
        if unsafe { (self.api.FPDF_MovePages)(self.raw, &index, 1, to as c_int) } == 0 {
            return Err("PDFium could not move the page".to_string());
        }
        Ok(())
    }

    /// Copies `pages` of `source` into this document, starting at index `at`.
    pub fn import_pages(&self, source: &PdfDocument, pages: &[usize], at: usize) -> Result<(), String> {
        if pages.is_empty() {
            return Err("no pages to copy".to_string());
        }
        let indices: Vec<c_int> = pages.iter().map(|&p| p as c_int).collect();
        let ok = unsafe { (self.api.FPDF_ImportPagesByIndex)(self.raw, source.raw, indices.as_ptr(), indices.len() as c_ulong, at as c_int) };
        if ok == 0 {
            return Err("PDFium could not copy the pages".to_string());
        }
        Ok(())
    }

    /// Number of digital signatures. Any rewrite of the file invalidates them.
    pub fn signature_count(&self) -> usize {
        unsafe { (self.api.FPDF_GetSignatureCount)(self.raw) }.max(0) as usize
    }

    /// Embeds a TrueType font as a Unicode (CID) font. Same ownership rules as
    /// `load_standard_font`. Only the glyphs in use are kept when the document is saved.
    pub fn load_truetype_font(&self, data: &[u8]) -> Option<FPDF_FONT> {
        let len = u32::try_from(data.len()).ok()?;
        let font = unsafe { (self.api.FPDFText_LoadFont)(self.raw, data.as_ptr(), len, FPDF_FONT_TRUETYPE, 1) };
        (!font.is_null()).then_some(font)
    }

    /// Loads one of the 14 standard PDF fonts. The caller owns the handle and
    /// should release it with `close_font` once every text object created from
    /// it has been inserted into a page.
    pub fn load_standard_font(&self, font_name: &str) -> Option<FPDF_FONT> {
        let c_name = CString::new(font_name).ok()?;
        let font = unsafe { (self.api.FPDFText_LoadStandardFont)(self.raw, c_name.as_ptr()) };
        (!font.is_null()).then_some(font)
    }

    /// Releases a font handle returned by `load_standard_font`.
    pub fn close_font(&self, font: FPDF_FONT) {
        unsafe { (self.api.FPDFFont_Close)(font) };
    }

    fn wrap_object(&self, raw: FPDF_PAGEOBJECT) -> Option<PdfPageObject> {
        (!raw.is_null()).then(|| PdfPageObject { raw, api: Arc::clone(&self.api) })
    }

    pub fn create_text_object(&self, font: FPDF_FONT, font_size: f32) -> Option<PdfPageObject> {
        self.wrap_object(unsafe { (self.api.FPDFPageObj_CreateTextObj)(self.raw, font, font_size) })
    }

    pub fn create_image_object(&self) -> Option<PdfPageObject> {
        self.wrap_object(unsafe { (self.api.FPDFPageObj_NewImageObj)(self.raw) })
    }

    pub fn create_path(&self, x: f32, y: f32) -> Option<PdfPageObject> {
        self.wrap_object(unsafe { (self.api.FPDFPageObj_CreateNewPath)(x, y) })
    }

    pub fn init_form_env(&self) -> Option<PdfFormEnv> {
        let mut callbacks: [Option<unsafe extern "C" fn()>; 15] = [None; 15];
        callbacks[FFI_ON_CHANGE] = Some(unsafe {
            std::mem::transmute::<unsafe extern "C" fn(*mut FPDF_FORMFILLINFO), unsafe extern "C" fn()>(form_changed)
        });
        // Owned as a raw pointer: PDFium keeps and calls back through it for as long as the handle lives.
        let host = Box::into_raw(Box::new(FormHost {
            info: FPDF_FORMFILLINFO { version: 1, callbacks, m_pJsPlatform: ptr::null_mut() },
            changes: std::cell::Cell::new(0),
        }));
        let handle = unsafe { (self.api.FPDFDOC_InitFormFillEnvironment)(self.raw, host as *mut FPDF_FORMFILLINFO) };
        if handle.is_null() {
            drop(unsafe { Box::from_raw(host) });
            return None;
        }
        unsafe {
            (self.api.FORM_DoDocumentOpenAction)(handle);
            (self.api.FORM_DoDocumentJSAction)(handle);
            // Tint fillable fields so people can see where to type (0 = every field type).
            (self.api.FPDF_SetFormFieldHighlightColor)(handle, 0, 0xF68D4C);
            (self.api.FPDF_SetFormFieldHighlightAlpha)(handle, FORM_TINT_ALPHA);
        }
        Some(PdfFormEnv {
            raw: handle,
            host,
            api: Arc::clone(&self.api),
        })
    }

    /// Saves atomically: the PDF is written to a temporary file in the target's
    /// directory, flushed, and then swapped in for the target. An existing file
    /// keeps its permissions, attributes and creation date.
    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        let bytes = self.save_to_bytes()?;
        let file_name = path.file_name().ok_or_else(|| format!("Invalid output path: {}", path.display()))?;
        let mut tmp_name = file_name.to_os_string();
        tmp_name.push(format!(".{}.zpdf-tmp", std::process::id()));
        let tmp_path = path.with_file_name(tmp_name);

        let write = || -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            replace_file(&tmp_path, path)
        };
        write().map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            e.to_string()
        })
    }

    pub fn save_to_bytes(&self) -> Result<Vec<u8>, String> {
        self.save_with(FPDF_NO_INCREMENTAL | FPDF_SUBSET_NEW_FONTS)
    }

    /// The same bytes without password protection, for looking inside. Never written to disk.
    pub fn save_unprotected(&self) -> Result<Vec<u8>, String> {
        self.save_with(FPDF_REMOVE_SECURITY) // PDFium doesn't combine this with other flags
    }

    fn save_with(&self, flags: c_int) -> Result<Vec<u8>, String> {
        #[repr(C)]
        struct StreamWriter {
            writer: FPDF_FILEWRITE,
            buffer: Vec<u8>,
        }

        unsafe extern "C" fn write_block(this: *mut FPDF_FILEWRITE, data: *const c_void, size: c_ulong) -> c_int {
            // `writer` is the first field of the repr(C) StreamWriter.
            let stream = &mut *(this as *mut StreamWriter);
            stream.buffer.extend_from_slice(std::slice::from_raw_parts(data as *const u8, size as usize));
            1
        }

        let mut stream = StreamWriter {
            writer: FPDF_FILEWRITE { version: 1, WriteBlock: write_block },
            buffer: Vec::with_capacity(64 * 1024),
        };
        let ok = unsafe { (self.api.FPDF_SaveAsCopy)(self.raw, &mut stream.writer, flags) };
        if ok == 0 {
            return Err(format!("FPDF_SaveAsCopy failed: {}", last_error_message(&self.api)));
        }
        Ok(stream.buffer)
    }
}

/// Puts `tmp` in place of `target`. `ReplaceFileW` keeps the target's security descriptor,
/// attributes and alternate streams; file systems without it (some network shares) and new files
/// use a plain rename, which is just as atomic.
fn replace_file(tmp: &Path, target: &Path) -> std::io::Result<()> {
    if target.exists() {
        let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(std::iter::once(0)).collect() };
        let (to, from) = (wide(target), wide(tmp));
        let flags = REPLACEFILE_IGNORE_MERGE_ERRORS | REPLACEFILE_IGNORE_ACL_ERRORS;
        if unsafe { ReplaceFileW(to.as_ptr(), from.as_ptr(), ptr::null(), flags, ptr::null_mut(), ptr::null_mut()) } != 0 {
            return Ok(());
        }
    }
    std::fs::rename(tmp, target)
}

// --- Form fill environment ---

const FORM_TINT_ALPHA: u8 = 38;

pub struct PdfFormEnv {
    pub raw: FPDF_FORMHANDLE,
    host: *mut FormHost,
    api: Arc<PdfiumApi>,
}

impl Drop for PdfFormEnv {
    fn drop(&mut self) {
        unsafe {
            (self.api.FPDFDOC_ExitFormFillEnvironment)(self.raw);
            drop(Box::from_raw(self.host));
        }
    }
}

impl PdfFormEnv {
    /// Counts changes PDFium has made to field values, so callers can tell a click that ticked a
    /// box from one that only moved the focus.
    pub fn changes(&self) -> u64 {
        unsafe { (*self.host).changes.get() }
    }

    pub fn on_after_load_page(&self, page: &PdfPage) {
        unsafe { (self.api.FORM_OnAfterLoadPage)(page.raw, self.raw) };
    }

    pub fn on_before_close_page(&self, page: &PdfPage) {
        unsafe { (self.api.FORM_OnBeforeClosePage)(page.raw, self.raw) };
    }

    pub fn on_lbutton_down(&self, page: &PdfPage, modifier: i32, page_x: f64, page_y: f64) -> bool {
        unsafe { (self.api.FORM_OnLButtonDown)(self.raw, page.raw, modifier, page_x, page_y) != 0 }
    }

    pub fn on_lbutton_up(&self, page: &PdfPage, modifier: i32, page_x: f64, page_y: f64) -> bool {
        unsafe { (self.api.FORM_OnLButtonUp)(self.raw, page.raw, modifier, page_x, page_y) != 0 }
    }

    pub fn on_mouse_move(&self, page: &PdfPage, modifier: i32, page_x: f64, page_y: f64) -> bool {
        unsafe { (self.api.FORM_OnMouseMove)(self.raw, page.raw, modifier, page_x, page_y) != 0 }
    }

    pub fn on_key_down(&self, page: &PdfPage, key_code: i32, modifier: i32) -> bool {
        unsafe { (self.api.FORM_OnKeyDown)(self.raw, page.raw, key_code, modifier) != 0 }
    }

    pub fn on_key_up(&self, page: &PdfPage, key_code: i32, modifier: i32) -> bool {
        unsafe { (self.api.FORM_OnKeyUp)(self.raw, page.raw, key_code, modifier) != 0 }
    }

    pub fn on_char(&self, page: &PdfPage, char_code: i32, modifier: i32) -> bool {
        unsafe { (self.api.FORM_OnChar)(self.raw, page.raw, char_code, modifier) != 0 }
    }

    /// True when a form field (widget) lies under (x, y) in page coordinates.
    pub fn field_at(&self, page: &PdfPage, x: f64, y: f64) -> bool {
        unsafe { (self.api.FPDFPage_HasFormFieldAtPoint)(self.raw, page.raw, x, y) >= 0 }
    }

    /// Removes focus from the focused form field (commits its value).
    pub fn kill_focus(&self) -> bool {
        unsafe { (self.api.FORM_ForceToKillFocus)(self.raw) != 0 }
    }

    /// Reads UTF-16 text from a `FORM_Get…Text` function.
    fn form_text(&self, page: &PdfPage, get: unsafe extern "C" fn(FPDF_FORMHANDLE, FPDF_PAGE, *mut c_void, c_ulong) -> c_ulong) -> String {
        let bytes = unsafe { get(self.raw, page.raw, ptr::null_mut(), 0) };
        if bytes <= 2 {
            return String::new();
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
        unsafe { get(self.raw, page.raw, buf.as_mut_ptr() as *mut c_void, bytes) };
        String::from_utf16_lossy(&buf).trim_end_matches('\0').to_string()
    }

    /// Text selected in the focused field.
    pub fn selected_text(&self, page: &PdfPage) -> String {
        self.form_text(page, self.api.FORM_GetSelectedText)
    }

    /// The focused text field on `page` (as an annotation index) and what is in it now, if that
    /// isn't stored in the document yet.
    pub fn focused_text(&self, page: &PdfPage) -> Option<(usize, String)> {
        let mut page_index: c_int = -1;
        let mut annot: FPDF_ANNOTATION = ptr::null_mut();
        unsafe { (self.api.FORM_GetFocusedAnnot)(self.raw, &mut page_index, &mut annot) };
        if annot.is_null() {
            return None;
        }
        let kind = unsafe { (self.api.FPDFAnnot_GetFormFieldType)(self.raw, annot) };
        let index = unsafe { (self.api.FPDFPage_GetAnnotIndex)(page.raw, annot) };
        let stored = self.field_value(annot);
        unsafe { (self.api.FPDFPage_CloseAnnot)(annot) };
        if index < 0 || !matches!(kind, FPDF_FORMFIELD_TEXTFIELD | FPDF_FORMFIELD_COMBOBOX) {
            return None;
        }
        let text = self.form_text(page, self.api.FORM_GetFocusedText);
        (text != stored).then_some((index as usize, text))
    }

    /// Replaces the content of the field behind annotation `index`, as if typed and left.
    pub fn fill_field(&self, page: &PdfPage, index: usize, text: &str) {
        self.on_after_load_page(page);
        let annot = unsafe { (self.api.FPDFPage_GetAnnot)(page.raw, index as c_int) };
        if !annot.is_null() {
            if unsafe { (self.api.FORM_SetFocusedAnnot)(self.raw, annot) } != 0 {
                self.select_all(page);
                self.replace_selection(page, text);
                self.kill_focus();
            }
            unsafe { (self.api.FPDFPage_CloseAnnot)(annot) };
        }
        self.on_before_close_page(page);
    }

    /// Replaces the selection in the focused field (or inserts at the caret).
    pub fn replace_selection(&self, page: &PdfPage, text: &str) {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { (self.api.FORM_ReplaceSelection)(self.raw, page.raw, wide.as_ptr()) };
    }

    pub fn select_all(&self, page: &PdfPage) -> bool {
        unsafe { (self.api.FORM_SelectAllText)(self.raw, page.raw) != 0 }
    }

    /// Undoes (or redoes) typing in the focused field.
    pub fn undo_typing(&self, page: &PdfPage, redo: bool) -> bool {
        unsafe { (if redo { self.api.FORM_Redo } else { self.api.FORM_Undo })(self.raw, page.raw) != 0 }
    }

    fn field_value(&self, annot: FPDF_ANNOTATION) -> String {
        let get = self.api.FPDFAnnot_GetFormFieldValue;
        let bytes = unsafe { get(self.raw, annot, ptr::null_mut(), 0) };
        if bytes <= 2 {
            return String::new();
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
        unsafe { get(self.raw, annot, buf.as_mut_ptr(), bytes) };
        String::from_utf16_lossy(&buf).trim_end_matches('\0').to_string()
    }

    /// Empties the form field behind annotation `index` the way a person would, which also redraws
    /// the other boxes showing the same field. Whatever this can't reach is left to `scrub`.
    pub fn clear_field(&self, page: &PdfPage, index: usize) {
        let api = &self.api;
        let annot = unsafe { (api.FPDFPage_GetAnnot)(page.raw, index as c_int) };
        if annot.is_null() {
            return;
        }
        unsafe {
            let kind = (api.FPDFAnnot_GetFormFieldType)(self.raw, annot);
            if (api.FPDFAnnot_GetSubtype)(annot) == FPDF_ANNOT_WIDGET
                && matches!(kind, FPDF_FORMFIELD_TEXTFIELD | FPDF_FORMFIELD_COMBOBOX)
                && !self.field_value(annot).is_empty()
            {
                // Read-only fields refuse focus, so lift that flag meanwhile.
                let flags = (api.FPDFAnnot_GetFormFieldFlags)(self.raw, annot);
                if flags & 1 != 0 {
                    (api.FPDFAnnot_SetFormFieldFlags)(self.raw, annot, flags & !1);
                }
                if (api.FORM_SetFocusedAnnot)(self.raw, annot) != 0 {
                    (api.FORM_SelectAllText)(self.raw, page.raw);
                    (api.FORM_ReplaceSelection)(self.raw, page.raw, [0u16].as_ptr());
                    (api.FORM_ForceToKillFocus)(self.raw);
                }
                if flags & 1 != 0 {
                    (api.FPDFAnnot_SetFormFieldFlags)(self.raw, annot, flags);
                }
            }
            (api.FPDFPage_CloseAnnot)(annot);
        }
    }

    /// True when a form field / annotation currently has keyboard focus.
    pub fn has_focus(&self) -> bool {
        let mut page_index: c_int = -1;
        let mut annot: FPDF_ANNOTATION = ptr::null_mut();
        let ok = unsafe { (self.api.FORM_GetFocusedAnnot)(self.raw, &mut page_index, &mut annot) };
        if annot.is_null() {
            return false;
        }
        unsafe { (self.api.FPDFPage_CloseAnnot)(annot) };
        ok != 0
    }
}

// --- Page ---

pub struct PdfPage {
    pub raw: FPDF_PAGE,
    api: Arc<PdfiumApi>,
}

impl Drop for PdfPage {
    fn drop(&mut self) {
        unsafe { (self.api.FPDF_ClosePage)(self.raw) };
    }
}

impl PdfPage {
    /// Page size in points, already accounting for /Rotate (see `PdfDocument::page_size`).
    pub fn dimensions(&self) -> (f64, f64) {
        unsafe { ((self.api.FPDF_GetPageWidthF)(self.raw) as f64, (self.api.FPDF_GetPageHeightF)(self.raw) as f64) }
    }

    /// Page /Rotate as quarter turns clockwise (0..=3).
    pub fn rotation(&self) -> i32 {
        unsafe { (self.api.FPDFPage_GetRotation)(self.raw) }
    }

    pub fn set_rotation(&self, rotation: i32) {
        unsafe { (self.api.FPDFPage_SetRotation)(self.raw, rotation.rem_euclid(4)) };
    }

    pub fn rotate_clockwise(&self) {
        self.set_rotation(self.rotation() + 1);
    }

    pub fn generate_content(&self) -> bool {
        unsafe { (self.api.FPDFPage_GenerateContent)(self.raw) != 0 }
    }

    pub fn load_text_page(&self) -> Result<PdfTextPage, String> {
        let tp = unsafe { (self.api.FPDFText_LoadPage)(self.raw) };
        if tp.is_null() {
            return Err("Failed to load TextPage from PDF page".to_string());
        }
        Ok(PdfTextPage { raw: tp, api: Arc::clone(&self.api) })
    }

    pub fn count_objects(&self) -> usize {
        unsafe { (self.api.FPDFPage_CountObjects)(self.raw) }.max(0) as usize
    }

    pub fn get_object(&self, index: usize) -> Option<PdfPageObject> {
        let raw = unsafe { (self.api.FPDFPage_GetObject)(self.raw, index as c_int) };
        (!raw.is_null()).then(|| PdfPageObject { raw, api: Arc::clone(&self.api) })
    }

    /// Transfers ownership of `obj` to the page.
    pub fn insert_object(&self, obj: &PdfPageObject) -> bool {
        unsafe { (self.api.FPDFPage_InsertObject)(self.raw, obj.raw) };
        true
    }

    /// Like `insert_object`, but places it at `index` in the drawing order.
    pub fn insert_object_at(&self, obj: &PdfPageObject, index: usize) -> bool {
        unsafe { (self.api.FPDFPage_InsertObjectAtIndex)(self.raw, obj.raw, index) != 0 }
    }

    /// Detaches `obj` from the page; the caller must then `destroy()` it.
    pub fn remove_object(&self, obj: &PdfPageObject) -> bool {
        unsafe { (self.api.FPDFPage_RemoveObject)(self.raw, obj.raw) != 0 }
    }

    pub fn annot_count(&self) -> usize {
        unsafe { (self.api.FPDFPage_GetAnnotCount)(self.raw) }.max(0) as usize
    }

    /// Bounding rect of annotation `index`.
    pub fn annot_rect(&self, index: usize) -> Option<RectF> {
        let annot = unsafe { (self.api.FPDFPage_GetAnnot)(self.raw, index as c_int) };
        if annot.is_null() {
            return None;
        }
        let mut rect = RectF::default();
        let ok = unsafe { (self.api.FPDFAnnot_GetRect)(annot, &mut rect) };
        unsafe { (self.api.FPDFPage_CloseAnnot)(annot) };
        (ok != 0).then_some(rect)
    }

    /// Removes annotation `index` and marks it, so that `scrub` can empty it where something else
    /// (the form's field list, a pop-up) keeps it in the file.
    pub fn redact_annot(&self, index: usize) -> Result<(), String> {
        let annot = unsafe { (self.api.FPDFPage_GetAnnot)(self.raw, index as c_int) };
        let mut marked = false;
        if !annot.is_null() {
            unsafe {
                marked = (self.api.FPDFAnnot_SetStringValue)(annot, crate::scrub::REMOVED_MARK.as_ptr(), [b'1' as u16, 0].as_ptr()) != 0;
                (self.api.FPDFPage_CloseAnnot)(annot);
            }
        }
        if marked && self.remove_annot(index) {
            Ok(())
        } else {
            Err("an annotation or form field there can't be removed".to_string())
        }
    }

    pub fn remove_annot(&self, index: usize) -> bool {
        unsafe { (self.api.FPDFPage_RemoveAnnot)(self.raw, index as c_int) != 0 }
    }

    /// Creates a highlight annotation covering `rects` (one quad per rect) with
    /// RGBA `color`. Returns its annotation index. PDFium generates the
    /// appearance stream from /QuadPoints and /C when rendering and saving.
    pub fn create_highlight_annot(&self, rects: &[RectF], color: (u8, u8, u8, u8)) -> Result<usize, String> {
        if rects.is_empty() {
            return Err("Highlight needs at least one rectangle".to_string());
        }
        let api = &self.api;
        unsafe {
            let annot = (api.FPDFPage_CreateAnnot)(self.raw, FPDF_ANNOT_HIGHLIGHT);
            if annot.is_null() {
                return Err("FPDFPage_CreateAnnot(HIGHLIGHT) failed".to_string());
            }
            let mut ok = (api.FPDFAnnot_SetColor)(
                annot,
                FPDFANNOT_COLORTYPE_Color,
                color.0 as c_uint,
                color.1 as c_uint,
                color.2 as c_uint,
                color.3 as c_uint,
            ) != 0;
            let mut bbox = rects[0].normalized();
            for r in rects {
                let r = r.normalized();
                bbox.left = bbox.left.min(r.left);
                bbox.right = bbox.right.max(r.right);
                bbox.bottom = bbox.bottom.min(r.bottom);
                bbox.top = bbox.top.max(r.top);
                // Quad order per the PDF spec: top-left, top-right, bottom-left, bottom-right.
                let quad = FS_QUADPOINTSF {
                    x1: r.left,
                    y1: r.top,
                    x2: r.right,
                    y2: r.top,
                    x3: r.left,
                    y3: r.bottom,
                    x4: r.right,
                    y4: r.bottom,
                };
                ok &= (api.FPDFAnnot_AppendAttachmentPoints)(annot, &quad) != 0;
            }
            ok &= (api.FPDFAnnot_SetRect)(annot, &bbox) != 0;
            let index = (api.FPDFPage_GetAnnotIndex)(self.raw, annot);
            (api.FPDFPage_CloseAnnot)(annot);
            if !ok || index < 0 {
                if index >= 0 {
                    (api.FPDFPage_RemoveAnnot)(self.raw, index);
                }
                return Err("Failed to configure highlight annotation".to_string());
            }
            Ok(index as usize)
        }
    }

    /// Renders the page into a `width`×`height` BGRA buffer. `rotate` is an
    /// extra rotation on top of the page's own /Rotate (which PDFium applies itself).
    pub fn render_into_buffer(&self, buffer: &mut [u8], width: i32, height: i32, stride: i32, rotate: i32, flags: i32) -> Result<(), String> {
        self.render_impl(buffer, width, height, stride, (0, 0, width, height), rotate, flags | SCREEN_FLAGS, None)
    }

    /// Renders the page's own content, without annotations and form fields, into a BGRA buffer.
    pub fn render_content(&self, buffer: &mut [u8], width: i32, height: i32, rotate: i32) -> Result<(), String> {
        self.render_impl(buffer, width, height, width * 4, (0, 0, width, height), rotate, 0, None)
    }

    /// Renders the whole page for paper into a `width`×`height` BGRA buffer, turned by `rotate`
    /// quarter turns clockwise on top of its own /Rotate.
    pub fn render_for_print(&self, buffer: &mut [u8], width: i32, height: i32, rotate: i32, form: Option<&PdfFormEnv>) -> Result<(), String> {
        // The on-screen field tint must not end up on paper.
        let tint = |alpha: u8| {
            if let Some(f) = form {
                unsafe { (self.api.FPDF_SetFormFieldHighlightAlpha)(f.raw, alpha) };
            }
        };
        tint(0);
        let result = self.render_impl(buffer, width, height, width * 4, (0, 0, width, height), rotate, PRINT_FLAGS, form.map(|f| f.raw));
        tint(FORM_TINT_ALPHA);
        result
    }

    /// Renders the page scaled to `size_x`×`size_y` device pixels with its
    /// top-left corner at (`start_x`, `start_y`) (may be negative) into a
    /// `buf_w`×`buf_h` BGRA buffer, i.e. a clipped region of the full page.
    /// The page's /Rotate is applied by PDFium; no extra rotation is added.
    pub fn render_region(
        &self,
        buffer: &mut [u8],
        buf_w: i32,
        buf_h: i32,
        stride: i32,
        start_x: i32,
        start_y: i32,
        size_x: i32,
        size_y: i32,
        form: Option<FPDF_FORMHANDLE>,
    ) -> Result<(), String> {
        self.render_impl(buffer, buf_w, buf_h, stride, (start_x, start_y, size_x, size_y), 0, SCREEN_FLAGS, form)
    }

    fn render_impl(
        &self,
        buffer: &mut [u8],
        buf_w: i32,
        buf_h: i32,
        stride: i32,
        (start_x, start_y, size_x, size_y): (i32, i32, i32, i32),
        rotate: i32,
        flags: i32,
        form: Option<FPDF_FORMHANDLE>,
    ) -> Result<(), String> {
        if buf_w <= 0 || buf_h <= 0 || stride < buf_w * 4 {
            return Err(format!("Invalid bitmap geometry {}x{} stride {}", buf_w, buf_h, stride));
        }
        let required = stride as usize * buf_h as usize;
        if buffer.len() < required {
            return Err(format!("Buffer too small: {} < {}", buffer.len(), required));
        }
        let api = &self.api;
        unsafe {
            let bitmap = (api.FPDFBitmap_CreateEx)(buf_w, buf_h, FPDFBitmap_BGRA, buffer.as_mut_ptr() as *mut c_void, stride);
            if bitmap.is_null() {
                return Err("FPDFBitmap_CreateEx failed".to_string());
            }
            (api.FPDFBitmap_FillRect)(bitmap, 0, 0, buf_w, buf_h, 0xFFFF_FFFF);
            (api.FPDF_RenderPageBitmap)(bitmap, self.raw, start_x, start_y, size_x, size_y, rotate, flags);
            if let Some(h_form) = form {
                (api.FPDF_FFLDraw)(h_form, bitmap, self.raw, start_x, start_y, size_x, size_y, rotate, flags);
            }
            (api.FPDFBitmap_Destroy)(bitmap);
        }
        Ok(())
    }

    pub fn device_to_page(
        &self,
        start_x: i32,
        start_y: i32,
        size_x: i32,
        size_y: i32,
        rotate: i32,
        device_x: i32,
        device_y: i32,
    ) -> Option<(f64, f64)> {
        let (mut x, mut y) = (0.0f64, 0.0f64);
        let ok = unsafe {
            (self.api.FPDF_DeviceToPage)(self.raw, start_x, start_y, size_x, size_y, rotate, device_x, device_y, &mut x, &mut y)
        };
        (ok != 0).then_some((x, y))
    }

    pub fn page_to_device(
        &self,
        start_x: i32,
        start_y: i32,
        size_x: i32,
        size_y: i32,
        rotate: i32,
        page_x: f64,
        page_y: f64,
    ) -> Option<(i32, i32)> {
        let (mut x, mut y) = (0i32, 0i32);
        let ok = unsafe {
            (self.api.FPDF_PageToDevice)(self.raw, start_x, start_y, size_x, size_y, rotate, page_x, page_y, &mut x, &mut y)
        };
        (ok != 0).then_some((x, y))
    }
}

// --- Text page ---

pub struct PdfTextPage {
    pub raw: FPDF_TEXTPAGE,
    api: Arc<PdfiumApi>,
}

impl Drop for PdfTextPage {
    fn drop(&mut self) {
        unsafe { (self.api.FPDFText_ClosePage)(self.raw) };
    }
}

impl PdfTextPage {
    pub fn count_chars(&self) -> usize {
        unsafe { (self.api.FPDFText_CountChars)(self.raw) }.max(0) as usize
    }

    pub fn get_char_unicode(&self, index: usize) -> Option<char> {
        char::from_u32(unsafe { (self.api.FPDFText_GetUnicode)(self.raw, index as c_int) })
    }

    pub fn get_char_box(&self, index: usize) -> Option<RectF> {
        let (mut l, mut r, mut b, mut t) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let ok = unsafe { (self.api.FPDFText_GetCharBox)(self.raw, index as c_int, &mut l, &mut r, &mut b, &mut t) };
        (ok != 0).then_some(RectF { left: l as f32, top: t as f32, right: r as f32, bottom: b as f32 })
    }

    pub fn get_char_index_at_pos(&self, x: f64, y: f64, x_tol: f64, y_tol: f64) -> Option<usize> {
        let idx = unsafe { (self.api.FPDFText_GetCharIndexAtPos)(self.raw, x, y, x_tol, y_tol) };
        (idx >= 0).then_some(idx as usize)
    }

    /// Text of the characters `start..start+count` in reading order.
    pub fn text_range(&self, start: usize, count: usize) -> String {
        if count == 0 {
            return String::new();
        }
        let mut buf = vec![0u16; count + 1];
        let n = unsafe { (self.api.FPDFText_GetText)(self.raw, start as c_int, count as c_int, buf.as_mut_ptr()) };
        let n = (n.max(1) as usize - 1).min(count);
        String::from_utf16_lossy(&buf[..n])
    }

    /// Line-by-line highlight rectangles for the characters `start..start+count`.
    pub fn range_rects(&self, start: usize, count: usize) -> Vec<RectF> {
        let n = unsafe { (self.api.FPDFText_CountRects)(self.raw, start as c_int, count as c_int) };
        (0..n.max(0))
            .filter_map(|i| {
                let (mut l, mut t, mut r, mut b) = (0f64, 0f64, 0f64, 0f64);
                let ok = unsafe { (self.api.FPDFText_GetRect)(self.raw, i, &mut l, &mut t, &mut r, &mut b) };
                (ok != 0).then_some(RectF { left: l as f32, top: t as f32, right: r as f32, bottom: b as f32 })
            })
            .collect()
    }

    /// Selects characters intersecting `rect` and returns the extracted text
    /// plus merged per-line highlight rects.
    pub fn select_text_in_rect(&self, rect: RectF) -> (String, Vec<RectF>) {
        let sel = rect.normalized();
        let mut matched = Vec::new();
        for i in 0..self.count_chars() {
            if let Some(cb) = self.get_char_box(i) {
                let cb = cb.normalized();
                if cb.right > cb.left && cb.top > cb.bottom && cb.intersects(&sel) {
                    matched.push((i, cb));
                }
            }
        }

        let mut out_text = String::new();
        let mut merged: Vec<RectF> = Vec::new();
        let mut prev: Option<(usize, RectF)> = None;
        for &(idx, cbox) in &matched {
            if let Some((p_idx, pr)) = prev {
                if idx > p_idx + 1 {
                    let same_line = (cbox.bottom - pr.bottom).abs() < 6.0;
                    if same_line && idx - p_idx <= 4 {
                        // Keep the (box-less) spaces between words on the same line.
                        out_text.extend(((p_idx + 1)..idx).filter_map(|g| self.get_char_unicode(g)));
                    } else if !same_line {
                        out_text.push_str("\r\n");
                    } else {
                        out_text.push(' ');
                    }
                }
            }
            if let Some(ch) = self.get_char_unicode(idx).filter(|&c| c != '\0') {
                out_text.push(ch);
            }
            match merged.last_mut() {
                Some(last) if (cbox.bottom - last.bottom).abs() < 5.0 && (cbox.left - last.right).abs() < 18.0 => {
                    last.left = last.left.min(cbox.left);
                    last.right = last.right.max(cbox.right);
                    last.bottom = last.bottom.min(cbox.bottom);
                    last.top = last.top.max(cbox.top);
                }
                _ => merged.push(cbox),
            }
            prev = Some((idx, cbox));
        }
        (out_text.trim().to_string(), merged)
    }

    /// Returns the bounding rect of every match of `query`.
    pub fn search(&self, query: &str, match_case: bool) -> Vec<RectF> {
        if query.is_empty() {
            return Vec::new();
        }
        let wide: Vec<u16> = query.encode_utf16().chain(std::iter::once(0)).collect();
        let flags: c_ulong = if match_case { 0x01 } else { 0x00 };
        let api = &self.api;
        let handle = unsafe { (api.FPDFText_FindStart)(self.raw, wide.as_ptr(), flags, 0) };
        if handle.is_null() {
            return Vec::new();
        }
        let mut results = Vec::new();
        unsafe {
            while (api.FPDFText_FindNext)(handle) != 0 {
                let start = (api.FPDFText_GetSchResultIndex)(handle);
                let count = (api.FPDFText_GetSchCount)(handle);
                let mut bbox: Option<RectF> = None;
                for i in start.max(0)..(start + count).max(0) {
                    if let Some(r) = self.get_char_box(i as usize) {
                        let r = r.normalized();
                        bbox = Some(match bbox {
                            None => r,
                            Some(b) => RectF {
                                left: b.left.min(r.left),
                                right: b.right.max(r.right),
                                bottom: b.bottom.min(r.bottom),
                                top: b.top.max(r.top),
                            },
                        });
                    }
                }
                if let Some(b) = bbox.filter(|b| b.left < b.right && b.bottom < b.top) {
                    results.push(b);
                }
            }
            (api.FPDFText_FindClose)(handle);
        }
        results
    }
}

// --- Page object ---

/// The font of an existing text run.
pub struct PdfFont<'a> {
    raw: FPDF_FONT,
    api: &'a PdfiumApi,
}

impl PdfFont<'_> {
    pub fn style(&self) -> crate::fonts::Style {
        let flags = unsafe { (self.api.FPDFFont_GetFlags)(self.raw) }; // PDF font descriptor flags
        crate::fonts::Style {
            mono: flags & 1 != 0,
            serif: flags & 2 != 0,
            italic: flags & 64 != 0,
            bold: unsafe { (self.api.FPDFFont_GetWeight)(self.raw) } >= 600 || flags & (1 << 18) != 0,
        }
    }

    /// Outline points of the glyph drawn for `c`.
    fn outline(&self, c: char) -> Vec<(u32, u32)> {
        unsafe {
            let path = (self.api.FPDFFont_GetGlyphPath)(self.raw, c as c_uint, 100.0);
            if path.is_null() {
                return Vec::new();
            }
            (0..(self.api.FPDFGlyphPath_CountGlyphSegments)(path))
                .map(|i| {
                    let (mut x, mut y) = (0.0f32, 0.0f32);
                    let segment = (self.api.FPDFGlyphPath_GetGlyphPathSegment)(path, i);
                    if !segment.is_null() {
                        (self.api.FPDFPathSegment_GetPoint)(segment, &mut x, &mut y);
                    }
                    (x.to_bits(), y.to_bits())
                })
                .collect()
        }
    }

    /// What this font draws for characters it doesn't have: the shape of a private-use character,
    /// and any shape that unrelated characters share. (Some fonts have the same shape for "a" and
    /// "A", so case doesn't count as a difference.)
    fn placeholder(&self) -> Vec<Vec<(u32, u32)>> {
        const UNRELATED: usize = 3;
        let mut shapes: Vec<(Vec<(u32, u32)>, Vec<char>)> = Vec::new();
        for c in ('!'..='~').filter(|c| !c.is_ascii_uppercase()).chain("\u{a4}\u{a7}\u{b1}\u{b5}\u{b6}\u{bf}\u{d7}\u{de}\u{f0}".chars()) {
            let outline = self.outline(c);
            match shapes.iter_mut().find(|s| s.0 == outline) {
                Some(s) => s.1.push(c),
                None => shapes.push((outline, vec![c])),
            }
        }
        let shared = shapes.into_iter().filter(|s| s.1.len() >= UNRELATED).map(|s| s.0);
        std::iter::once(self.outline('\u{e5e5}')).chain(shared).collect()
    }

    /// The characters of `text` this font can't draw. Most PDFs embed only the letters they use;
    /// for others, the font draws nothing or an empty box.
    pub fn missing(&self, text: &str) -> Vec<char> {
        let unknown = self.placeholder();
        let mut missing = Vec::new();
        for c in text.chars().filter(|c| !c.is_control()) {
            let shown = if c.is_whitespace() {
                let mut width = 0.0f32;
                unsafe { (self.api.FPDFFont_GetGlyphWidth)(self.raw, c as c_uint, 100.0, &mut width) != 0 && width > 0.0 }
            } else {
                let outline = self.outline(c);
                !outline.is_empty() && !unknown.contains(&outline)
            };
            if !shown && !missing.contains(&c) {
                missing.push(c);
            }
        }
        missing
    }
}

/// See `PdfPageObject::plain_box`. Colours are RGBA.
pub struct PlainBox {
    pub area: RectF,
    pub fill: Option<(u8, u8, u8, u8)>,
    pub stroke: Option<((u8, u8, u8, u8), f32)>,
    pub dashed: bool,
}

/// A page object handle. Objects returned by `PdfPage::get_object` are owned by
/// the page; objects from `PdfDocument::create_*` are owned by the caller until
/// inserted (`PdfPage::insert_object`) or destroyed (`destroy`).
pub struct PdfPageObject {
    pub raw: FPDF_PAGEOBJECT,
    api: Arc<PdfiumApi>,
}

impl PdfPageObject {
    pub fn get_type(&self) -> c_int {
        unsafe { (self.api.FPDFPageObj_GetType)(self.raw) }
    }

    pub fn is_text(&self) -> bool {
        self.get_type() == FPDF_PAGEOBJ_TEXT
    }

    pub fn get_bounds(&self) -> Option<RectF> {
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let ok = unsafe { (self.api.FPDFPageObj_GetBounds)(self.raw, &mut l, &mut b, &mut r, &mut t) };
        (ok != 0).then_some(RectF { left: l, top: t, right: r, bottom: b })
    }

    /// Object transform matrix (a, b, c, d, e, f).
    pub fn get_matrix(&self) -> Option<[f32; 6]> {
        let mut m = FS_MATRIX::default();
        let ok = unsafe { (self.api.FPDFPageObj_GetMatrix)(self.raw, &mut m) };
        (ok != 0).then_some([m.a, m.b, m.c, m.d, m.e, m.f])
    }

    pub fn get_text(&self, text_page: &PdfTextPage) -> Option<String> {
        let getter = self.api.FPDFTextObj_GetText;
        // Length is in bytes, including the UTF-16 terminator.
        let bytes = unsafe { getter(self.raw, text_page.raw, ptr::null_mut(), 0) };
        if bytes == 0 {
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
        let written = unsafe { getter(self.raw, text_page.raw, buf.as_mut_ptr(), bytes) };
        if written == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf).trim_matches('\0').to_string())
    }

    pub fn get_font_size(&self) -> Option<f32> {
        let mut size = 0.0f32;
        let ok = unsafe { (self.api.FPDFTextObj_GetFontSize)(self.raw, &mut size) };
        (ok != 0).then_some(size)
    }

    /// The font of a text object. It belongs to the document and must not be closed.
    pub fn font(&self) -> Option<PdfFont<'_>> {
        let raw = unsafe { (self.api.FPDFTextObj_GetFont)(self.raw) };
        (!raw.is_null()).then_some(PdfFont { raw, api: &self.api })
    }

    pub fn fill_color(&self) -> Option<(u8, u8, u8, u8)> {
        let (mut r, mut g, mut b, mut a) = (0, 0, 0, 0);
        let ok = unsafe { (self.api.FPDFPageObj_GetFillColor)(self.raw, &mut r, &mut g, &mut b, &mut a) };
        (ok != 0).then_some((r as u8, g as u8, b as u8, a as u8))
    }

    /// The corners of a straight line or an upright rectangle: a border, bar or background, not a
    /// drawing. None for anything else.
    pub fn plain_box(&self) -> Option<PlainBox> {
        const MOST_SEGMENTS: i32 = 6;
        if self.get_type() != FPDF_PAGEOBJ_PATH {
            return None;
        }
        let count = unsafe { (self.api.FPDFPath_CountSegments)(self.raw) };
        let [a, b, c, d, e, f] = self.get_matrix()?;
        if !(2..=MOST_SEGMENTS).contains(&count) {
            return None;
        }
        let mut points = Vec::new();
        for i in 0..count {
            let (mut x, mut y) = (0.0f32, 0.0f32);
            unsafe {
                let segment = (self.api.FPDFPath_GetPathSegment)(self.raw, i);
                if segment.is_null()
                    || (self.api.FPDFPathSegment_GetType)(segment) == FPDF_SEGMENT_BEZIERTO
                    || (self.api.FPDFPathSegment_GetPoint)(segment, &mut x, &mut y) == 0
                {
                    return None;
                }
            }
            points.push((a * x + c * y + e, b * x + d * y + f));
        }
        let distinct = |mut v: Vec<f32>| {
            v.sort_by(f32::total_cmp);
            v.dedup_by(|a, b| (*a - *b).abs() < 0.01);
            (v.len() <= 2).then(|| (v[0], v[v.len() - 1]))
        };
        let (left, right) = distinct(points.iter().map(|p| p.0).collect())?;
        let (bottom, top) = distinct(points.iter().map(|p| p.1).collect())?;
        let (mut fill, mut stroke, mut width) = (0, 0, 0.0f32);
        let (mut r, mut g, mut bl, mut al) = (0, 0, 0, 0);
        unsafe {
            (self.api.FPDFPath_GetDrawMode)(self.raw, &mut fill, &mut stroke);
            (self.api.FPDFPageObj_GetStrokeWidth)(self.raw, &mut width);
            (self.api.FPDFPageObj_GetStrokeColor)(self.raw, &mut r, &mut g, &mut bl, &mut al);
        }
        Some(PlainBox {
            area: RectF { left, top, right, bottom },
            fill: if fill != 0 { self.fill_color() } else { None },
            stroke: (stroke != 0).then_some(((r as u8, g as u8, bl as u8, al as u8), width * (a * d - b * c).abs().sqrt())),
            dashed: unsafe { (self.api.FPDFPageObj_GetDashCount)(self.raw) } > 0,
        })
    }

    /// Fill, outline, invisible and so on, as in the PDF `Tr` operator.
    pub fn text_mode(&self) -> i32 {
        unsafe { (self.api.FPDFTextObj_GetTextRenderMode)(self.raw) }
    }

    pub fn set_text_mode(&self, mode: i32) -> bool {
        unsafe { (self.api.FPDFTextObj_SetTextRenderMode)(self.raw, mode) != 0 }
    }

    /// Unties the object from what marked content says about it: descriptions, or the original of
    /// a placed picture. Only layers stay, because they decide whether it is visible.
    pub fn remove_marks(&self) {
        unsafe {
            for i in (0..(self.api.FPDFPageObj_CountMarks)(self.raw).max(0)).rev() {
                let mark = (self.api.FPDFPageObj_GetMark)(self.raw, i as c_ulong);
                let (mut name, mut bytes) = ([0u16; 8], 0);
                if mark.is_null() {
                    continue;
                }
                let read = (self.api.FPDFPageObjMark_GetName)(mark, name.as_mut_ptr() as *mut c_void, std::mem::size_of_val(&name) as c_ulong, &mut bytes);
                if read == 0 || !name.starts_with(&[b'O' as u16, b'C' as u16, 0]) {
                    (self.api.FPDFPageObj_RemoveMark)(self.raw, mark);
                }
            }
        }
    }

    /// Removes the hidden text that marked content offers to screen readers and for copying.
    /// Returns whether there was any.
    pub fn remove_text_alternatives(&self) -> bool {
        let mut found = false;
        unsafe {
            for i in 0..(self.api.FPDFPageObj_CountMarks)(self.raw).max(0) {
                let mark = (self.api.FPDFPageObj_GetMark)(self.raw, i as c_ulong);
                if !mark.is_null() {
                    for key in [c"ActualText", c"Alt", c"E"] {
                        found |= (self.api.FPDFPageObjMark_RemoveParam)(self.raw, mark, key.as_ptr()) != 0;
                    }
                }
            }
        }
        found
    }

    pub fn set_text(&self, text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { (self.api.FPDFText_SetText)(self.raw, wide.as_ptr()) != 0 }
    }

    pub fn transform(&self, a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) {
        unsafe { (self.api.FPDFPageObj_Transform)(self.raw, a, b, c, d, e, f) };
    }

    /// Frees an object that is not (or no longer) owned by a page.
    pub fn destroy(self) {
        unsafe { (self.api.FPDFPageObj_Destroy)(self.raw) };
    }

    pub fn path_move_to(&self, x: f32, y: f32) -> bool {
        unsafe { (self.api.FPDFPath_MoveTo)(self.raw, x, y) != 0 }
    }

    pub fn path_line_to(&self, x: f32, y: f32) -> bool {
        unsafe { (self.api.FPDFPath_LineTo)(self.raw, x, y) != 0 }
    }

    pub fn path_close(&self) -> bool {
        unsafe { (self.api.FPDFPath_Close)(self.raw) != 0 }
    }

    pub fn path_set_draw_mode(&self, fill_mode: i32, stroke: bool) -> bool {
        unsafe { (self.api.FPDFPath_SetDrawMode)(self.raw, fill_mode, stroke as FPDF_BOOL) != 0 }
    }

    pub fn set_fill_color(&self, r: u8, g: u8, b: u8, a: u8) -> bool {
        unsafe { (self.api.FPDFPageObj_SetFillColor)(self.raw, r as c_uint, g as c_uint, b as c_uint, a as c_uint) != 0 }
    }

    pub fn set_stroke_color(&self, r: u8, g: u8, b: u8, a: u8) -> bool {
        unsafe { (self.api.FPDFPageObj_SetStrokeColor)(self.raw, r as c_uint, g as c_uint, b as c_uint, a as c_uint) != 0 }
    }

    pub fn set_stroke_width(&self, width: f32) -> bool {
        unsafe { (self.api.FPDFPageObj_SetStrokeWidth)(self.raw, width) != 0 }
    }

    /// Replaces the image object's pixel data (the image XObject stream is
    /// rewritten in place, so the previous data is not kept in the document).
    pub fn set_image_bitmap(&self, pages: &mut [FPDF_PAGE], bitmap: FPDF_BITMAP) -> bool {
        let p_ptr = if pages.is_empty() { ptr::null_mut() } else { pages.as_mut_ptr() };
        unsafe { (self.api.FPDFImageObj_SetBitmap)(p_ptr, pages.len() as c_int, self.raw, bitmap) != 0 }
    }

    /// Decoded image pixels as a PDFium bitmap (caller owns it).
    pub fn get_image_bitmap(&self) -> Option<PdfBitmap> {
        let raw = unsafe { (self.api.FPDFImageObj_GetBitmap)(self.raw) };
        (!raw.is_null()).then(|| PdfBitmap { raw, api: Arc::clone(&self.api) })
    }

    pub fn set_image_matrix(&self, a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) -> bool {
        unsafe { (self.api.FPDFImageObj_SetMatrix)(self.raw, a, b, c, d, e, f) != 0 }
    }
}

// --- Owned bitmap ---

/// A PDFium-allocated bitmap, destroyed on drop.
pub struct PdfBitmap {
    pub raw: FPDF_BITMAP,
    api: Arc<PdfiumApi>,
}

impl Drop for PdfBitmap {
    fn drop(&mut self) {
        unsafe { (self.api.FPDFBitmap_Destroy)(self.raw) };
    }
}

impl PdfBitmap {
    /// New PDFium-owned bitmap; `alpha` selects BGRA instead of BGRx.
    pub fn new(doc: &PdfDocument, width: i32, height: i32, alpha: bool) -> Option<PdfBitmap> {
        let raw = unsafe { (doc.api.FPDFBitmap_Create)(width, height, alpha as c_int) };
        (!raw.is_null()).then(|| PdfBitmap { raw, api: Arc::clone(&doc.api) })
    }

    pub fn width(&self) -> i32 {
        unsafe { (self.api.FPDFBitmap_GetWidth)(self.raw) }
    }

    pub fn height(&self) -> i32 {
        unsafe { (self.api.FPDFBitmap_GetHeight)(self.raw) }
    }

    pub fn stride(&self) -> i32 {
        unsafe { (self.api.FPDFBitmap_GetStride)(self.raw) }
    }

    /// One of the `FPDFBitmap_*` format constants.
    pub fn format(&self) -> c_int {
        unsafe { (self.api.FPDFBitmap_GetFormat)(self.raw) }
    }

    /// Bytes per pixel for the bitmap's format.
    pub fn bytes_per_pixel(&self) -> usize {
        match self.format() {
            FPDFBitmap_Gray => 1,
            FPDFBitmap_BGR => 3,
            FPDFBitmap_BGRx | FPDFBitmap_BGRA => 4,
            _ => 0,
        }
    }

    /// The pixel buffer (`stride * height` bytes).
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        let len = self.stride().max(0) as usize * self.height().max(0) as usize;
        let ptr = unsafe { (self.api.FPDFBitmap_GetBuffer)(self.raw) };
        if ptr.is_null() || len == 0 {
            return &mut [];
        }
        unsafe { std::slice::from_raw_parts_mut(ptr, len) }
    }
}
