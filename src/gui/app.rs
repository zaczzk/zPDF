//! Application state.

use super::gfx::Gfx;
use super::render::{PageCache, RenderCache};
use super::theme::Theme;
use super::toolbar::Button;
use super::win32::*;
use crate::editor::UndoManager;
use super::disk::Stamp;
use super::recovery::{Origin, Recovery};
use crate::pdfium::{LinkTarget, OutlineItem, PdfDocument, PdfFormEnv, PdfPage, PdfiumLibrary, RectF};
use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;
use std::time::Instant;

pub const TIMER_TOAST: usize = 1;
pub const TIMER_RENDER: usize = 2;
pub const TIMER_SCROLL: usize = 3;
pub const TIMER_SEARCH: usize = 4;
pub const TIMER_TOOLTIP: usize = 5;
pub const TIMER_RECOVERY: usize = 6;
pub const TIMER_DRAG: usize = 7;

pub const ID_EDITOR: usize = 1001;
pub const ID_SEARCH: usize = 1002;
pub const ID_GOTO: usize = 1003;
pub const ID_PROMPT: usize = 1004;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pan,
    Select,
    Edit,
    Highlight,
    StampCheck,
    StampCross,
    Redact,
}

impl Tool {
    pub fn hint(self, redact_clear: bool) -> &'static str {
        match self {
            Tool::Pan => "Drag to pan  ·  click form fields to fill them",
            Tool::Select => "Drag across text to select  ·  Ctrl+C copies",
            Tool::Edit => "Click text to edit it, or empty space to add text  ·  Enter commits, Esc cancels",
            Tool::Highlight => "Drag across text to highlight it",
            Tool::StampCheck | Tool::StampCross => "Click to place a stamp",
            Tool::Redact if redact_clear => "Drag a box: content inside is permanently removed (no black bar)",
            Tool::Redact => "Drag a box: content inside is permanently removed and covered in black",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    None,
    Width,
    Page,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    Move,
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

pub struct PageLayout {
    /// Size in PDF points, /Rotate already applied.
    pub w_pt: f64,
    pub h_pt: f64,
    /// Size on screen in device pixels at the current zoom.
    pub w: i32,
    pub h: i32,
    /// Top edge inside the scrollable content.
    pub y: i32,
}

/// What the left mouse button is currently dragging.
pub enum Drag {
    None,
    Pan { x: i32, y: i32, sx: i32, sy: i32 },
    VThumb { grab: i32 },
    HThumb { grab: i32 },
    /// `anchor` is the character where the drag started; None means box selection.
    Select { page: usize, from: (f64, f64), to: (f64, f64), anchor: Option<usize> },
    Redact { page: usize, from: (f64, f64), to: (f64, f64) },
    Gizmo { handle: Handle, mouse: (i32, i32), orig: (f64, f64, f64, f64) },
    /// Edit tool: a press on an existing text run. Without real movement the release opens the
    /// in-place editor (`down` is where it was pressed); with movement it moves the run.
    MoveText { page: usize, object: usize, bounds: RectF, from: (f64, f64), to: (f64, f64), down: (i32, i32), moved: bool },
    /// A press that PDFium's form layer consumed; the release goes there too.
    Form { page: usize },
    /// A page thumbnail; with movement it reorders the page. `y` is the pointer.
    Thumb { page: usize, down: (i32, i32), y: i32, moved: bool },
}

pub struct ImageGizmo {
    pub page: usize,
    /// Bottom-left corner and size in PDF points.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub px_w: u32,
    pub px_h: u32,
    pub pixels: Vec<u8>,
}

pub struct TextEditor {
    pub hwnd: HWND,
    pub font: HFONT,
    pub page: usize,
    pub object: Option<usize>,
    pub original: String,
    pub at: (f64, f64),
    pub size: f32,
    /// Where the EDIT control sits (client coordinates), for drawing its focus ring.
    pub rect: RECT,
}

#[derive(Default)]
pub struct Selection {
    pub text: String,
    pub rects: Vec<(usize, RectF)>,
}

/// A page and its text layer held for the duration of a text-selection gesture, so mouse moves
/// don't re-parse the page. Field order matters: the text page closes before its page.
pub struct SelText {
    pub text: crate::pdfium::PdfTextPage,
    /// Kept alive only because `text` borrows its PDFium handle.
    pub _page: PdfPage,
    pub index: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Pages,
    Outline,
}

/// A document about to be opened.
#[derive(Clone)]
pub enum OpenSource {
    File(PathBuf),
    /// A recovery copy already adopted by this session, and where the original lives.
    Recovered { copy: PathBuf, origin: Origin },
}

impl OpenSource {
    /// Where the user thinks the document is.
    pub fn shown_path(&self) -> Option<&PathBuf> {
        match self {
            OpenSource::File(p) => Some(p),
            OpenSource::Recovered { origin, .. } => origin.path.as_ref(),
        }
    }
}

/// What the text typed into the prompt card is for.
#[derive(Clone)]
pub enum PromptKind {
    OpenPassword(OpenSource),
    /// Password of a PDF whose pages go in before page `at`.
    InsertPassword { path: PathBuf, at: usize },
    ExtractPages,
}

impl PromptKind {
    pub fn is_password(&self) -> bool {
        !matches!(self, PromptKind::ExtractPages)
    }
}

/// The modal card with one text box.
pub struct Prompt {
    pub kind: PromptKind,
    pub edit: HWND,
    pub error: String,
    pub card: RECT,
    pub ok: RECT,
    pub cancel: RECT,
}

impl Selection {
    pub fn clear(&mut self) {
        self.text.clear();
        self.rects.clear();
    }
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }
}

pub struct SearchMatch {
    pub page: usize,
    pub rect: RectF,
}

pub struct Search {
    pub open: bool,
    pub edit: HWND,
    pub query: String,
    pub matches: Vec<SearchMatch>,
    pub current: Option<usize>,
    pub card: RECT,
    pub prev: RECT,
    pub next: RECT,
    pub close: RECT,
    /// Pages still to search (popped from the back), the query being searched, and whether we
    /// already scrolled to the first hit.
    pub pending: Vec<usize>,
    pub running: String,
    pub jumped: bool,
    /// The query changed; the next timer tick restarts the search.
    pub restart: bool,
}

impl Default for Search {
    fn default() -> Self {
        Search {
            open: false,
            edit: ptr::null_mut(),
            query: String::new(),
            matches: Vec::new(),
            current: None,
            card: RECT::default(),
            prev: RECT::default(),
            next: RECT::default(),
            close: RECT::default(),
            pending: Vec::new(),
            running: String::new(),
            jumped: false,
            restart: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Default)]
pub struct Banner {
    pub card: RECT,
    pub yes: RECT,
    pub never: RECT,
}

/// Anything the pointer can hover that has hover styling or a tooltip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hot {
    Button(usize),
    SearchPrev,
    SearchNext,
    SearchClose,
    BannerYes,
    BannerNever,
    Recent(usize),
    WelcomeOpen,
    VScroll,
    HScroll,
    PageBox,
    TabPages,
    TabOutline,
    OutlineRow(usize),
    PromptOk,
    PromptCancel,
}

pub struct Doc {
    // Field order matters only for documentation; `Drop` below closes things explicitly.
    pub pages: PageCache,
    pub form: Option<PdfFormEnv>,
    pub pdf: PdfDocument,
    pub path: Option<PathBuf>,
    pub outline: Vec<OutlineItem>,
    pub history: UndoManager,
    /// Unsaved AcroForm input (not tracked by the undo history).
    pub form_dirty: bool,
    /// Page whose form field currently has keyboard focus.
    pub form_focus: Option<usize>,
    /// `PdfFormEnv::changes` when it was last looked at.
    pub form_seen: u64,
    /// Goes up with every form entry; with the history id it identifies the document's state.
    pub form_rev: u64,
    /// Form entries that no undo snapshot contains.
    pub form_unrecorded: bool,
    /// Kept so undo snapshots, which are encrypted like the document, can be reopened.
    pub password: Option<String>,
    /// The file as it was when it was read or last written.
    pub stamp: Option<Stamp>,
    /// Digitally signed, and the user hasn't yet been told that saving breaks the signature.
    pub warn_signed: bool,
}

impl Doc {
    pub fn new(pdf: PdfDocument, path: Option<PathBuf>, stamp: Option<Stamp>, password: Option<String>) -> Self {
        let form = pdf.init_form_env();
        let outline = pdf.outline();
        let warn_signed = pdf.signature_count() > 0;
        Doc {
            pages: PageCache::new(),
            form,
            pdf,
            path,
            outline,
            history: UndoManager::new(),
            form_dirty: false,
            form_focus: None,
            form_seen: 0,
            form_rev: 0,
            form_unrecorded: false,
            password,
            stamp,
            warn_signed,
        }
    }

    pub fn page(&mut self, idx: usize) -> Option<&PdfPage> {
        self.pages.get(&self.pdf, self.form.as_ref(), idx, self.form_focus)
    }

    pub fn page_and_form(&mut self, idx: usize) -> Option<(&PdfPage, Option<&PdfFormEnv>)> {
        let form = self.form.as_ref();
        let page = self.pages.get(&self.pdf, form, idx, self.form_focus)?;
        Some((page, form))
    }

    pub fn page_count(&self) -> usize {
        self.pdf.page_count()
    }

    /// Identifies the current content; changes with every edit, undo, redo and form entry.
    pub fn state(&self) -> (u64, u64) {
        (self.history.current_id(), self.form_rev)
    }

    pub fn origin(&self) -> Origin {
        Origin { path: self.path.clone(), stamp: self.stamp }
    }

    /// Records that form content changed.
    pub fn form_changed(&mut self) {
        self.form_dirty = true;
        self.form_unrecorded = true;
        self.form_rev += 1;
    }

    /// Picks up changes PDFium made to field values since the last look (ticked boxes, choices,
    /// text committed when a field loses focus). Returns true if there were any.
    pub fn sync_form(&mut self) -> bool {
        let now = self.form.as_ref().map_or(0, |f| f.changes());
        let changed = now != self.form_seen;
        self.form_seen = now;
        if changed {
            self.form_changed();
        }
        changed
    }

    pub fn is_dirty(&self) -> bool {
        self.form_dirty || !self.history.is_at_saved_point()
    }

    pub fn name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.pdf".into())
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        // Pages close before the form environment, which exits before the document closes.
        self.pages.clear(self.form.as_ref());
        self.form = None;
    }
}

pub struct App {
    pub hwnd: HWND,
    pub pdfium: Arc<PdfiumLibrary>,
    pub icon: HICON,
    pub gfx: Gfx,
    pub theme: Theme,

    pub doc: Option<Doc>,
    pub cache: RenderCache,

    // Geometry (client pixels)
    pub width: i32,
    pub height: i32,
    pub toolbar_h: i32,
    pub status_h: i32,
    pub sidebar_w: i32,
    pub sidebar_visible: bool,

    // View
    pub zoom: f64,
    pub fit: Fit,
    pub layouts: Vec<PageLayout>,
    pub content_w: i32,
    pub content_h: i32,
    pub scroll_x: i32,
    pub scroll_y: i32,
    pub target_y: f64,
    /// Page last gone to on purpose; see `current_page`.
    pub went_to: Option<usize>,
    pub sidebar_scroll: i32,
    pub thumb_slots: Vec<RECT>,
    /// While set, painting uses stretched previews instead of rendering tiles synchronously.
    pub interacting_until: Option<Instant>,

    // Interaction
    pub tool: Tool,
    pub redact_clear: bool,
    pub drag: Drag,
    pub hot: Option<Hot>,
    pub tooltip: Option<Hot>,
    pub hover_text: Option<RECT>,
    pub selection: Selection,
    pub editor: Option<TextEditor>,
    pub gizmo: Option<ImageGizmo>,
    pub search: Search,
    pub goto_edit: HWND,
    pub edit_brush: *mut std::ffi::c_void,
    pub wheel_accum: i32,
    pub over_form_field: bool,
    pub hover_link: Option<LinkTarget>,
    /// Link pressed in the hand tool; followed on release unless the press turned into a pan.
    pub pending_link: Option<LinkTarget>,
    /// Scroll positions to return to with Alt+Left after following links.
    pub back_stack: Vec<(i32, i32)>,
    pub sel_text: Option<SelText>,
    /// (time, x, y, clicks) of the last click, for double/triple-click detection.
    pub last_click: (Instant, i32, i32, u32),
    pub sidebar_tab: SidebarTab,
    pub outline_scroll: i32,
    pub outline_rows: Vec<RECT>,
    pub tab_pages: RECT,
    pub tab_outline: RECT,
    pub prompt: Option<Prompt>,
    pub recovery: Recovery,
    /// The keyboard-shortcuts card is showing.
    pub help: bool,

    // Chrome
    pub buttons: Vec<Button>,
    /// There is room for the name next to the icon.
    pub show_brand: bool,
    pub page_box: RECT,
    pub welcome_open: RECT,
    pub recent: Vec<PathBuf>,
    pub recent_rects: Vec<RECT>,
    pub banner: Option<Banner>,
    pub toast: Option<(String, ToastKind)>,

    // Back buffer
    pub bb_dc: HDC,
    pub bb_bmp: HBITMAP,
    pub bb_old: HGDIOBJ,
    pub bb_size: (i32, i32),
}

impl App {
    pub fn new(hwnd: HWND, pdfium: Arc<PdfiumLibrary>, icon: HICON) -> Self {
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let theme = super::theme::current();
        let mut app = App {
            hwnd,
            pdfium,
            icon,
            gfx: Gfx::new(dpi),
            theme,
            doc: None,
            cache: RenderCache::new(),
            width: 0,
            height: 0,
            toolbar_h: 0,
            status_h: 0,
            sidebar_w: 0,
            sidebar_visible: true,
            zoom: 100.0,
            fit: Fit::None,
            layouts: Vec::new(),
            content_w: 0,
            content_h: 0,
            scroll_x: 0,
            scroll_y: 0,
            target_y: 0.0,
            went_to: None,
            sidebar_scroll: 0,
            thumb_slots: Vec::new(),
            interacting_until: None,
            tool: Tool::Pan,
            redact_clear: false,
            drag: Drag::None,
            hot: None,
            tooltip: None,
            hover_text: None,
            selection: Selection::default(),
            editor: None,
            gizmo: None,
            search: Search::default(),
            goto_edit: ptr::null_mut(),
            edit_brush: ptr::null_mut(),
            wheel_accum: 0,
            over_form_field: false,
            hover_link: None,
            pending_link: None,
            back_stack: Vec::new(),
            sel_text: None,
            last_click: (Instant::now(), 0, 0, 0),
            sidebar_tab: SidebarTab::Pages,
            outline_scroll: 0,
            outline_rows: Vec::new(),
            tab_pages: RECT::default(),
            tab_outline: RECT::default(),
            prompt: None,
            recovery: Recovery::new(),
            help: false,
            buttons: Vec::new(),
            show_brand: true,
            page_box: RECT::default(),
            welcome_open: RECT::default(),
            recent: super::settings::recent_files(),
            recent_rects: Vec::new(),
            banner: if crate::default_app::should_prompt_default_app() { Some(Banner::default()) } else { None },
            toast: None,
            bb_dc: ptr::null_mut(),
            bb_bmp: ptr::null_mut(),
            bb_old: ptr::null_mut(),
            bb_size: (0, 0),
        };
        app.apply_metrics();
        app.apply_theme();
        app
    }

    pub fn s(&self, v: i32) -> i32 {
        self.gfx.s(v)
    }

    pub fn apply_metrics(&mut self) {
        self.toolbar_h = self.s(48);
        self.status_h = self.s(28);
        self.sidebar_w = self.s(184);
        self.gfx.warm();
    }

    pub fn apply_theme(&mut self) {
        self.theme = super::theme::current();
        super::theme::apply_to_window(self.hwnd, &self.theme);
        unsafe {
            if !self.edit_brush.is_null() {
                DeleteObject(self.edit_brush);
            }
            self.edit_brush = CreateSolidBrush(self.theme.card);
        }
        self.invalidate();
    }

    pub fn invalidate(&self) {
        unsafe { InvalidateRect(self.hwnd, ptr::null(), 0) };
    }

    pub fn timer(&self, id: usize, ms: u32) {
        unsafe { SetTimer(self.hwnd, id, ms, ptr::null_mut()) };
    }

    pub fn kill_timer(&self, id: usize) {
        unsafe { KillTimer(self.hwnd, id) };
    }

    pub fn toast(&mut self, msg: impl Into<String>, kind: ToastKind) {
        let msg = msg.into();
        // Longer messages stay long enough to read.
        let msg_ms = msg.chars().count() as u32 * 55;
        self.toast = Some((msg, kind));
        self.timer(TIMER_TOAST, if kind == ToastKind::Error { 5000 } else { 1800.max(msg_ms) });
        self.invalidate();
    }

    pub fn update_title(&self) {
        let title = match &self.doc {
            Some(d) => format!("{}{} — zPDF", if d.is_dirty() { "● " } else { "" }, d.name()),
            None => "zPDF".to_string(),
        };
        let w = wide(&title);
        unsafe { SetWindowTextW(self.hwnd, w.as_ptr()) };
    }

    /// Call after any change to page content: drops caches for that page and refreshes chrome.
    pub fn page_changed(&mut self, page: usize) {
        self.cache.invalidate_page(page);
        self.sel_text = None;
        self.blur_form();
        if let Some(d) = &mut self.doc {
            d.pages.forget(d.form.as_ref(), page);
        }
        self.update_title();
        self.invalidate();
    }

    /// Call after pages were added, removed, rotated or the document was replaced. Everything
    /// that refers to pages by index is rebuilt or dropped.
    pub fn structure_changed(&mut self) {
        self.cache.clear();
        self.sel_text = None;
        self.selection.clear();
        self.blur_form();
        if let Some(d) = &mut self.doc {
            d.pages.clear(d.form.as_ref());
            d.outline = d.pdf.outline();
        }
        self.relayout();
        if self.search.open && !self.search.query.trim().is_empty() {
            super::search::run(self);
        }
        self.update_title();
        self.invalidate();
    }

    /// Takes keyboard focus from the form field that has it. PDFium stores what was typed only at
    /// that moment, so this has to happen before saving, closing or dropping the field's page.
    pub fn blur_form(&mut self) {
        let Some(d) = &mut self.doc else { return };
        if let Some(page) = d.form_focus.take() {
            if let Some(f) = &d.form {
                f.kill_focus();
            }
            // Dirty since the first keystroke; this only picks up the committed value.
            if d.sync_form() {
                self.update_title();
            }
            self.cache.invalidate_page(page);
            self.invalidate();
        }
    }

    pub fn page_count(&self) -> usize {
        self.doc.as_ref().map_or(0, |d| d.page_count())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            for h in [self.search.edit, self.goto_edit] {
                if !h.is_null() {
                    DestroyWindow(h);
                }
            }
            if let Some(ed) = self.editor.take() {
                DestroyWindow(ed.hwnd);
                DeleteObject(ed.font);
            }
            if !self.edit_brush.is_null() {
                DeleteObject(self.edit_brush);
            }
            if !self.bb_dc.is_null() {
                SelectObject(self.bb_dc, self.bb_old);
                DeleteObject(self.bb_bmp);
                DeleteDC(self.bb_dc);
            }
        }
        // Close the document (and its pages/forms) before the PDFium library handle goes away.
        self.sel_text = None;
        if let Some(p) = self.prompt.take() {
            unsafe { DestroyWindow(p.edit) };
        }
        self.doc = None;
    }
}
