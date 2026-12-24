// zPDF: Zero-dependency native Rust PDF viewer & editor
// Module: Editor, Hit-testing, Vector Stamps, Annotations, Redaction & Undo/Redo

use std::collections::VecDeque;
use std::ffi::c_void;

use crate::fonts::Style;
use crate::pdfium::{
    PdfBitmap, PdfDocument, PdfFormEnv, PdfPage, PdfPageObject, PlainBox, RectF, FPDFBitmap_BGRA, FPDF_FILLMODE_NONE,
    FPDF_FILLMODE_WINDING, FPDF_FONT, FPDF_PAGEOBJ_FORM, FPDF_PAGEOBJ_IMAGE,
};
use crate::scrub::PdfFile;

// --- Undo / Redo ---

#[derive(Clone, Debug)]
pub enum EditAction {
    InsertTextRun {
        page_index: usize,
        object_index: usize,
        text: String,
        page_x: f64,
        page_y: f64,
        font_size: f32,
    },
    InsertImage {
        page_index: usize,
        object_index: usize,
        width_px: u32,
        height_px: u32,
        bgra_pixels: Vec<u8>,
        page_x: f64,
        page_y: f64,
        width_pt: f64,
        height_pt: f64,
    },
    InsertStamp {
        page_index: usize,
        object_index: usize,
        checkmark: bool,
        page_x: f64,
        page_y: f64,
        size_pt: f32,
    },
    /// Highlight annotation created by `add_highlight_annot`; undo with `remove_annot`.
    HighlightAnnot {
        page_index: usize,
        annot_index: usize,
        rects: Vec<RectF>,
        color: (u8, u8, u8, u8),
    },
    InsertBlankPage {
        page_index: usize,
        width_pt: f64,
        height_pt: f64,
    },
    DocumentSnapshot {
        before_bytes: Vec<u8>,
        after_bytes: Vec<u8>,
        active_page_before: usize,
        active_page_after: usize,
    },
    /// A page moved to another position; undo moves it back.
    MovePage {
        from: usize,
        to: usize,
    },
    RotatePage {
        page_index: usize,
        old_rotation: i32,
        new_rotation: i32,
    },
}

impl EditAction {
    /// Approximate heap + inline size, used for the undo memory budget.
    fn approx_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + match self {
                EditAction::InsertTextRun { text, .. } => text.len(),
                EditAction::InsertImage { bgra_pixels, .. } => bgra_pixels.len(),
                EditAction::HighlightAnnot { rects, .. } => rects.len() * std::mem::size_of::<RectF>(),
                EditAction::DocumentSnapshot { before_bytes, after_bytes, .. } => before_bytes.len() + after_bytes.len(),
                _ => 0,
            }
    }
}

/// An action temporarily taken out of the history while it is being applied.
pub struct HistoryEntry {
    id: u64,
    pub action: EditAction,
    from_undo: bool,
    /// What the entry counted for in the budget when it was taken out.
    size: usize,
}

/// Default undo history budget.
const UNDO_MEMORY_LIMIT: usize = 256 * 1024 * 1024;

/// Undo/redo stacks with a memory cap and saved-point tracking.
///
/// Every pushed action gets a unique id; the document state is identified by
/// the id of the action on top of the undo stack (or `base_id` when it is
/// empty). `mark_saved` records the current state id, and `is_at_saved_point`
/// compares against it, so dirty state stays correct across undo/redo.
pub struct UndoManager {
    undo_stack: VecDeque<(u64, EditAction)>,
    redo_stack: Vec<(u64, EditAction)>,
    next_id: u64,
    /// State id when the undo stack is empty (advances when old entries are dropped).
    base_id: u64,
    saved_id: Option<u64>,
    bytes: usize,
    max_bytes: usize,
}

impl UndoManager {
    pub fn new() -> Self {
        Self {
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            next_id: 1,
            base_id: 0,
            saved_id: Some(0),
            bytes: 0,
            max_bytes: UNDO_MEMORY_LIMIT,
        }
    }

    /// Drops all history and treats the current document state as saved
    /// (call after opening or reloading a document).
    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.bytes = 0;
        self.base_id = self.next_id;
        self.next_id += 1;
        self.saved_id = Some(self.base_id);
    }

    /// Records a new action. Clears the redo stack, then drops the oldest undo
    /// entries while the history exceeds the memory budget (the newest entry is
    /// always kept, even if it alone is over budget).
    pub fn push(&mut self, action: EditAction) {
        for (_, a) in self.redo_stack.drain(..) {
            self.bytes -= a.approx_bytes();
        }
        self.bytes += action.approx_bytes();
        self.undo_stack.push_back((self.next_id, action));
        self.next_id += 1;
        while self.bytes > self.max_bytes && self.undo_stack.len() > 1 {
            if let Some((id, old)) = self.undo_stack.pop_front() {
                self.bytes -= old.approx_bytes();
                self.base_id = id;
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Moves the newest action to the redo stack (no copy) and returns it so
    /// the caller can apply its inverse.
    pub fn undo(&mut self) -> Option<&EditAction> {
        let entry = self.undo_stack.pop_back()?;
        self.redo_stack.push(entry);
        self.redo_stack.last().map(|(_, a)| a)
    }

    /// Moves the next redo action back to the undo stack (no copy) and returns
    /// it so the caller can re-apply it.
    pub fn redo(&mut self) -> Option<&EditAction> {
        let entry = self.redo_stack.pop()?;
        self.undo_stack.push_back(entry);
        self.undo_stack.back().map(|(_, a)| a)
    }

    /// Takes the newest action off the undo stack so the caller can apply its inverse, then hand
    /// it back with `finish_undo` (success) or `cancel` (failure, state unchanged).
    pub fn take_undo(&mut self) -> Option<HistoryEntry> {
        self.undo_stack.pop_back().map(|(id, action)| HistoryEntry { id, size: action.approx_bytes(), action, from_undo: true })
    }

    /// Takes the next redo action; hand it back with `finish_redo` or `cancel`.
    /// The caller may update the action (e.g. new object indices after re-insertion).
    pub fn take_redo(&mut self) -> Option<HistoryEntry> {
        self.redo_stack.pop().map(|(id, action)| HistoryEntry { id, size: action.approx_bytes(), action, from_undo: false })
    }

    pub fn finish_undo(&mut self, e: HistoryEntry) {
        self.recount(&e);
        self.redo_stack.push((e.id, e.action));
    }

    pub fn finish_redo(&mut self, e: HistoryEntry) {
        self.recount(&e);
        self.undo_stack.push_back((e.id, e.action));
    }

    /// Applying an entry may have changed its size.
    fn recount(&mut self, e: &HistoryEntry) {
        self.bytes = self.bytes + e.action.approx_bytes() - e.size;
    }

    /// Puts an entry back where it came from after it failed to apply.
    pub fn cancel(&mut self, e: HistoryEntry) {
        self.recount(&e);
        if e.from_undo {
            self.undo_stack.push_back((e.id, e.action));
        } else {
            self.redo_stack.push((e.id, e.action));
        }
    }

    /// The action `take_undo` / `take_redo` would return next.
    pub fn peek(&self, forward: bool) -> Option<&EditAction> {
        if forward { self.redo_stack.last() } else { self.undo_stack.back() }.map(|(_, a)| a)
    }

    /// Forgets which state is on disk: the document stays "unsaved" until the next save (used for
    /// a recovered document, whose content exists nowhere else).
    pub fn mark_never_saved(&mut self) {
        self.saved_id = None;
    }

    /// Identifies the current document state; changes with every edit, undo and redo.
    pub fn current_id(&self) -> u64 {
        self.undo_stack.back().map_or(self.base_id, |(id, _)| *id)
    }

    /// Records the current state as the one written to disk.
    pub fn mark_saved(&mut self) {
        self.saved_id = Some(self.current_id());
    }

    /// True when the document matches the last saved (or opened) state.
    pub fn is_at_saved_point(&self) -> bool {
        self.saved_id == Some(self.current_id())
    }
}

// --- Hit-testing & text ---

/// Spatially tests for text page objects on a PDF page at (pdf_x, pdf_y).
/// Returns (object_index, text, bounds) if a text run was clicked.
pub fn hit_test_text_object(page: &PdfPage, pdf_x: f32, pdf_y: f32, padding: f32) -> Option<(usize, String, RectF)> {
    let count = page.count_objects();
    let text_page = page.load_text_page().ok()?;
    let text_objects = || {
        (0..count)
            .rev()
            .filter_map(|i| page.get_object(i).map(|o| (i, o)))
            .filter(|(_, o)| o.is_text())
            .filter_map(|(i, o)| o.get_bounds().map(|b| (i, o, b.normalized())))
    };

    // 1. Direct object bounds test (padded).
    for (i, obj, b) in text_objects() {
        let hit_box = RectF { left: b.left - padding, right: b.right + padding, bottom: b.bottom - padding, top: b.top + padding };
        if hit_box.contains(pdf_x, pdf_y) {
            return Some((i, obj.get_text(&text_page).unwrap_or_default(), b));
        }
    }

    // 2. Character-level proximity fallback.
    let tol = padding as f64 * 2.0;
    let char_idx = text_page.get_char_index_at_pos(pdf_x as f64, pdf_y as f64, tol, tol)?;
    let cb = text_page.get_char_box(char_idx)?;
    for (i, obj, b) in text_objects() {
        if b.contains(cb.left, cb.bottom) || b.contains(cb.right, cb.top) {
            return Some((i, obj.get_text(&text_page).unwrap_or_default(), b));
        }
    }
    None
}

/// Generates the page content stream and returns the index of the last object.
fn commit(page: &PdfPage) -> Result<usize, String> {
    if !page.generate_content() {
        return Err("Failed to generate page content stream".to_string());
    }
    Ok(page.count_objects().saturating_sub(1))
}

/// Inserts a detached object into `page`, destroying it if insertion fails.
fn insert_owned(page: &PdfPage, obj: PdfPageObject) -> Result<(), String> {
    if page.insert_object(&obj) {
        Ok(())
    } else {
        obj.destroy();
        Err("Failed to insert object into page".to_string())
    }
}

/// Letters of `wanted` that did not survive being written to the page, because the font has no
/// glyph for them. PDFium substitutes or drops those silently.
fn missing_chars(doc: &PdfDocument, page_index: usize, object_index: usize, wanted: &str) -> Vec<char> {
    let stored = doc.load_page(page_index).ok().and_then(|page| {
        let text_page = page.load_text_page().ok()?;
        page.get_object(object_index)?.get_text(&text_page)
    });
    let stored = stored.unwrap_or_default();
    let mut missing: Vec<char> = Vec::new();
    for c in wanted.chars() {
        // Hyphens and ligatures are normalised by PDFium's text extraction.
        let normalised = c.is_whitespace() || c.is_control() || matches!(c, '-' | '\u{ad}' | '\u{2010}'..='\u{2011}' | '\u{fb00}'..='\u{fb06}');
        if !normalised && !stored.contains(c) && !missing.contains(&c) {
            missing.push(c);
        }
    }
    missing
}

fn list_chars(chars: &[char]) -> String {
    let shown: Vec<String> = chars.iter().take(6).map(|c| c.to_string()).collect();
    format!("{}{}", shown.join(" "), if chars.len() > 6 { " …" } else { "" })
}

/// How `edit_text_run` got the new text onto the page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextEdit {
    /// The run's own font lacks a letter, so the run now uses a similar font.
    pub similar_font: bool,
    /// Other parts of the page look different now; see `Look`.
    pub disturbed: bool,
}

/// Changes the text of an existing run. Most PDFs embed only the letters they use, so if the run's
/// font can't show all of `new_text`, the run is set in a similar font instead.
///
/// The old text can't always be put back exactly (ligatures, hand-placed letters), so callers must
/// keep a copy of the document to undo this, also when it returns an error.
pub fn edit_text_run(doc: &PdfDocument, page_index: usize, object_index: usize, old_text: &str, new_text: &str) -> Result<TextEdit, String> {
    let page = doc.load_page(page_index)?;
    let obj = page
        .get_object(object_index)
        .filter(|o| o.is_text())
        .ok_or_else(|| "Text object not found on page".to_string())?;
    let look = Look::of(&page)?;
    let changed: Vec<RectF> = obj.get_bounds().into_iter().collect();
    // The page may offer the old text to screen readers and for copying.
    if obj.remove_text_alternatives() {
        for other in (0..page.count_objects()).filter_map(|i| page.get_object(i)) {
            other.remove_text_alternatives();
        }
    }
    let visible = |s: &str| s.chars().filter(|c| !c.is_whitespace() && !c.is_control()).count();
    let missing = obj.font().map(|f| f.missing(new_text)).unwrap_or_default();
    // Fonts made of drawings (Type 3) have no outlines to look at; then not even the letters
    // already on the page are found, and the result is checked below instead.
    let readable = visible(old_text) == 0 || obj.font().is_some_and(|f| visible(&f.missing(old_text).iter().collect::<String>()) < visible(&unique(old_text)));
    let similar_font = if readable && !missing.is_empty() {
        replace_run(doc, &page, object_index, obj, new_text).map_err(|e| format!("this text's font has no {}, and {e}", list_chars(&missing)))?;
        true
    } else {
        if !obj.set_text(new_text) {
            return Err("this text can't be changed".to_string());
        }
        false
    };
    commit(&page)?;
    drop(page);
    let disturbed = disturbs(doc, page_index, object_index, &look, changed)?;
    let missing = missing_chars(doc, page_index, object_index, new_text);
    if !missing.is_empty() && disturbed {
        return Err("this page uses features that zPDF can't edit".to_string());
    } else if !missing.is_empty() {
        return Err(format!("this text's font has no {}", list_chars(&missing)));
    }
    Ok(TextEdit { similar_font, disturbed })
}

/// Whether anything but the object at `object_index` looks different now.
fn disturbs(doc: &PdfDocument, page_index: usize, object_index: usize, look: &Look, mut changed: Vec<RectF>) -> Result<bool, String> {
    let page = doc.load_page(page_index)?;
    changed.extend(page.get_object(object_index).and_then(|o| o.get_bounds()));
    Ok(!look.is_kept(&page, &changed)?)
}

/// Whether adding something to a page needs `adds_safely`. In older PDFs, a group of objects can
/// use the page's fonts and images without the page itself using them. PDFium takes them for
/// unused, and drops them whenever it writes the page.
pub fn has_groups(page: &PdfPage) -> bool {
    (0..page.count_objects()).filter_map(|i| page.get_object(i)).any(|o| o.get_type() == FPDF_PAGEOBJ_FORM)
}

/// Runs `add`, which adds an object to a page and returns its index. An error if that spoils
/// something else on the page; the caller must then go back to an earlier copy of the document.
pub fn adds_safely(doc: &PdfDocument, page_index: usize, add: impl FnOnce(&PdfDocument) -> Result<usize, String>) -> Result<usize, String> {
    let look = Look::of(&doc.load_page(page_index)?)?;
    let index = add(doc)?;
    if disturbs(doc, page_index, index, &look, Vec::new())? {
        return Err("part of this page would disappear".to_string());
    }
    Ok(index)
}

/// `s` with each character once.
fn unique(s: &str) -> String {
    let mut out = String::new();
    s.chars().for_each(|c| if !out.contains(c) { out.push(c) });
    out
}

/// Puts `text` in place of a text run, with the same size, colour and position but another font.
fn replace_run(doc: &PdfDocument, page: &PdfPage, object_index: usize, old: PdfPageObject, text: &str) -> Result<(), String> {
    let style = old.font().map(|f| f.style()).unwrap_or_default();
    let font = FontGuard { doc, font: font_for(doc, text, style)? };
    let new = doc
        .create_text_object(font.font, old.get_font_size().unwrap_or(12.0))
        .ok_or_else(|| "Failed to create text object".to_string())?;
    if !new.set_text(text) {
        new.destroy();
        return Err("Failed to set text on new object".to_string());
    }
    if let Some([a, b, c, d, e, f]) = old.get_matrix() {
        new.transform(a as f64, b as f64, c as f64, d as f64, e as f64, f as f64);
    }
    if let Some((r, g, b, a)) = old.fill_color() {
        new.set_fill_color(r, g, b, a);
    }
    if old.text_mode() > 0 {
        new.set_text_mode(old.text_mode()); // outlined, or invisible as over a scan
    }
    if !page.insert_object_at(&new, object_index) {
        new.destroy();
        return Err("Failed to insert object into page".to_string());
    }
    if !page.remove_object(&old) {
        return Err("Failed to remove the old text".to_string());
    }
    old.destroy();
    Ok(())
}

/// Translates a page object by (dx, dy) PDF points and regenerates the content stream. As with
/// `edit_text_run`, callers must keep a copy of the document to undo this.
/// Returns whether other parts of the page look different now.
pub fn move_page_object(doc: &PdfDocument, page_index: usize, object_index: usize, dx: f64, dy: f64) -> Result<bool, String> {
    let page = doc.load_page(page_index)?;
    let obj = page.get_object(object_index).ok_or_else(|| "Object not found on page".to_string())?;
    let look = Look::of(&page)?;
    let changed: Vec<RectF> = obj.get_bounds().into_iter().collect();
    obj.transform(1.0, 0.0, 0.0, 1.0, dx, dy);
    commit(&page)?;
    drop(page);
    disturbs(doc, page_index, object_index, &look, changed)
}

/// Closes a standard font handle when dropped.
struct FontGuard<'a> {
    doc: &'a PdfDocument,
    font: FPDF_FONT,
}

impl Drop for FontGuard<'_> {
    fn drop(&mut self) {
        self.doc.close_font(self.font);
    }
}

/// Rotation matrix (a, b, c, d) that makes new content appear upright on a page displayed with
/// `rotation` quarter turns (its /Rotate entry, as on many scans).
fn upright(rotation: i32) -> (f64, f64, f64, f64) {
    match rotation.rem_euclid(4) {
        1 => (0.0, 1.0, -1.0, 0.0),
        2 => (-1.0, 0.0, 0.0, -1.0),
        3 => (0.0, -1.0, 1.0, 0.0),
        _ => (1.0, 0.0, 0.0, 1.0),
    }
}

/// A font handle that can show every letter of `text`: a built-in font for Western European text
/// (nothing embedded), otherwise an installed Windows font.
fn font_for(doc: &PdfDocument, text: &str, style: Style) -> Result<FPDF_FONT, String> {
    if crate::fonts::is_winansi(text) {
        return doc.load_standard_font(style.standard_font()).ok_or_else(|| "Failed to load standard font".to_string());
    }
    let data = crate::fonts::find_covering(text, style)?;
    doc.load_truetype_font(&data).ok_or_else(|| "Failed to embed the font for this text".to_string())
}

/// Inserts a new text run, upright on screen, and regenerates the content stream.
pub fn insert_new_text_run(doc: &PdfDocument, page_index: usize, text: &str, page_x: f64, page_y: f64, font_size: f32) -> Result<usize, String> {
    let page = doc.load_page(page_index)?;
    // The text object keeps its own reference to the font, so the handle can
    // be released as soon as the object exists.
    let font = FontGuard { doc, font: font_for(doc, text, Style::default())? };
    let obj = doc
        .create_text_object(font.font, font_size)
        .ok_or_else(|| "Failed to create text object".to_string())?;
    if !obj.set_text(text) {
        obj.destroy();
        return Err("Failed to set text on new object".to_string());
    }
    let (a, b, c, d) = upright(page.rotation());
    obj.transform(a, b, c, d, page_x, page_y);
    insert_owned(&page, obj)?;
    let index = commit(&page)?;
    drop(page);
    let missing = missing_chars(doc, page_index, index, text);
    if !missing.is_empty() {
        remove_page_object(doc, page_index, index)?;
        return Err(format!("no available font has {}", list_chars(&missing)));
    }
    Ok(index)
}

/// Inserts an image (BGRA 32bpp) filling the box (width_pt, height_pt) at (page_x, page_y) in
/// page space, upright on screen whatever the page's /Rotate.
pub fn insert_image_object(
    doc: &PdfDocument,
    page_index: usize,
    width_px: u32,
    height_px: u32,
    mut bgra_pixels: Vec<u8>,
    page_x: f64,
    page_y: f64,
    width_pt: f64,
    height_pt: f64,
) -> Result<usize, String> {
    let stride = width_px as usize * 4;
    if width_px == 0 || height_px == 0 || bgra_pixels.len() < stride * height_px as usize {
        return Err("Image pixel buffer does not match its dimensions".to_string());
    }
    let page = doc.load_page(page_index)?;
    let img_obj = doc.create_image_object().ok_or_else(|| "Failed to create image object".to_string())?;

    let set_ok = unsafe {
        let bitmap = (doc.api.FPDFBitmap_CreateEx)(
            width_px as i32,
            height_px as i32,
            FPDFBitmap_BGRA,
            bgra_pixels.as_mut_ptr() as *mut c_void,
            stride as i32,
        );
        if bitmap.is_null() {
            false
        } else {
            let ok = img_obj.set_image_bitmap(&mut [page.raw], bitmap);
            (doc.api.FPDFBitmap_Destroy)(bitmap);
            ok
        }
    };
    if !set_ok {
        img_obj.destroy();
        return Err("Failed to set image bitmap on object".to_string());
    }
    // Turn the unit square about its centre, then stretch it over the box.
    let (a, b, c, d) = upright(page.rotation());
    let (e, f) = ((1.0 - a - c) / 2.0, (1.0 - b - d) / 2.0);
    img_obj.set_image_matrix(a * width_pt, b * height_pt, c * width_pt, d * height_pt, page_x + e * width_pt, page_y + f * height_pt);
    insert_owned(&page, img_obj)?;
    commit(&page)
}

// --- Vector paths (stamps, legacy highlight, redaction box) ---

enum PathStyle {
    Stroke { rgba: (u8, u8, u8, u8), width: f32 },
    Fill { rgba: (u8, u8, u8, u8) },
}

/// Builds a path from polylines (each starts with a move-to) and inserts it.
/// `closed` closes the last subpath.
fn add_path(doc: &PdfDocument, page: &PdfPage, polylines: &[&[(f32, f32)]], closed: bool, style: PathStyle) -> Result<(), String> {
    insert_owned(page, new_path(doc, polylines, closed, style)?)
}

/// The path of `add_path`, not yet on a page.
fn new_path(doc: &PdfDocument, polylines: &[&[(f32, f32)]], closed: bool, style: PathStyle) -> Result<PdfPageObject, String> {
    let start = polylines.first().and_then(|p| p.first()).ok_or_else(|| "Empty path".to_string())?;
    let path = doc.create_path(start.0, start.1).ok_or_else(|| "Failed to create path object".to_string())?;
    for (n, line) in polylines.iter().enumerate() {
        for (k, &(x, y)) in line.iter().enumerate() {
            match (n, k) {
                (0, 0) => {}
                (_, 0) => {
                    path.path_move_to(x, y);
                }
                _ => {
                    path.path_line_to(x, y);
                }
            }
        }
    }
    if closed {
        path.path_close();
    }
    match style {
        PathStyle::Stroke { rgba: (r, g, b, a), width } => {
            path.path_set_draw_mode(FPDF_FILLMODE_NONE, true);
            path.set_stroke_color(r, g, b, a);
            path.set_stroke_width(width);
        }
        PathStyle::Fill { rgba: (r, g, b, a) } => {
            path.path_set_draw_mode(FPDF_FILLMODE_WINDING, false);
            path.set_fill_color(r, g, b, a);
        }
    }
    Ok(path)
}

fn rect_polyline(rect: RectF) -> [(f32, f32); 4] {
    let r = rect.normalized();
    [(r.left, r.bottom), (r.right, r.bottom), (r.right, r.top), (r.left, r.top)]
}

/// Inserts an emerald (`#10B981`) checkmark stamp centered at (page_x, page_y).
pub fn insert_stamp_checkmark(doc: &PdfDocument, page_index: usize, page_x: f64, page_y: f64, size_pt: f32) -> Result<usize, String> {
    let page = doc.load_page(page_index)?;
    let h = size_pt * 0.5;
    let (a, b, c, d) = upright(page.rotation());
    let pts = [(-0.8, -0.2), (-0.2, -0.8), (0.9, 0.8)]
        .map(|(x, y): (f64, f64)| ((page_x + (a * x + c * y) * h as f64) as f32, (page_y + (b * x + d * y) * h as f64) as f32));
    add_path(doc, &page, &[&pts], false, PathStyle::Stroke { rgba: (0x10, 0xB9, 0x81, 0xFF), width: size_pt * 0.12 })?;
    commit(&page)
}

/// Inserts a crimson (`#EF4444`) cross stamp centered at (page_x, page_y).
pub fn insert_stamp_cross(doc: &PdfDocument, page_index: usize, page_x: f64, page_y: f64, size_pt: f32) -> Result<usize, String> {
    let page = doc.load_page(page_index)?;
    let (px, py, h) = (page_x as f32, page_y as f32, size_pt * 0.45);
    let a = [(px - h, py - h), (px + h, py + h)];
    let b = [(px - h, py + h), (px + h, py - h)];
    add_path(doc, &page, &[&a, &b], false, PathStyle::Stroke { rgba: (0xEF, 0x44, 0x44, 0xFF), width: size_pt * 0.12 })?;
    commit(&page)
}

// --- Annotations ---

/// Default highlight color (warm yellow, as RGBA).
pub const HIGHLIGHT_COLOR: (u8, u8, u8, u8) = (0xFA, 0xCC, 0x15, 0xFF);

/// Adds a /Highlight annotation covering `rects` (one quad per rect, e.g. the
/// per-line rects from `PdfTextPage::select_text_in_rect`). Returns the new
/// annotation's index for `remove_annot`.
pub fn add_highlight_annot(doc: &PdfDocument, page_index: usize, rects: &[RectF], color: (u8, u8, u8, u8)) -> Result<usize, String> {
    doc.load_page(page_index)?.create_highlight_annot(rects, color)
}

/// Removes the annotation at `annot_index` from the page.
pub fn remove_annot(doc: &PdfDocument, page_index: usize, annot_index: usize) -> Result<(), String> {
    if doc.load_page(page_index)?.remove_annot(annot_index) {
        Ok(())
    } else {
        Err(format!("Annotation {} not found on page {}", annot_index, page_index))
    }
}

// --- Redaction ---

/// Blacks out the pixels of an image object that fall inside `rect` and writes
/// the result back, overwriting the image stream's original data. If the image
/// cannot be decoded, its data is replaced by a single black pixel.
fn redact_image(doc: &PdfDocument, page: &PdfPage, obj: &PdfPageObject, rect: &RectF) -> bool {
    let decoded = obj.get_image_bitmap().filter(|b| b.bytes_per_pixel() > 0 && b.width() > 0 && b.height() > 0);
    let bitmap = match (decoded, obj.get_matrix()) {
        (Some(mut bmp), Some([a, b, c, d, e, f])) => {
            let (w, h, stride, bpp) = (bmp.width() as usize, bmp.height() as usize, bmp.stride() as usize, bmp.bytes_per_pixel());
            let has_alpha = bmp.format() == FPDFBitmap_BGRA;
            let pixels = bmp.pixels_mut();
            for y in 0..h {
                // Image space: the unit square, row 0 at the top (v = 1).
                let v = 1.0 - (y as f32 + 0.5) / h as f32;
                for x in 0..w {
                    let u = (x as f32 + 0.5) / w as f32;
                    if rect.contains(a * u + c * v + e, b * u + d * v + f) {
                        let px = &mut pixels[y * stride + x * bpp..][..bpp];
                        px.fill(0);
                        if has_alpha {
                            px[3] = 0xFF;
                        }
                    }
                }
            }
            bmp
        }
        _ => match PdfBitmap::new(doc, 1, 1, false) {
            Some(mut bmp) => {
                bmp.pixels_mut()[..3].fill(0);
                bmp
            }
            None => return false,
        },
    };
    obj.set_image_bitmap(&mut [page.raw], bitmap.raw)
}

/// A redacted document.
pub struct Redaction {
    /// The whole file, without the redacted content. The open document must be replaced by it:
    /// in memory it still holds copies that PDFium can't reach.
    pub bytes: Vec<u8>,
    /// Pages that still show an image (or a group of objects) redacted here.
    pub also_on: Vec<usize>,
    /// The page has become one picture, because PDFium couldn't write the rest of it back intact.
    pub as_picture: bool,
}

/// How a page's own content looks, to notice when PDFium can't write it back faithfully. (It
/// loses some features: word spacing, CMYK colours, inline images, gradients, patterns, masks,
/// text used as a clip.)
struct Look {
    px: Vec<u8>,
    w: i32,
    h: i32,
}

impl Look {
    fn of(page: &PdfPage) -> Result<Look, String> {
        const LONG_SIDE: f64 = 1000.0;
        let (w, h) = page.dimensions();
        let scale = LONG_SIDE / w.max(h).max(1.0);
        let (w, h) = (((w * scale) as i32).max(1), ((h * scale) as i32).max(1));
        let mut px = vec![0u8; w as usize * h as usize * 4];
        page.render_content(&mut px, w, h, 0)?;
        Ok(Look { px, w, h })
    }

    /// Whether a colour close to pixel `i` of `other` is found at that place or right next to it.
    fn has_near(&self, other: &Look, i: usize) -> bool {
        const VISIBLE: u8 = 10;
        let pixel = |look: &Look, x: i32, y: i32| {
            let k = (y * look.w + x) as usize * 4;
            [look.px[k], look.px[k + 1], look.px[k + 2]]
        };
        let (x, y) = (i as i32 % self.w, i as i32 / self.w);
        let wanted = pixel(other, x, y);
        let close = |x: i32, y: i32| pixel(self, x, y).iter().zip(&wanted).all(|(a, b)| a.abs_diff(*b) <= VISIBLE);
        close(x, y) || ((y - 1).max(0)..(y + 2).min(self.h)).any(|y| ((x - 1).max(0)..(x + 2).min(self.w)).any(|x| close(x, y)))
    }

    /// True if `page` looks the same as before, apart from the areas in `changed`. Edges may be
    /// one pixel off, since rewritten coordinates are rounded.
    fn is_kept(&self, page: &PdfPage, changed: &[RectF]) -> Result<bool, String> {
        const ENOUGH: usize = 8;
        const MARGIN: i32 = 3;
        let now = Look::of(page)?;
        if (now.w, now.h) != (self.w, self.h) {
            return Ok(false);
        }
        let mut same: Vec<bool> = (0..self.px.len() / 4).map(|i| self.has_near(&now, i) && now.has_near(self, i)).collect();
        for r in changed {
            let Some((x0, y0, x1, y1)) = device_box(page, r, self.w, self.h, 0) else { continue };
            for y in (y0 - MARGIN).max(0)..(y1 + MARGIN).min(self.h) {
                let row = (y * self.w) as usize;
                let (from, to) = ((x0 - MARGIN).clamp(0, self.w) as usize, (x1 + MARGIN).clamp(0, self.w) as usize);
                same[row + from..row + to.max(from)].fill(true);
            }
        }
        Ok(same.iter().filter(|s| !**s).count() < ENOUGH)
    }
}

/// `rect` in pixels of a page drawn at `w`×`h` and turned by `rotate`: left, top, right, bottom.
fn device_box(page: &PdfPage, rect: &RectF, w: i32, h: i32, rotate: i32) -> Option<(i32, i32, i32, i32)> {
    let r = rect.normalized();
    let (ax, ay) = page.page_to_device(0, 0, w, h, rotate, r.left as f64, r.bottom as f64)?;
    let (bx, by) = page.page_to_device(0, 0, w, h, rotate, r.right as f64, r.top as f64)?;
    Some((ax.min(bx), ay.min(by), ax.max(bx) + 1, ay.max(by) + 1))
}

/// Redacts `rect` on a page.
///
/// - Image objects: the pixels inside `rect` are blacked out.
/// - Text objects intersecting `rect` are removed *entirely* — PDFium cannot
///   split a text run, so characters outside `rect` in the same run go too.
/// - Lines and boxes keep what is outside `rect`. Other objects intersecting it are removed.
/// - If that changes how the page looks outside `rect`, it becomes a picture instead, with `rect`
///   blacked out (or whited out) and nothing behind it.
/// - Annotations and form fields whose rect intersects `rect` are removed, along with their
///   values and comments.
/// - Copies the page view doesn't show go too; see `PdfFile::traces`.
///
/// `before` is the document as saved just now, and `open` opens such bytes. If `blackline` is
/// true, an opaque black rectangle is drawn over `rect`. An error can leave `doc` partly changed,
/// and the caller must go back to `before`.
pub fn redact(
    doc: &PdfDocument,
    form: Option<&PdfFormEnv>,
    before: &[u8],
    open: &dyn Fn(Vec<u8>) -> Result<PdfDocument, String>,
    page_index: usize,
    rect: RectF,
    blackline: bool,
) -> Result<Redaction, String> {
    let rect = rect.normalized();
    let plain = |bytes: Vec<u8>| -> Result<(PdfFile, Option<PdfFile>), String> {
        let file = PdfFile::parse(bytes)?;
        if !file.is_protected() {
            return Ok((file, None));
        }
        // The content of a protected file can only be read in an unprotected copy. Both are saved
        // from the same, unchanged document, so that they correspond.
        let saved = open(file.into_bytes())?;
        Ok((PdfFile::parse(saved.save_unprotected()?)?, Some(PdfFile::parse(saved.save_to_bytes()?)?)))
    };
    let (old, _) = plain(before.to_vec())?;

    let page = doc.load_page(page_index)?;
    let look = Look::of(&page)?;
    if let Some(f) = form {
        f.on_after_load_page(&page);
    }
    let changed = redact_page(doc, form, &page, rect, blackline);
    if let Some(f) = form {
        f.on_before_close_page(&page);
    }
    drop(page);
    let mut changed = changed?;
    if changed.is_empty() && !blackline {
        return Err("there is nothing to remove there".to_string());
    }
    changed.push(rect);

    let as_picture = !look.is_kept(&doc.load_page(page_index)?, &changed)?;
    let (mut file, mut original) = plain(doc.save_to_bytes()?)?;
    let mut leftovers = file.leftovers(&old, page_index);
    // Decided before the page becomes a picture: after that, it has lost all its images.
    let also_on = std::mem::take(&mut leftovers.also_on);
    if as_picture {
        flatten(doc, &open(before.to_vec())?, page_index, rect, blackline)?;
        (file, original) = plain(doc.save_to_bytes()?)?;
        leftovers = file.leftovers(&old, page_index);
    }

    let clean = open(file.scrub_redacted(page_index, &leftovers, original)?)?;
    let mut file = PdfFile::parse(clean.save_to_bytes()?)?;
    let left = file.pictures_left(&leftovers.gone);
    if !left.is_empty() {
        // Something other than a list of resources mentions it.
        let clean = open(file.forget(&left))?;
        file = PdfFile::parse(clean.save_to_bytes()?)?;
        if !file.pictures_left(&left).is_empty() {
            return Err("a hidden copy of this content can't be removed".to_string());
        }
    }
    Ok(Redaction { bytes: file.into_bytes(), also_on, as_picture })
}

/// Replaces everything on a page by a picture of it in `source`, with `rect` painted over.
fn flatten(doc: &PdfDocument, source: &PdfDocument, page_index: usize, rect: RectF, blackline: bool) -> Result<(), String> {
    const DPI: f64 = 200.0;
    const MOST_PIXELS: f64 = 30e6;
    let original = source.load_page(page_index)?;
    // Drawn without the page's own rotation, which stays in force.
    let turn = (4 - original.rotation()).rem_euclid(4);
    let (mut w, mut h) = original.dimensions();
    if turn % 2 == 1 {
        std::mem::swap(&mut w, &mut h);
    }
    let scale = (DPI / 72.0).min((MOST_PIXELS / (w * h).max(1.0)).sqrt());
    let (w, h) = (((w * scale).round() as i32).max(1), ((h * scale).round() as i32).max(1));
    let mut px = vec![0u8; w as usize * h as usize * 4];
    original.render_content(&mut px, w, h, turn)?;
    let (x0, y0, x1, y1) = device_box(&original, &rect, w, h, turn).ok_or("this page has no usable size")?;
    for y in (y0 - 1).max(0)..(y1 + 1).min(h) {
        for x in (x0 - 1).max(0)..(x1 + 1).min(w) {
            px[(y as usize * w as usize + x as usize) * 4..][..3].fill(if blackline { 0 } else { 0xFF });
        }
    }

    let page = doc.load_page(page_index)?;
    for i in (0..page.count_objects()).rev() {
        let obj = page.get_object(i).ok_or("something on this page can't be removed")?;
        if !page.remove_object(&obj) {
            return Err("something on this page can't be removed".to_string());
        }
        obj.destroy();
    }
    let mut bitmap = PdfBitmap::new(doc, w, h, false).ok_or("there isn't enough memory for a picture of this page")?;
    let (stride, bpp) = (bitmap.stride() as usize, bitmap.bytes_per_pixel());
    for (to, from) in bitmap.pixels_mut().chunks_exact_mut(stride.max(1)).zip(px.chunks_exact(w as usize * 4)) {
        for (to, from) in to.chunks_exact_mut(bpp.max(1)).zip(from.chunks_exact(4)) {
            to[..3].copy_from_slice(&from[..3]);
        }
    }
    let corner = |x, y| page.device_to_page(0, 0, w, h, turn, x, y).ok_or("this page has no usable size");
    let ((left, bottom), (right, top)) = (corner(0, h)?, corner(w, 0)?);
    let image = doc.create_image_object().ok_or("Failed to create image object")?;
    if !image.set_image_bitmap(&mut [page.raw], bitmap.raw) {
        image.destroy();
        return Err("Failed to set image bitmap on object".to_string());
    }
    image.set_image_matrix(right - left, 0.0, 0.0, top - bottom, left, bottom);
    insert_owned(&page, image)?;
    commit(&page).map(|_| ())
}

/// Whether a line or box goes in at one side of `rect` and out at the other, or surrounds it.
/// Then it says nothing about what is inside.
fn passes_through(bounds: &RectF, rect: &RectF) -> bool {
    const LINE: f32 = 3.0;
    let within = |v: f32, low: f32, high: f32| v > low && v < high;
    let ends_x = within(bounds.left, rect.left, rect.right) || within(bounds.right, rect.left, rect.right);
    let ends_y = within(bounds.bottom, rect.bottom, rect.top) || within(bounds.top, rect.bottom, rect.top);
    let spans_x = bounds.left <= rect.left && bounds.right >= rect.right;
    let spans_y = bounds.bottom <= rect.bottom && bounds.top >= rect.top;
    let (wide, tall) = (bounds.right - bounds.left, bounds.top - bounds.bottom);
    (!ends_x && !ends_y) || (spans_x && tall <= LINE) || (spans_y && wide <= LINE)
}

/// What is left of a line or box outside `rect`, as filled areas by colour (topmost first).
/// Nothing for a dashed one: the page check notices, and makes the page a picture.
fn outside(b: &PlainBox, rect: &RectF) -> Vec<((u8, u8, u8, u8), Vec<RectF>)> {
    let a = b.area;
    let mut parts = Vec::new();
    if let (Some((color, width)), false) = (b.stroke, b.dashed) {
        let h = width.max(0.1) / 2.0;
        let bar = |left: f32, right: f32, bottom: f32, top: f32| RectF { left, top, right, bottom };
        let edges = if a.top - a.bottom < 0.01 {
            vec![bar(a.left, a.right, a.bottom - h, a.top + h)]
        } else if a.right - a.left < 0.01 {
            vec![bar(a.left - h, a.right + h, a.bottom, a.top)]
        } else {
            vec![
                bar(a.left - h, a.right + h, a.top - h, a.top + h),
                bar(a.left - h, a.right + h, a.bottom - h, a.bottom + h),
                bar(a.left - h, a.left + h, a.bottom + h, a.top - h),
                bar(a.right - h, a.right + h, a.bottom + h, a.top - h),
            ]
        };
        parts.push((color, edges));
    }
    if let Some(color) = b.fill {
        parts.push((color, vec![a]));
    }
    parts.iter_mut().for_each(|p| p.1 = p.1.iter().flat_map(|r| cut(r, rect)).collect());
    parts.retain(|p| !p.1.is_empty());
    parts
}

/// The parts of `area` that `hole` doesn't cover.
fn cut(area: &RectF, hole: &RectF) -> Vec<RectF> {
    let (low, high) = (area.bottom.max(hole.bottom).min(area.top), area.top.min(hole.top).max(area.bottom));
    let parts = [
        RectF { bottom: high.max(low), ..*area },
        RectF { top: low, ..*area },
        RectF { left: area.left, right: area.right.min(hole.left), bottom: low, top: high },
        RectF { left: area.left.max(hole.right), right: area.right, bottom: low, top: high },
    ];
    parts.into_iter().filter(|r| r.right > r.left && r.top > r.bottom).collect()
}

/// Returns the areas in which something was removed or changed.
fn redact_page(doc: &PdfDocument, form: Option<&PdfFormEnv>, page: &PdfPage, rect: RectF, blackline: bool) -> Result<Vec<RectF>, String> {
    let mut changed = Vec::new();
    let mut had_alternatives = false;

    for i in (0..page.count_objects()).rev() {
        let Some(obj) = page.get_object(i) else { continue };
        let Some(bounds) = obj.get_bounds().filter(|b| b.intersects(&rect)) else { continue };
        had_alternatives |= obj.remove_text_alternatives();
        if let Some(b) = obj.plain_box() {
            if passes_through(&bounds, &rect) {
                continue;
            }
            for (color, pieces) in outside(&b, &rect) {
                let lines: Vec<[(f32, f32); 4]> = pieces.iter().map(|r| rect_polyline(*r)).collect();
                let lines: Vec<&[(f32, f32)]> = lines.iter().map(|l| &l[..]).collect();
                let part = new_path(doc, &lines, true, PathStyle::Fill { rgba: color })?;
                if !page.insert_object_at(&part, i) {
                    part.destroy();
                    return Err("Failed to insert object into page".to_string());
                }
            }
        }
        // Text goes as a whole; anything else must not be missed outside the box.
        changed.push(if obj.is_text() { bounds } else { rect });
        if obj.get_type() == FPDF_PAGEOBJ_IMAGE && redact_image(doc, page, &obj, &rect) {
            obj.remove_marks();
            continue;
        }
        if !page.remove_object(&obj) {
            return Err("something there can't be removed".to_string());
        }
        obj.destroy();
    }
    if had_alternatives {
        // The hidden text can cover neighbours that stay on the page as well.
        for obj in (0..page.count_objects()).filter_map(|i| page.get_object(i)) {
            obj.remove_text_alternatives();
        }
    }

    for i in (0..page.annot_count()).rev() {
        if !page.annot_rect(i).is_some_and(|r| r.intersects(&rect)) {
            continue;
        }
        if let Some(f) = form {
            f.clear_field(page, i);
        }
        page.redact_annot(i)?;
        changed.push(rect);
    }

    if blackline {
        add_path(doc, page, &[&rect_polyline(rect)], true, PathStyle::Fill { rgba: (0, 0, 0, 0xFF) })?;
    }
    commit(page)?;
    Ok(changed)
}

/// Removes a page object by index and regenerates the content stream.
pub fn remove_page_object(doc: &PdfDocument, page_index: usize, object_index: usize) -> Result<(), String> {
    let page = doc.load_page(page_index)?;
    let obj = page.get_object(object_index).ok_or_else(|| "Object not found on page".to_string())?;
    if !page.remove_object(&obj) {
        return Err("Failed to remove object from page".to_string());
    }
    obj.destroy();
    commit(&page).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_action(n: usize) -> EditAction {
        EditAction::InsertTextRun { page_index: 0, object_index: n, text: String::new(), page_x: 0.0, page_y: 0.0, font_size: 12.0 }
    }

    #[test]
    fn cuts_a_box_out_of_another() {
        let r = |left: f32, bottom: f32, right: f32, top: f32| RectF { left, top, right, bottom };
        let hole = r(10.0, 10.0, 20.0, 20.0);
        let area = |v: &[RectF]| v.iter().map(|r| (r.right - r.left) * (r.top - r.bottom)).sum::<f32>();
        let cases = [
            (r(12.0, 0.0, 14.0, 15.0), 20.0),
            (r(0.0, 0.0, 30.0, 30.0), 800.0),
            (r(12.0, 12.0, 15.0, 15.0), 0.0),
            (r(0.0, 12.0, 15.0, 14.0), 20.0),
            (r(25.0, 0.0, 30.0, 30.0), 150.0),
            (r(0.0, 25.0, 30.0, 30.0), 150.0),
        ];
        for (from, left) in cases {
            let parts = cut(&from, &hole);
            assert_eq!(area(&parts), left);
            assert!(parts.iter().all(|p| p.right <= hole.left || p.left >= hole.right || p.top <= hole.bottom || p.bottom >= hole.top));
        }
        assert!(passes_through(&r(0.0, 0.0, 30.0, 30.0), &hole) && passes_through(&r(0.0, 15.0, 30.0, 16.0), &hole));
        assert!(!passes_through(&r(12.0, 0.0, 14.0, 15.0), &hole) && !passes_through(&r(0.0, 5.0, 30.0, 15.0), &hole));
        assert!(!passes_through(&r(12.0, 15.0, 30.0, 16.0), &hole));
    }

    #[test]
    fn saved_point_tracks_undo_redo() {
        let mut m = UndoManager::new();
        assert!(m.is_at_saved_point());
        m.push(text_action(0));
        assert!(!m.is_at_saved_point());
        m.mark_saved();
        m.push(text_action(1));
        assert!(!m.is_at_saved_point());
        assert!(m.undo().is_some());
        assert!(m.is_at_saved_point());
        assert!(m.undo().is_some());
        assert!(!m.is_at_saved_point());
        assert!(m.redo().is_some());
        assert!(m.is_at_saved_point());
        // A new edit after undoing past the saved point makes it unreachable.
        m.undo();
        m.push(text_action(2));
        assert!(!m.is_at_saved_point());
        m.undo();
        assert!(!m.is_at_saved_point());
        m.clear();
        assert!(m.is_at_saved_point() && !m.can_undo() && !m.can_redo());
    }

    #[test]
    fn memory_cap_drops_oldest() {
        let mut m = UndoManager::new();
        m.max_bytes = 3 * 1024;
        let snap = || EditAction::DocumentSnapshot { before_bytes: vec![0; 512], after_bytes: vec![0; 512], active_page_before: 0, active_page_after: 0 };
        for _ in 0..10 {
            m.push(snap());
        }
        assert!(m.bytes <= m.max_bytes);
        assert!(m.undo_stack.len() < 10);
        // Undoing everything that is left does not reach the (dropped) saved state.
        while m.undo().is_some() {}
        assert!(!m.is_at_saved_point());
        // An entry larger than the whole budget is still kept.
        m.push(EditAction::DocumentSnapshot { before_bytes: vec![0; 8192], after_bytes: Vec::new(), active_page_before: 0, active_page_after: 0 });
        assert_eq!(m.undo_stack.len(), 1);
    }

    #[test]
    fn budget_follows_entries_that_change_size() {
        let mut m = UndoManager::new();
        m.push(EditAction::DocumentSnapshot { before_bytes: vec![0; 10], after_bytes: vec![0; 10], active_page_before: 0, active_page_after: 0 });
        let mut e = m.take_undo().unwrap();
        if let EditAction::DocumentSnapshot { after_bytes, .. } = &mut e.action {
            *after_bytes = vec![0; 5000];
        }
        m.finish_undo(e);
        m.push(text_action(0)); // drops the redo entry again
        assert_eq!(m.bytes, text_action(0).approx_bytes());
    }
}
